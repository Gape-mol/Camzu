package com.camzu.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.graphics.ImageFormat
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.util.Log
import android.view.Surface
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import com.camzu.app.data.Protocol
import com.camzu.app.net.ProtocolCodec
import java.io.DataInputStream
import java.net.InetSocketAddress
import java.net.Socket
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Servicio en primer plano: cámara → MediaCodec H.264 → TCP.
 * El protocolo es el descrito en docs/PROTOCOL.md (v0).
 */
class StreamService : Service() {

    private val running = AtomicBoolean(false)
    private val sequence = AtomicInteger(0)
    private val writeLock = Any()
    private val cameraExecutor = Executors.newSingleThreadExecutor()
    private val mainHandler = Handler(Looper.getMainLooper())

    @Volatile private var socket: Socket? = null
    @Volatile private var output: java.io.OutputStream? = null
    @Volatile private var encoder: MediaCodec? = null
    @Volatile private var cameraProvider: ProcessCameraProvider? = null
    @Volatile private var configSent = false
    @Volatile private var sps: ByteArray = ByteArray(0)
    @Volatile private var pps: ByteArray = ByteArray(0)
    @Volatile private var encodedWidth = 640
    @Volatile private var encodedHeight = 480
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
        stopStreaming()
        cameraExecutor.shutdown()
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
        configSent = false
        Thread({ runStream(host, port, token) }, "camzu-stream").start()
    }

    private fun stopStreaming() {
        if (!running.getAndSet(false)) return
        try {
            socket?.close()
        } catch (e: Exception) {
            Log.w(TAG, "Error cerrando socket", e)
        }
        try {
            encoder?.let { codec ->
                codec.stop()
                codec.release()
            }
        } catch (e: Exception) {
            Log.w(TAG, "Error liberando encoder", e)
        }
        encoder = null
        mainHandler.post {
            try {
                cameraProvider?.unbindAll()
            } catch (e: Exception) {
                Log.w(TAG, "Error liberando cámara", e)
            }
            cameraProvider = null
        }
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    private fun runStream(host: String, port: Int, token: ByteArray) {
        val connection = Socket()
        try {
            connection.tcpNoDelay = true
            connection.connect(InetSocketAddress(host, port), CONNECT_TIMEOUT_MS)
            socket = connection
            output = connection.getOutputStream()

            val ackLatch = CountDownLatch(1)
            val reader = Thread({ readLoop(DataInputStream(connection.getInputStream()), ackLatch) }, "camzu-reader")
            reader.isDaemon = true
            reader.start()

            write(ProtocolCodec.hello(token, Build.MODEL, nextSeq(), ProtocolCodec.nowUs()))
            if (!ackLatch.await(ACK_TIMEOUT_MS, TimeUnit.MILLISECONDS) || ackStatus != 0) {
                Log.e(TAG, "Handshake rechazado (status=$ackStatus)")
                return
            }

            startCameraAndEncoder()
            while (running.get()) {
                Thread.sleep(50)
            }
        } catch (e: Exception) {
            Log.e(TAG, "Error en la transmisión", e)
        } finally {
            stopStreaming()
        }
    }

    private fun readLoop(input: DataInputStream, ackLatch: CountDownLatch) {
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
                        ackLatch.countDown()
                    }
                    Protocol.TYPE_PING -> {
                        val (pingId, echoUs) = ProtocolCodec.pongFields(payload) ?: continue
                        // Usamos el reloj de la cámara para que el offset sirva
                        // al compararlo con el PTS de los frames (≤ 1 frame de error).
                        write(ProtocolCodec.pong(pingId, echoUs, nextSeq(), lastFrameTimestampUs))
                    }
                    Protocol.TYPE_CONTROL -> {
                        // Un CONTROL con flag RESPONSE es la respuesta a nuestro
                        // propio mensaje: no hay que volver a responderlo.
                        if (header.flags.toInt() and Protocol.FLAG_RESPONSE.toInt() != 0) continue
                        val (op, requestId) = ProtocolCodec.controlFields(payload) ?: continue
                        if (op == 0x01.toByte()) requestKeyframe()
                        write(ProtocolCodec.controlResponse(op, 0, requestId, nextSeq()))
                    }
                    Protocol.TYPE_BYE -> {
                        Log.i(TAG, "El desktop envió Bye")
                        running.set(false)
                    }
                }
            } catch (e: Exception) {
                if (running.get()) Log.w(TAG, "Se cerró el canal de control", e)
                break
            }
        }
        ackLatch.countDown()
    }

    private fun requestKeyframe() {
        val codec = encoder ?: return
        try {
            val params = android.os.Bundle()
            params.putInt(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
            codec.setParameters(params)
        } catch (e: Exception) {
            Log.w(TAG, "No se pudo pedir un keyframe", e)
        }
    }

    @Suppress("DEPRECATION") // setTargetResolution sigue siendo el mecanismo estable en CameraX 1.4.
    private fun startCameraAndEncoder() {
        mainHandler.post {
            val future = ProcessCameraProvider.getInstance(applicationContext)
            future.addListener(
                {
                    try {
                        val provider = future.get()
                        cameraProvider = provider
                        val analysis = ImageAnalysis.Builder()
                            .setTargetResolution(android.util.Size(640, 480))
                            .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                            .build()
                        analysis.setAnalyzer(cameraExecutor) { image -> analyze(image) }
                        provider.unbindAll()
                        provider.bindToLifecycle(
                            lifecycleOwner,
                            CameraSelector.DEFAULT_BACK_CAMERA,
                            analysis,
                        )
                        Log.i(TAG, "Cámara iniciada; esperando el primer frame para configurar el encoder")
                    } catch (e: Exception) {
                        Log.e(TAG, "No se pudo iniciar la cámara", e)
                        stopStreaming()
                    }
                },
                ContextCompat.getMainExecutor(applicationContext),
            )
        }
    }

    /** El encoder se crea con el tamaño real del primer frame de CameraX. */
    private fun ensureEncoder(width: Int, height: Int): MediaCodec {
        encoder?.let { return it }
        synchronized(this) {
            encoder?.let { return it }
            val codec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC)
            val format = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, width, height)
            format.setInteger(
                MediaFormat.KEY_COLOR_FORMAT,
                android.media.MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible,
            )
            format.setInteger(MediaFormat.KEY_BIT_RATE, BITRATE_BPS)
            format.setInteger(MediaFormat.KEY_FRAME_RATE, FPS)
            format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 1)
            codec.configure(format, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            codec.start()
            encodedWidth = width
            encodedHeight = height
            encoder = codec
            Thread({ encodeLoop(codec) }, "camzu-encoder").start()
            Log.i(TAG, "Encoder iniciado: ${width}x$height")
            return codec
        }
    }

    private fun analyze(image: androidx.camera.core.ImageProxy) {
        try {
            if (!running.get() || image.format != ImageFormat.YUV_420_888) {
                image.close()
                return
            }
            val codec = ensureEncoder(image.width, image.height)
            lastFrameTimestampUs = image.imageInfo.timestamp / 1000L
            val index = codec.dequeueInputBuffer(0)
            if (index < 0) {
                image.close()
                return
            }
            val inputBuffer = codec.getInputBuffer(index) ?: run {
                image.close()
                return
            }
            inputBuffer.clear()
            copyYuv(image, inputBuffer)
            val size = image.width * image.height * 3 / 2
            codec.queueInputBuffer(index, 0, size, image.imageInfo.timestamp / 1000L, 0)
        } catch (e: Exception) {
            Log.w(TAG, "Error alimentando el encoder", e)
        } finally {
            image.close()
        }
    }

    private fun copyYuv(image: androidx.camera.core.ImageProxy, destination: ByteBuffer) {
        val width = image.width
        val height = image.height
        val planes = image.planes
        val chromaWidth = width / 2
        val chromaHeight = height / 2
        copyPlane(planes[0], destination, 0, width, height)
        copyPlane(planes[1], destination, width * height, chromaWidth, chromaHeight)
        copyPlane(planes[2], destination, width * height + chromaWidth * chromaHeight, chromaWidth, chromaHeight)
    }

    private fun copyPlane(
        plane: androidx.camera.core.ImageProxy.PlaneProxy,
        destination: ByteBuffer,
        offset: Int,
        width: Int,
        height: Int,
    ) {
        val source = plane.buffer
        val rowStride = plane.rowStride
        val pixelStride = plane.pixelStride
        val capacity = destination.capacity()
        for (row in 0 until height) {
            if (offset + row * width + width > capacity) break
            if (pixelStride == 1) {
                source.position(row * rowStride)
                val line = ByteArray(width)
                source.get(line)
                destination.position(offset + row * width)
                destination.put(line)
            } else {
                for (column in 0 until width) {
                    destination.put(
                        offset + row * width + column,
                        source.get(row * rowStride + column * pixelStride),
                    )
                }
            }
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
                                    FPS,
                                    BITRATE_BPS,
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
                                sendVideoFrame(data, keyframe, info.presentationTimeUs)
                            }
                            codec.releaseOutputBuffer(index, false)
                        }
                    }
                }
            } catch (e: Exception) {
                if (running.get()) Log.e(TAG, "Error en el encoder", e)
                break
            }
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
        var payload = ensureAnnexB(data)
        var flags = 0.toByte()
        if (keyframe && sps.isNotEmpty() && pps.isNotEmpty()) {
            if (!hasParameterSets(payload)) {
                payload = startCode() + sps + startCode() + pps + payload
            }
            flags = (Protocol.FLAG_KEYFRAME.toInt() or Protocol.FLAG_PARAM_SETS.toInt()).toByte()
        }
        write(ProtocolCodec.frame(Protocol.TYPE_VIDEO_FRAME, flags, nextSeq(), timestampUs, payload))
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

    private fun write(bytes: ByteArray) {
        val stream = output ?: return
        synchronized(writeLock) {
            try {
                stream.write(bytes)
                stream.flush()
            } catch (e: Exception) {
                Log.e(TAG, "Error escribiendo en el socket", e)
                running.set(false)
            }
        }
    }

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
        private const val BITRATE_BPS = 2_000_000
        private const val FPS = 30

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
