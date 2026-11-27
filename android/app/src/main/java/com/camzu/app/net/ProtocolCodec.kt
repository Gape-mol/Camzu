package com.camzu.app.net

import com.camzu.app.data.Protocol
import java.nio.ByteBuffer
import java.nio.ByteOrder

/** Codificación/decodificación mínima del framing v0 (docs/PROTOCOL.md). */
object ProtocolCodec {

    data class Header(
        val type: Byte,
        val flags: Byte,
        val seq: Int,
        val timestampUs: Long,
        val payloadLength: Int,
    )

    fun frame(
        type: Byte,
        flags: Byte,
        seq: Int,
        timestampUs: Long,
        payload: ByteArray,
    ): ByteArray {
        val out = ByteBuffer.allocate(Protocol.HEADER_LEN + payload.size)
            .order(ByteOrder.LITTLE_ENDIAN)
        out.put(Protocol.MAGIC_0).put(Protocol.MAGIC_1)
        out.put(Protocol.VERSION).put(type).put(flags).put(0)
        out.putShort(Protocol.HEADER_LEN.toShort())
        out.putInt(seq).putLong(timestampUs).putInt(payload.size).put(payload)
        return out.array()
    }

    fun hello(
        token: ByteArray,
        deviceName: String,
        seq: Int,
        timestampUs: Long,
        authMethod: Int = 0,
        sessionId: Int = 0,
    ): ByteArray {
        val name = deviceName.toByteArray(Charsets.UTF_8).take(64).toByteArray()
        val payload = ByteBuffer.allocate(46 + name.size).order(ByteOrder.LITTLE_ENDIAN)
        payload.put(authMethod.toByte()).put(0).put(token).putInt(sessionId)
        payload.put(0).put(0)
        payload.putInt(
            Protocol.CAP_CONTROL or Protocol.CAP_RESUME or Protocol.CAP_PAUSE or
                Protocol.CAP_REMOTE_CONFIG,
        )
        payload.putShort(name.size.toShort()).put(name)
        return frame(Protocol.TYPE_HELLO, 0, seq, timestampUs, payload.array())
    }

    fun videoConfig(
        width: Int,
        height: Int,
        fps: Int,
        bitrate: Int,
        sps: ByteArray,
        pps: ByteArray,
        seq: Int,
        timestampUs: Long,
    ): ByteArray {
        val payload = ByteBuffer.allocate(20 + sps.size + pps.size).order(ByteOrder.LITTLE_ENDIAN)
        payload.put(1).put(0)
        payload.putShort(width.toShort()).putShort(height.toShort())
        payload.putShort(fps.toShort()).putShort(1.toShort())
        payload.putInt(bitrate).putShort(0)
        payload.putShort(sps.size.toShort()).put(sps)
        payload.putShort(pps.size.toShort()).put(pps)
        return frame(Protocol.TYPE_VIDEO_CONFIG, 0, seq, timestampUs, payload.array())
    }

    fun ping(pingId: Int, sendTimeUs: Long, seq: Int): ByteArray {
        val payload = ByteBuffer.allocate(12).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(pingId).putLong(sendTimeUs)
        return frame(Protocol.TYPE_PING, 0, seq, nowUs(), payload.array())
    }

    fun pong(pingId: Int, echoUs: Long, seq: Int, recvUs: Long = 0L): ByteArray {
        val receiveTime = if (recvUs > 0) recvUs else nowUs()
        val payload = ByteBuffer.allocate(20).order(ByteOrder.LITTLE_ENDIAN)
        payload.putInt(pingId).putLong(echoUs).putLong(receiveTime)
        return frame(Protocol.TYPE_PONG, 0, seq, nowUs(), payload.array())
    }

    fun controlResponse(op: Byte, status: Byte, requestId: Int, seq: Int): ByteArray {
        val payload = ByteBuffer.allocate(8).order(ByteOrder.LITTLE_ENDIAN)
        payload.put(op).put(status).putShort(0).putInt(requestId)
        return frame(Protocol.TYPE_CONTROL, Protocol.FLAG_RESPONSE, seq, nowUs(), payload.array())
    }

