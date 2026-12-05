package com.camzu.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.util.Log
import android.view.Surface
import androidx.camera.core.Camera
import androidx.camera.core.CameraSelector
import androidx.camera.core.DisplayOrientedMeteringPointFactory
import androidx.camera.core.FocusMeteringAction
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import com.camzu.app.data.CameraOptions
import com.camzu.app.data.Protocol
import com.camzu.app.data.SettingsStore
import com.camzu.app.data.StreamState
import com.camzu.app.net.ProtocolCodec
import java.io.DataInputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.PriorityBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong

/**
 * Servicio en primer plano: cámara → MediaCodec H.264 → TCP.
 * El protocolo es el descrito en docs/PROTOCOL.md (v0).
 */
class StreamService : Service() {

    private val running = AtomicBoolean(false)
    /** Evita limpiar dos veces el servicio cuando llegan Bye, ACTION_STOP y onDestroy. */
    private val stopRequested = AtomicBoolean(false)
    /** El desktop envió un Bye terminal: no hay que reconectar con backoff. */
    @Volatile private var peerClosed = false
    private val sequence = AtomicInteger(0)
    private val writeLock = Any()
    private val cameraExecutor = Executors.newSingleThreadExecutor()
    /** Serializa Pause/Resume: liberar cámara bloquea, pero nunca al hilo lector. */
    private val lifecycleExecutor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile private var socket: Socket? = null
    @Volatile private var output: java.io.OutputStream? = null
    @Volatile private var encoder: MediaCodec? = null
    @Volatile private var inputSurface: Surface? = null
    @Volatile private var cameraProvider: ProcessCameraProvider? = null
    @Volatile private var cameraStarting = false
    /** Invalida arranques de cámara en vuelo cuando se detiene o se reconfigura. */
    private val cameraGeneration = AtomicInteger(0)
    /** El desktop pidió pausar: no se envían VideoFrame y la cámara está liberada. */
    @Volatile private var paused = false
    @Volatile private var wakeLock: PowerManager.WakeLock? = null
    @Volatile private var wifiLock: WifiManager.WifiLock? = null
    /** Se cuenta al cerrar la conexión para no hacer polling cada 50 ms. */
    @Volatile private var connectionLatch: CountDownLatch? = null

    /** Un solo escritor: las respuestas de control pasan delante del vídeo. */
    private data class PongInfo(val pingId: Int, val echoUs: Long, val seq: Int)

    private data class OutPacket(
        val priority: Int,
        val order: Long,
        val keyframe: Boolean,
        val bytes: ByteArray,
        val pong: PongInfo? = null,
    ) : Comparable<OutPacket> {
        override fun compareTo(other: OutPacket): Int =
            compareBy<OutPacket>({ it.priority }, { it.order }).compare(this, other)
    }

    private val outQueue = PriorityBlockingQueue<OutPacket>(16)
    private val packetOrder = AtomicLong()
    private val videoPending = AtomicBoolean(false)
    @Volatile private var awaitingIdr = false
    @Volatile private var awaitingIdrSinceMs = 0L
    @Volatile private var lastKeyframeRequestMs = 0L
    private val currentBitrate = AtomicInteger(BITRATE_BPS)
    @Volatile private var lastBitrateRecoveryMs = 0L
    @Volatile private var configSent = false
    @Volatile private var connected = false
    @Volatile private var ackPayload: ByteArray = ByteArray(0)
    @Volatile private var sessionId = 0
    @Volatile private var resumeToken: ByteArray? = null
    @Volatile private var sps: ByteArray = ByteArray(0)
    @Volatile private var pps: ByteArray = ByteArray(0)
    @Volatile private var encodedWidth = VIDEO_WIDTH
    @Volatile private var encodedHeight = VIDEO_HEIGHT
    private var streamWidth = VIDEO_WIDTH
    private var streamHeight = VIDEO_HEIGHT
    private var streamFps = FPS
    private var streamFront = false
    /** 0 = automático; si lo fija el PC, el recovery de bitrate no lo toca. */
    @Volatile private var streamBitrate = 0
    @Volatile private var lastRemoteChangeMs = 0L
    @Volatile private var ackStatus = -1
    /** PTS del último frame, en el reloj de la cámara (≠ reloj del sistema). */
    @Volatile private var lastFrameTimestampUs = 0L

    /** El servicio no es Activity: necesitamos un LifecycleOwner para CameraX. */
    private val lifecycleOwner = object : LifecycleOwner {
        private val registry = LifecycleRegistry(this)

        init {
            registry.handleLifecycleEvent(Lifecycle.Event.ON_CREATE)
            registry.handleLifecycleEvent(Lifecycle.Event.ON_START)
            registry.handleLifecycleEvent(Lifecycle.Event.ON_RESUME)
        }

        override val lifecycle: Lifecycle get() = registry
    }

    override fun onBind(intent: Intent): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        createChannel()
        startForeground(NOTIFICATION_ID, buildNotification())

