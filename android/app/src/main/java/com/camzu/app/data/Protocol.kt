package com.camzu.app.data

/**
 * Constantes del protocolo v0. Fuente de verdad: docs/PROTOCOL.md.
 * El código de red que viene en el siguiente hito debe usar estos valores
 * en lugar de literales sueltos.
 */
object Protocol {
    const val MAGIC_0: Byte = 0x43 // 'C'
    const val MAGIC_1: Byte = 0x5A // 'Z'
    const val VERSION: Byte = 0
    const val HEADER_LEN: Int = 24

    const val TYPE_HELLO: Byte = 0x01
    const val TYPE_HELLO_ACK: Byte = 0x02
    const val TYPE_VIDEO_CONFIG: Byte = 0x03
    const val TYPE_VIDEO_FRAME: Byte = 0x04
    const val TYPE_CONTROL: Byte = 0x05
    const val TYPE_PING: Byte = 0x06
    const val TYPE_PONG: Byte = 0x07
    const val TYPE_BYE: Byte = 0x08

    const val FLAG_KEYFRAME: Byte = 0x01
    const val FLAG_PARAM_SETS: Byte = 0x02
    const val FLAG_RESPONSE: Byte = 0x04

    const val DEFAULT_PORT: Int = 52183
    const val TOKEN_LEN: Int = 32
    const val MAX_VIDEO_FRAME: Int = 4 * 1024 * 1024

    const val CAP_CONTROL: Int = 0x0002
    const val CAP_RESUME: Int = 0x0004
    /** Acepta Control(Pause) y Control(Resume) sin cerrar la sesión (§10.2). */
    const val CAP_PAUSE: Int = 0x0008
    /** Acepta Control(SetVideoConfig) y Control(SetLens) (§10.2). */
    const val CAP_REMOTE_CONFIG: Int = 0x0010

    const val CONTROL_REQUEST_KEYFRAME: Byte = 0x01
    const val CONTROL_PAUSE: Byte = 0x02
    const val CONTROL_RESUME: Byte = 0x03
    const val CONTROL_SET_LENS: Byte = 0x12
    const val CONTROL_SET_VIDEO_CONFIG: Byte = 0x20

    /** Motivos de `Bye` (§12.2 del protocolo). */
    const val BYE_NORMAL: Byte = 0
    const val BYE_APP_QUIT: Byte = 1
    const val BYE_TIMEOUT: Byte = 2
    const val BYE_PROTOCOL_ERROR: Byte = 3
    const val BYE_UNKNOWN_TYPE: Byte = 4
    const val BYE_PAYLOAD_TOO_LARGE: Byte = 5
    const val BYE_AUTH_FAILED: Byte = 6
    const val BYE_CAMERA_ERROR: Byte = 7
    const val BYE_SHUTDOWN: Byte = 8
    const val BYE_REPLACED: Byte = 9
    const val BYE_INTERNAL: Byte = 10

    /** Cierre deliberado: no se reanuda la sesión ni se programa reconexión. */
    fun isTerminalBye(reason: Byte): Boolean =
        reason == BYE_NORMAL || reason == BYE_APP_QUIT || reason == BYE_SHUTDOWN
}