    fun bye(reason: Byte, message: String, seq: Int): ByteArray {
        val text = message.toByteArray(Charsets.UTF_8).take(128).toByteArray()
        val payload = ByteBuffer.allocate(4 + text.size).order(ByteOrder.LITTLE_ENDIAN)
        payload.put(reason).put(0).putShort(text.size.toShort()).put(text)
        return frame(Protocol.TYPE_BYE, 0, seq, nowUs(), payload.array())
    }

    /** Devuelve (reason, mensaje) de un `Bye` recibido. */
    fun byeFields(payload: ByteArray): Pair<Byte, String>? {
        if (payload.size < 4) return null
        val reason = payload[0]
        val length = ByteBuffer.wrap(payload, 2, 2).order(ByteOrder.LITTLE_ENDIAN).short.toInt()
        if (length < 0 || 4 + length > payload.size) return null
        return reason to String(payload, 4, length, Charsets.UTF_8)
    }

    fun parseHeader(data: ByteArray): Header? {
        if (data.size < Protocol.HEADER_LEN) return null
        if (data[0] != Protocol.MAGIC_0 || data[1] != Protocol.MAGIC_1) return null
        val buffer = ByteBuffer.wrap(data).order(ByteOrder.LITTLE_ENDIAN)
        buffer.position(2)
        val version = buffer.get()
        if (version != Protocol.VERSION) return null
        val type = buffer.get()
        val flags = buffer.get()
        buffer.get() // reserved
        val headerLength = buffer.short.toInt()
        val seq = buffer.int
        val timestampUs = buffer.long
        val payloadLength = buffer.int
        if (headerLength != Protocol.HEADER_LEN) return null
        return Header(type, flags, seq, timestampUs, payloadLength)
    }

    fun helloAckStatus(payload: ByteArray): Int? {
        if (payload.isEmpty()) return null
        return payload[0].toInt() and 0xFF
    }

    /** Devuelve (session_id, resume_token) del HelloAck. */
    fun helloAckSession(payload: ByteArray): Pair<Int, ByteArray>? {
        if (payload.size < 42) return null
        val buffer = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        buffer.position(6)
        val sessionId = buffer.int
        val resume = ByteArray(32)
        buffer.get(resume)
        return sessionId to resume
    }

    fun pongFields(payload: ByteArray): Pair<Int, Long>? {
        if (payload.size < 12) return null
        val buffer = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        return buffer.int to buffer.long
    }

    data class ControlRequest(
        val op: Byte,
        val status: Byte,
        val requestId: Int,
        val data: ByteArray,
    )

    /** Parsea la envelope de `Control` y expone los datos de la operación. */
    fun controlRequest(payload: ByteArray): ControlRequest? {
        if (payload.size < 8) return null
        val buffer = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val op = buffer.get()
        val status = buffer.get()
        buffer.short // reserved
        val requestId = buffer.int
        val data = ByteArray(payload.size - 8)
        buffer.get(data)
        return ControlRequest(op, status, requestId, data)
    }

    fun controlFields(payload: ByteArray): Pair<Byte, Int>? {
        if (payload.size < 8) return null
        val buffer = ByteBuffer.wrap(payload).order(ByteOrder.LITTLE_ENDIAN)
        val op = buffer.get()
        buffer.get() // status
        buffer.short // reserved
        return op to buffer.int
    }

    // CameraX/ImageProxy entrega timestamps de CLOCK_BOOTTIME (incluye el sueño
    // del dispositivo), mientras System.nanoTime() no. Para que el desfase
    // Ping/Pong sea comparable con el PTS de los frames usamos el mismo reloj.
    fun nowUs(): Long = android.os.SystemClock.elapsedRealtimeNanos() / 1000L
}