        if (intent?.action == ACTION_STOP) {
            stopStreaming()
            return START_NOT_STICKY
        }

        val host = intent?.getStringExtra(EXTRA_HOST).orEmpty()
        val port = intent?.getIntExtra(EXTRA_PORT, Protocol.DEFAULT_PORT) ?: Protocol.DEFAULT_PORT
        val token = parseToken(intent)
        if (host.isEmpty() || token == null || token.size != Protocol.TOKEN_LEN) {
            Log.e(TAG, "Faltan host o token válido; no se inicia la transmisión")
            stopSelf()
            return START_NOT_STICKY
        }
        startStreaming(host, port, token)
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        requestStop(Protocol.BYE_APP_QUIT, "la app se está cerrando")
        cameraExecutor.shutdown()
        lifecycleExecutor.shutdownNow()
        super.onDestroy()
    }

    /** El token llega como bytes desde la UI; en hex permite arrancar el servicio con adb. */
    private fun parseToken(intent: Intent?): ByteArray? {
        intent?.getByteArrayExtra(EXTRA_TOKEN)?.let { return it }
        val hex = intent?.getStringExtra(EXTRA_TOKEN_HEX) ?: return null
        if (hex.length != Protocol.TOKEN_LEN * 2) return null
        val bytes = ByteArray(Protocol.TOKEN_LEN)
        for (index in bytes.indices) {
            bytes[index] = hex.substring(index * 2, index * 2 + 2).toIntOrNull(16)?.toByte()
                ?: return null
        }
        return bytes
    }

    private fun startStreaming(host: String, port: Int, token: ByteArray) {
        if (!running.compareAndSet(false, true)) return
        stopRequested.set(false)
        peerClosed = false
        StreamState.onStart()
        streamFront = SettingsStore.camera(this) == "front"
        // Los ajustes guardados pueden no existir en esta lente (p. ej. 120 fps
        // guardados antes de validar por resolución): se ajustan al arrancar.
        val (savedW, savedH) = SettingsStore.resolution(this)
        val (w, h, fps) = CameraOptions.clamp(this, streamFront, savedW, savedH, SettingsStore.fps(this))
        streamWidth = w
        streamHeight = h
        streamFps = fps
        streamBitrate = SettingsStore.bitrate(this)
        currentBitrate.set(targetBitrate())
        configSent = false
        acquireLocks()
        if (SettingsStore.flag(this, "screen_off", false)) {
            try {
                startActivity(
                    Intent(this, ScreenOffActivity::class.java)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP),
                )
            } catch (e: Exception) {
                Log.w(TAG, "No se pudo mostrar el overlay de pantalla apagada", e)
            }
        }
        Thread(
            {
                try {
                    runStream(host, port, token)
                } finally {
                    releaseLocks()
                }
            },
            "camzu-stream",
        ).start()
        Thread({ writerLoop() }, "camzu-writer").start()
    }

    /** Único hilo que escribe en el socket (§3.6). */
    private fun writerLoop() {
        while (running.get()) {
            val now = System.currentTimeMillis()
            if (streamBitrate == 0 && now - lastBitrateRecoveryMs >= BITRATE_RECOVERY_MS) {
                lastBitrateRecoveryMs = now
                val target = targetBitrate()
                val current = currentBitrate.get()
                if (current < target) setBitrate(minOf(target, (current * 1.1f).toInt()))
            }
            val packet = try {
                outQueue.poll(200, TimeUnit.MILLISECONDS)
            } catch (_: InterruptedException) {
                break
            } ?: continue
            val stream = output ?: continue
            // El PTS del Pong se toma al escribir, no al encolar: si espera
            // detrás de un frame de vídeo, el desfase del reloj saldría mal.
            val bytes = packet.pong?.let { info ->
                ProtocolCodec.pong(info.pingId, info.echoUs, info.seq, lastFrameTimestampUs)
            } ?: packet.bytes
            try {
                synchronized(writeLock) {
                    stream.write(bytes)
                    stream.flush()
                }
            } catch (e: Exception) {
                if (running.get()) Log.w(TAG, "Error escribiendo en el socket: ${e.message}")
                connected = false
                connectionLatch?.countDown()
                continue
            }
            if (packet.priority == PRIORITY_VIDEO) {
                videoPending.set(false)
                if (packet.keyframe) awaitingIdr = false
            }
        }
    }

    private fun enqueue(
        bytes: ByteArray,
        priority: Int,
        keyframe: Boolean = false,
        pong: PongInfo? = null,
    ) {
        outQueue.put(OutPacket(priority, packetOrder.getAndIncrement(), keyframe, bytes, pong))
    }

    /** Pong con PTS fresco en el momento de escribirlo (§11.2). */
    private fun writePong(pingId: Int, echoUs: Long) {
        enqueue(ByteArray(0), PRIORITY_CONTROL, pong = PongInfo(pingId, echoUs, nextSeq()))
    }

    /** Mantiene CPU y Wi-Fi despiertos con la pantalla apagada (§3.3). */
    private fun acquireLocks() {
        if (wakeLock != null) return
        try {
            wakeLock = (getSystemService(POWER_SERVICE) as PowerManager)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Camzu:stream")
                .apply {
                    setReferenceCounted(false)
                    acquire()
                }
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo adquirir el wake lock", e)
        }
        try {
            val mode = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                WifiManager.WIFI_MODE_FULL_LOW_LATENCY
            } else {
                @Suppress("DEPRECATION")
                WifiManager.WIFI_MODE_FULL
            }
            wifiLock = (applicationContext.getSystemService(WIFI_SERVICE) as WifiManager)
                .createWifiLock(mode, "Camzu:wifi")
                .apply {
                    setReferenceCounted(false)
                    acquire()
                }
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo adquirir el wifi lock", e)
        }
    }

    private fun releaseLocks() {
        wakeLock?.let { lock ->
            try {
                if (lock.isHeld) lock.release()
            } catch (e: Exception) {
                Log.w(TAG, "Error liberando wake lock", e)
            }
        }
        wakeLock = null
        wifiLock?.let { lock ->
            try {
                if (lock.isHeld) lock.release()
            } catch (e: Exception) {
                Log.w(TAG, "Error liberando wifi lock", e)
            }
        }
        wifiLock = null
    }

    /** Parada ordenada desde el móvil: avisa al desktop antes de cerrar el socket. */
    private fun stopStreaming() {
        requestStop(Protocol.BYE_NORMAL, "desconectado desde el móvil")
    }

    /**
     * Único punto de salida del servicio. `notifyPeer = false` cuando el que
     * cortó fue el propio desktop: responder un `Bye` con otro `Bye` está
     * prohibido (§12.1 del protocolo).
     */
    private fun requestStop(
        reason: Byte = Protocol.BYE_NORMAL,
        message: String = "desconectado desde el móvil",
        notifyPeer: Boolean = true,
        byPeer: Boolean = false,
    ) {
        if (!stopRequested.compareAndSet(false, true)) return
        running.set(false)
        if (notifyPeer && connected) sendBye(reason, message)
        finishStop(byPeer)
    }

    /** Escribe el `Bye` fuera del hilo del escritor y con un plazo acotado. */
    private fun sendBye(reason: Byte, message: String) {
        val bytes = ProtocolCodec.bye(reason, message, nextSeq())
        val done = CountDownLatch(1)
        Thread(
            {
                try {
                    synchronized(writeLock) {
                        output?.write(bytes)
                        output?.flush()
                    }
                } catch (e: Exception) {
                    Log.w(TAG, "No se pudo enviar Bye: ${e.message}")
                } finally {
                    done.countDown()
                }
            },
            "camzu-bye",
        ).apply { isDaemon = true }.start()
        try {
            done.await(WRITE_TIMEOUT_MS, TimeUnit.MILLISECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }

    /** Limpieza idempotente: también se ejecuta si `running` ya era false. */
    private fun finishStop(byPeer: Boolean) {
        releaseLocks()
        connectionLatch?.countDown()
        sendBroadcast(Intent(ScreenOffActivity.ACTION_EXIT))
        try {
            socket?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Error cerrando socket", e)
        }
        // Invalidar arranques pendientes antes de liberar: si el `getInstance`
        // de CameraX termina justo después, no debe volver a enlazar la cámara.
        cameraGeneration.incrementAndGet()
        mainHandler.post { releaseCameraAndEncoderNow() }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
        StreamState.onStop(byPeer)
    }

    private fun runStream(host: String, port: Int, token: ByteArray) {
        var attempt = 0
        while (running.get()) {
            val ok = tryOnce(host, port, token)
            if (ok) {
                attempt = 0
                // El hilo lector (o un error de escritura) despierta la espera.
                connectionLatch?.await()
            }
            if (!running.get() || peerClosed) break
            releaseCameraAndEncoder()
            // Backoff 0.5–15 s con jitter ±20 % (§13.4 del protocolo).
            val backoff = minOf(15_000L, 500L shl minOf(attempt, 5))
            attempt++
            val delay = (backoff * (0.8 + Math.random() * 0.4)).toLong()
            try {
                Thread.sleep(delay)
            } catch (_: InterruptedException) {
                break
            }
        }
        stopStreaming()
    }

    /** Intenta una conexión y handshake. Devuelve true si quedó autenticado. */
    private fun tryOnce(host: String, port: Int, token: ByteArray): Boolean {
        val connection = Socket()
        return try {
            connection.tcpNoDelay = true
            connection.connect(InetSocketAddress(host, port), CONNECT_TIMEOUT_MS)
            socket = connection
            output = connection.getOutputStream()
            // Nada de la conexión anterior debe escribirse en el socket nuevo.
            outQueue.clear()
            packetOrder.set(0)
            videoPending.set(false)
            awaitingIdr = false
            ackStatus = -1
            ackPayload = ByteArray(0)
            paused = false
            connected = true

            val ackLatch = CountDownLatch(1)
            // El desktop envía Pause o Resume tras el HelloAck (§10.2). Se espera
            // un máximo de 500 ms para no encender la cámara si no hace falta.
            val initialControl = CountDownLatch(1)
            val latch = CountDownLatch(1)
            connectionLatch = latch
            val reader = Thread(
                {
                    readLoop(
                        DataInputStream(connection.getInputStream()),
                        ackLatch,
                        initialControl,
                        latch,
                    )
                },
                "camzu-reader",
            )
            reader.isDaemon = true
            reader.start()

            val resume = resumeToken
            write(
                ProtocolCodec.hello(
                    if (resume != null) resume else token,
                    Build.MODEL,
                    nextSeq(),
                    ProtocolCodec.nowUs(),
                    if (resume != null) 1 else 0,
                    sessionId,
                ),
            )
            if (!ackLatch.await(ACK_TIMEOUT_MS, TimeUnit.MILLISECONDS) || ackStatus != 0) {
                Log.w(TAG, "Handshake rechazado (status=$ackStatus)")
                if (ackStatus == 1 || ackStatus == 2 || ackStatus == 4) running.set(false)
                connected = false
                return false
            }

            if (resume == null) {
                ProtocolCodec.helloAckSession(ackPayload)?.let { (id, tokenBytes) ->
                    sessionId = id
                    resumeToken = tokenBytes
                }
            }
            releaseCameraAndEncoder()
            if (!initialControl.await(INITIAL_CONTROL_WAIT_MS, TimeUnit.MILLISECONDS) && !paused) {
                // Desktop antiguo o sin CAP_PAUSE: comportamiento original.
                startCameraAndEncoder()
            }
            Log.i(TAG, "Conectado; reanudación ${if (resume != null) "sí" else "no"}")
            true
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo conectar: ${e.message}")
            connected = false
            try {
                connection.close()
            } catch (_: Exception) {
            }
            connectionLatch?.countDown()
            false
        }
    }

    /** Libera cámara y encoder. Debe llamarse en el hilo principal. */
    private fun releaseCameraAndEncoderNow() {
        FocusController.unregister()
        try {
            cameraProvider?.unbindAll()
        } catch (e: Exception) {
            Log.w(TAG, "Error liberando cámara", e)
        }
        cameraProvider = null
        try {
            inputSurface?.release()
        } catch (e: Exception) {
            Log.w(TAG, "Error liberando surface", e)
        }
        inputSurface = null
        try {
            encoder?.let { it.stop(); it.release() }
        } catch (e: Exception) {
            Log.w(TAG, "Error liberando encoder", e)
        }
        encoder = null
        cameraStarting = false
        configSent = false
    }

    /** Libera cámara y encoder antes de reintentar o al detener. */
    private fun releaseCameraAndEncoder() {
        // Cualquier `startCameraAndEncoder` en vuelo debe abortar: su callback
        // llega después y, si no se invalida, vuelve a enlazar la cámara.
        cameraGeneration.incrementAndGet()
        val done = CountDownLatch(1)
        mainHandler.post {
            releaseCameraAndEncoderNow()
            done.countDown()
        }
        try {
            done.await(2, TimeUnit.SECONDS)
        } catch (_: InterruptedException) {
            Thread.currentThread().interrupt()
        }
    }

    private fun readLoop(
        input: DataInputStream,
        ackLatch: CountDownLatch,
        initialControl: CountDownLatch,
        connectionLatch: CountDownLatch,
    ) {
        while (running.get()) {
            try {
                val headerBytes = ByteArray(Protocol.HEADER_LEN)
                input.readFully(headerBytes)
                val header = ProtocolCodec.parseHeader(headerBytes) ?: break
                val payload = ByteArray(header.payloadLength)
                input.readFully(payload)

                when (header.type) {
                    Protocol.TYPE_HELLO_ACK -> {
                        ackStatus = ProtocolCodec.helloAckStatus(payload) ?: -1
                        ackPayload = payload
                        ackLatch.countDown()
                    }
                    Protocol.TYPE_PING -> {
                        val (pingId, echoUs) = ProtocolCodec.pongFields(payload) ?: continue
                        // Usamos el reloj de la cámara para que el offset sirva
                        // al compararlo con el PTS de los frames (≤ 1 frame de error).
                        writePong(pingId, echoUs)
                    }
                    Protocol.TYPE_CONTROL -> {
                        // Un CONTROL con flag RESPONSE es la respuesta a nuestro
                        // propio mensaje: no hay que volver a responderlo.
                        if (header.flags.toInt() and Protocol.FLAG_RESPONSE.toInt() != 0) continue
                        val request = ProtocolCodec.controlRequest(payload) ?: continue
                        val op = request.op
                        val status = when (op) {
                            Protocol.CONTROL_REQUEST_KEYFRAME -> {
                                Log.i(TAG, "Control RequestKeyframe recibido")
                                requestKeyframe()
                                0
                            }
                            Protocol.CONTROL_PAUSE -> {
                                initialControl.countDown()
                                applyStreamControl(paused = true)
                                0
                            }
                            Protocol.CONTROL_RESUME -> {
                                initialControl.countDown()
                                applyStreamControl(paused = false)
                                0
                            }
                            Protocol.CONTROL_SET_VIDEO_CONFIG -> applyRemoteVideoConfig(request.data)
                            Protocol.CONTROL_SET_LENS -> applyRemoteLens(request.data)
                            else -> 1
                        }
                        write(ProtocolCodec.controlResponse(op, status.toByte(), request.requestId, nextSeq()))
                    }
                    Protocol.TYPE_BYE -> {
                        val (reason, text) = ProtocolCodec.byeFields(payload)
                            ?: (Protocol.BYE_INTERNAL to "")
                        Log.i(TAG, "El desktop envió Bye reason=$reason: $text")
                        connected = false
                        if (Protocol.isTerminalBye(reason)) {
                            // Desconexión deliberada: no se responde Bye ni se reintenta.
                            resumeToken = null
                            sessionId = 0
                            peerClosed = true
                            requestStop(
                                notifyPeer = false,
                                byPeer = true,
                            )
                        }
                        break
                    }
                }
            } catch (e: Exception) {
                if (running.get()) Log.w(TAG, "Se cerró el canal de control: ${e.message}")
                break
            }
        }
        connected = false
        ackLatch.countDown()
        connectionLatch.countDown()
    }

    /**
     * Aplica Pause/Resume sin bloquear el hilo lector. Liberar la cámara puede
     * tardar hasta 2 s, así que el trabajo pesado va a `lifecycleExecutor`.
     * Ambas operaciones son idempotentes (§10.2).
     */
    private fun applyStreamControl(paused: Boolean) {
        Log.i(TAG, if (paused) "Control Pause recibido" else "Control Resume recibido")
        this.paused = paused
        if (paused) {
            lifecycleExecutor.execute {
                // Si llegó un Resume mientras esperábamos, no liberamos nada.
                if (this.paused) releaseCameraAndEncoder()
            }
        } else {
            lifecycleExecutor.execute {
                if (!this.paused && running.get()) startCameraAndEncoder()
            }
        }
    }

    /** `SetVideoConfig`: valida contra la cámara y delega el rebind en el executor. */
    private fun applyRemoteVideoConfig(data: ByteArray): Int {
        if (data.size != 12) return 2
        val buffer = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
        val width = buffer.short.toInt() and 0xFFFF
        val height = buffer.short.toInt() and 0xFFFF
        val fps = buffer.short.toInt() and 0xFFFF
        buffer.short // fps_den (siempre 1 en la UI; el encoder usa fps enteros)
        val bitrate = buffer.int
        if (width < 16 || height < 16 || fps !in 1..120 || bitrate !in 0..20_000_000) return 2
        return applyRemoteSettings(width, height, fps, bitrate, streamFront)
    }

    /** `SetLens`: 0 trasera, 1 frontal. */
    private fun applyRemoteLens(data: ByteArray): Int {
        if (data.size != 1 || data[0].toInt() !in 0..1) return 2
        val front = data[0].toInt() == 1
        return applyRemoteSettings(streamWidth, streamHeight, streamFps, streamBitrate, front)
    }

    /**
     * Serializa TODAS las mutaciones de cámara en `lifecycleExecutor` para que
     * un `Pause`/`Resume` que llegue durante el rebind no deje el encoder liberado.
     * Devuelve el `status` de la respuesta de control (§10.3).
     */
    private fun applyRemoteSettings(
        width: Int,
        height: Int,
        fps: Int,
        bitrate: Int,
        front: Boolean,
    ): Int {
        val now = System.currentTimeMillis()
        val same = width == streamWidth && height == streamHeight && fps == streamFps &&
            bitrate == streamBitrate && front == streamFront
        if (same) return 0 // idempotente (antes del límite de ritmo: un reintento no es un error)
        if (now - lastRemoteChangeMs < 1_000L) return 3 // ocupado: 1 cambio/s (§10.3)
        if (!CameraOptions.lensAvailable(this, front)) return 2
        if (!CameraOptions.supportsResolution(this, front, width, height)) return 2
        if (!CameraOptions.supportsFps(this, front, width, height, fps)) return 2
        lastRemoteChangeMs = now
        lifecycleExecutor.execute {
            if (!running.get()) return@execute
            releaseCameraAndEncoder()
            streamWidth = width
            streamHeight = height
            streamFps = fps
            streamBitrate = bitrate
            streamFront = front
            SettingsStore.saveResolution(this, width, height)
            SettingsStore.saveFps(this, fps)
            SettingsStore.saveBitrate(this, bitrate)
            SettingsStore.saveCamera(this, if (front) "front" else "back")
            StreamState.onRemoteConfig(width, height, fps, bitrate, front)
            if (!paused) startCameraAndEncoder()
            Log.i(TAG, "Ajustes remotos aplicados: ${width}x$height @$fps fps, $bitrate bps")
        }
        return 0
    }

    private fun requestKeyframe() {
        val now = System.currentTimeMillis()
        if (now - lastKeyframeRequestMs < KEYFRAME_MIN_INTERVAL_MS) return
        lastKeyframeRequestMs = now
        val codec = encoder ?: return
        try {
            val params = android.os.Bundle()
            params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
            codec.setParameters(params)
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo pedir un keyframe", e)
        }
    }

    /**
     * CameraX entrega los frames directamente a la Surface de entrada del
     * encoder. Así evitamos copiar YUV a mano: el color lo gestiona el pipeline
     * de la cámara y el codec recibe exactamente el formato que espera.
     */
    private fun startCameraAndEncoder() {
        if (encoder != null || cameraStarting || !running.get() || stopRequested.get()) return
        cameraStarting = true
        val generation = cameraGeneration.incrementAndGet()
        mainHandler.post {
            val future = ProcessCameraProvider.getInstance(applicationContext)
            future.addListener(
                {
                    // `getInstance` es asíncrono: durante la espera puede llegar
                    // un Bye, un Pause o un cambio de ajustes. No enlazar cámara
                    // si esta generación ya no es la vigente.
                    if (!running.get() || stopRequested.get() || generation != cameraGeneration.get()) {
                        cameraStarting = false
                        return@addListener
                    }
                    try {
                        val provider = future.get()
                        if (!running.get() || stopRequested.get() || generation != cameraGeneration.get()) {
                            cameraStarting = false
                            return@addListener
                        }
                        cameraProvider = provider

                        val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
                        val format = MediaFormat.createVideoFormat(
                            MediaFormat.MIMETYPE_VIDEO_AVC,
                            streamWidth,
                            streamHeight,
                        )
                        // Con Surface de entrada no se fija KEY_COLOR_FORMAT.
                        val bitrate = targetBitrate()
                        format.setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
                        format.setInteger(MediaFormat.KEY_FRAME_RATE, streamFps)
                        format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)
                        val caps = codec.codecInfo
                            ?.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                            ?.encoderCapabilities
                        if (caps?.isBitrateModeSupported(
                                MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR,
                            ) == true
                        ) {
                            format.setInteger(
                                MediaFormat.KEY_BITRATE_MODE,
                                MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR,
                            )
                        }
                        format.setInteger(MediaFormat.KEY_PRIORITY, 0) // tiempo real
                        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                            format.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
                        }
                        // No fijamos KEY_PREPEND_HEADER_TO_SYNC_FRAMES: no todos los
                        // codecs lo soportan y sendVideoFrame ya añade SPS/PPS al IDR.
                        // Tampoco KEY_LATENCY: en el Motorola desplaza el PTS del
                        // encoder y rompe la latencia medida por el desktop.
                        codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
                        // createInputSurface solo es válido en estado CONFIGURED.
                        val surface = codec.createInputSurface()
                        codec.start()
                        encoder = codec
                        inputSurface = surface
                        encodedWidth = streamWidth
                        encodedHeight = streamHeight

                        val previewBuilder = Preview.Builder()
                            .setTargetRotation(Surface.ROTATION_0)
                        try {
                            previewBuilder.setTargetFrameRate(
                                android.util.Range(streamFps, streamFps),
                            )
                        } catch (e: Exception) {
                            Log.w(TAG, "El sensor no soporta $streamFps fps fijos", e)
                        }
                        val preview = previewBuilder.build()
                        preview.setSurfaceProvider { request ->
                            request.provideSurface(surface, cameraExecutor) { result ->
                                Log.d(TAG, "surface conectada: ${result.resultCode}")
                            }
                        }
                        if (!running.get() || stopRequested.get() || generation != cameraGeneration.get()) {
                            cameraGeneration.incrementAndGet()
                            releaseCameraAndEncoderNow()
                            return@addListener
                        }
                        provider.unbindAll()
                        val camera: Camera = provider.bindToLifecycle(
                            lifecycleOwner,
                            if (streamFront) CameraSelector.DEFAULT_FRONT_CAMERA else CameraSelector.DEFAULT_BACK_CAMERA,
                            preview,
                        )
                        if (!running.get() || stopRequested.get() || generation != cameraGeneration.get()) {
                            cameraGeneration.incrementAndGet()
                            releaseCameraAndEncoderNow()
                            return@addListener
                        }
                        // Enfoque al tocar: el punto se calcula sobre la vista
                        // previa y se aplica a la cámara que alimenta el encoder.
                        val display = (getSystemService(android.content.Context.WINDOW_SERVICE)
                            as android.view.WindowManager).defaultDisplay
                        val factory = DisplayOrientedMeteringPointFactory(
                            display,
                            camera.cameraInfo,
                            streamWidth.toFloat(),
                            streamHeight.toFloat(),
                        )
                        FocusController.register { x, y ->
                            try {
                                val point = factory.createPoint(x * streamWidth, y * streamHeight)
                                camera.cameraControl.startFocusAndMetering(
                                    FocusMeteringAction.Builder(point).build(),
                                )
                            } catch (e: Exception) {
                                Log.w(TAG, "No se pudo enfocar: ${e.message}")
                            }
                        }
                        Thread({ encodeLoop(codec) }, "camzu-encoder").start()
                        Log.i(TAG, "Cámara → Surface → encoder: ${streamWidth}x$streamHeight @$streamFps")
                    } catch (e: Exception) {
                        Log.e(TAG, "No se pudo iniciar la cámara/encoder", e)
                        stopStreaming()
                    } finally {
                        cameraStarting = false
                    }
                },
                ContextCompat.getMainExecutor(applicationContext),
            )
        }
    }

    private fun encodeLoop(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (running.get()) {
            try {
                when (val index = codec.dequeueOutputBuffer(info, 10_000)) {
                    MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                        val format = codec.outputFormat
                        val newSps = extractCsd(format, "csd-0")
                        val newPps = extractCsd(format, "csd-1")
                        encodedWidth = format.getInteger(MediaFormat.KEY_WIDTH)
                        encodedHeight = format.getInteger(MediaFormat.KEY_HEIGHT)
                        if (newSps != null && newPps != null) {
                            sps = newSps
                            pps = newPps
                            write(
                                ProtocolCodec.videoConfig(
                                    encodedWidth,
                                    encodedHeight,
                                    streamFps,
                                    targetBitrate(),
                                    sps,
                                    pps,
                                    nextSeq(),
                                    ProtocolCodec.nowUs(),
                                ),
                            )
                            configSent = true
                            Log.i(TAG, "VideoConfig enviado: ${encodedWidth}x$encodedHeight")
                        }
                    }
                    MediaCodec.INFO_TRY_AGAIN_LATER -> Unit
                    else -> {
                        if (index >= 0) {
                            val buffer = codec.getOutputBuffer(index)
                            if (buffer != null && info.size > 0 && configSent) {
                                val data = ByteArray(info.size)
                                buffer.get(data)
                                val keyframe = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                                // Con Surface de entrada el PTS viene del sello de
                                // tiempo de la cámara (mismo reloj que los Pong).
                                lastFrameTimestampUs = info.presentationTimeUs
                                sendVideoFrame(data, keyframe, info.presentationTimeUs)
                            }
                            codec.releaseOutputBuffer(index, false)
                        }
                    }
                }
            } catch (_: IllegalStateException) {
                // Liberar el codec mientras hay un dequeue pendiente cancela la
                // llamada; es un cierre esperado al desconectar/reconectar.
                break
            } catch (e: Exception) {
                if (running.get()) Log.e(TAG, "Error en el encoder", e)
                break
            }
        }
    }

    /** Aproximación simple: 720p ≈ 2 Mbps, 1080p ≈ 4 Mbps (§3.4). */
    private fun targetBitrate(): Int = if (streamBitrate > 0) {
        streamBitrate
    } else if (streamWidth * streamHeight >= 1920 * 1080) {
        4_000_000
    } else {
        BITRATE_BPS
    }

    private fun setBitrate(bps: Int) {
        val codec = encoder ?: return
        try {
            val params = android.os.Bundle()
            params.putInt(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bps)
            codec.setParameters(params)
            currentBitrate.set(bps)
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo ajustar el bitrate a $bps", e)
        }
    }

    private fun extractCsd(format: MediaFormat, key: String): ByteArray? {
        val buffer = try {
            format.getByteBuffer(key)
        } catch (e: Exception) {
            null
        } ?: return null
        buffer.rewind()
        var offset = 0
        if (buffer.remaining() >= 3 && buffer.get(0) == 0.toByte() && buffer.get(1) == 0.toByte()) {
            offset = if (buffer.get(2) == 1.toByte()) 3 else if (buffer.remaining() >= 4) 4 else 0
        }
        buffer.position(offset)
        val result = ByteArray(buffer.remaining())
        buffer.get(result)
        return result.takeIf { it.isNotEmpty() }
    }

    private fun sendVideoFrame(data: ByteArray, keyframe: Boolean, timestampUs: Long) {
        // Tras un Pause no debe salir ningún VideoFrame aunque el encoder tarde
        // en parar (§10.2).
        if (paused) return
        // Cola de vídeo de capacidad 1: si el escritor va lento se descarta el
        // frame nuevo y se pide un IDR en vez de acumular latencia (§14.4).
        if (awaitingIdr && !keyframe) {
            if (System.currentTimeMillis() - awaitingIdrSinceMs < IDR_WAIT_TIMEOUT_MS) return
            awaitingIdr = false
        }
        if (!videoPending.compareAndSet(false, true)) {
            awaitingIdr = true
            awaitingIdrSinceMs = System.currentTimeMillis()
            setBitrate(maxOf(MIN_BITRATE_BPS, (currentBitrate.get() * 0.75f).toInt()))
            requestKeyframe()
            return
        }
        var payload = ensureAnnexB(data)
        var flags = 0.toByte()
        if (keyframe && sps.isNotEmpty() && pps.isNotEmpty()) {
            if (!hasParameterSets(payload)) {
                payload = startCode() + sps + startCode() + pps + payload
            }
            flags = (Protocol.FLAG_KEYFRAME.toInt() or Protocol.FLAG_PARAM_SETS.toInt()).toByte()
        }
        enqueue(
            ProtocolCodec.frame(Protocol.TYPE_VIDEO_FRAME, flags, nextSeq(), timestampUs, payload),
            PRIORITY_VIDEO,
            keyframe,
        )
    }

    private fun ensureAnnexB(data: ByteArray): ByteArray {
        if (data.size >= 3 && data[0] == 0.toByte() && data[1] == 0.toByte() && data[2] == 1.toByte()) {
            return data
        }
        return startCode() + data
    }

    private fun hasParameterSets(data: ByteArray): Boolean {
        var index = 0
        while (index + 4 < data.size) {
            if (data[index] == 0.toByte() && data[index + 1] == 0.toByte()) {
                val headerIndex = when {
                    data[index + 2] == 1.toByte() -> index + 3
                    data[index + 2] == 0.toByte() && data[index + 3] == 1.toByte() -> index + 4
                    else -> {
                        index++
                        continue
                    }
                }
                if (headerIndex >= data.size) break
                val nalType = data[headerIndex].toInt() and 0x1F
                if (nalType == 7 || nalType == 8) return true
                index = headerIndex + 1
            } else {
                index++
            }
        }
        return false
    }

    private fun startCode(): ByteArray = byteArrayOf(0, 0, 0, 1)

    /** Control (Pong, respuestas, VideoConfig): pasa delante del vídeo. */
    private fun write(bytes: ByteArray) = enqueue(bytes, PRIORITY_CONTROL)

    private fun nextSeq(): Int = sequence.getAndIncrement()

    private fun createChannel() {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val manager = getSystemService(NotificationManager::class.java)
        val channel = NotificationChannel(
            CHANNEL_ID,
            "Transmisión Camzu",
            NotificationManager.IMPORTANCE_LOW,
        ).apply { description = "La cámara se está compartiendo con el computador" }
        manager.createNotificationChannel(channel)
    }

    private fun buildNotification(): Notification =
        Notification.Builder(this, CHANNEL_ID)
            .setContentTitle("Camzu")
            .setContentText("Transmitiendo cámara al computador")
            .setSmallIcon(android.R.drawable.ic_menu_camera)
            .setOngoing(true)
            .build()

    companion object {
        private const val TAG = "CamzuStream"
        const val ACTION_START = "com.camzu.app.START_STREAM"
        const val ACTION_STOP = "com.camzu.app.STOP_STREAM"
        const val EXTRA_HOST = "host"
        const val EXTRA_PORT = "port"
        const val EXTRA_TOKEN = "token"
        const val EXTRA_TOKEN_HEX = "token_hex"
        private const val CHANNEL_ID = "camzu_stream"
        private const val NOTIFICATION_ID = 1
        private const val CONNECT_TIMEOUT_MS = 5_000
        private const val ACK_TIMEOUT_MS = 3_000L
        private const val WRITE_TIMEOUT_MS = 500L
        private const val INITIAL_CONTROL_WAIT_MS = 500L
        private const val KEYFRAME_MIN_INTERVAL_MS = 250L
        private const val IDR_WAIT_TIMEOUT_MS = 1_000L
        private const val BITRATE_RECOVERY_MS = 1_000L
        private const val MIN_BITRATE_BPS = 500_000
        private const val PRIORITY_CONTROL = 0
        private const val PRIORITY_VIDEO = 1
        private const val BITRATE_BPS = 2_000_000
        private const val FPS = 30
        private const val VIDEO_WIDTH = 1280
        private const val VIDEO_HEIGHT = 720

        fun start(context: Context, host: String, port: Int, token: ByteArray) {
            val intent = Intent(context, StreamService::class.java).apply {
                action = ACTION_START
                putExtra(EXTRA_HOST, host)
                putExtra(EXTRA_PORT, port)
                putExtra(EXTRA_TOKEN, token)
            }
            ContextCompat.startForegroundService(context, intent)
        }

        fun stop(context: Context) {
            val intent = Intent(context, StreamService::class.java).apply { action = ACTION_STOP }
            context.startService(intent)
        }
    }
}
