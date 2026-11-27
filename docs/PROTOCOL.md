# Protocolo Camzu — especificación v0

> **Este documento es la fuente de verdad.** Si el código y este documento no coinciden, el
> documento gana: se corrige el código o se cambia el documento primero, nunca al revés.
> Agente responsable: `@protocol`. Consumidores: `@rust-core` (lado desktop) y `@android` (lado teléfono).

- **Estado:** v0 cerrada, lista para implementar (hito 1). Sustituye al borrador inicial.
- **Transporte:** TCP. Un solo flujo, bidireccional (vídeo y audio teléfono→desktop; control y
  keepalive en ambas direcciones).
- **Codificación numérica:** todos los enteros son **sin signo**, **little-endian**, sin padding
  ni alineación. Las cadenas son UTF-8 sin terminador nulo, con longitud en bytes.

---

## 1. Alcance

### 1.1 Dentro de v0
- Framing de mensajes sobre TCP.
- Handshake con autenticación por token de un solo uso.
- `VideoConfig` (SPS/PPS + parámetros del stream) y `VideoFrame` (H.264 Annex-B).
- `Control` con una única operación: `RequestKeyframe`.
- `Ping`/`Pong` (keepalive y medida de RTT).
- `Bye` y política de desconexión/reconexión.
- Emparejamiento por QR.

### 1.2 Fuera de v0 (reservado, ver §16)
- Audio (Opus) y sincronía A/V → hito 5.
- Control de cámara (zoom, flash, lente, resolución) → hito 6.
- Cifrado del canal, transporte UDP, multi-cliente, HDR.

### 1.3 Roles
| Rol | Quién | Comportamiento |
|---|---|---|
| **Cliente** | App Android | Inicia la conexión TCP, envía el vídeo, obedece el control |
| **Servidor** | Desktop (Rust) | Escucha, autentica, decodifica y publica en la cámara virtual |

El servidor atiende **como máximo un cliente** en v0.

---

## 2. Decisiones de diseño y por qué

| Decisión | Motivo |
|---|---|
| TCP, no UDP | En LAN y USB la pérdida es ~0. TCP da orden, fiabilidad y control de flujo gratis, y elimina un buffer de reensamblado (jitter buffer) que añadiría latencia. El coste (bloqueo de cabeza de línea) solo aparece con pérdida real. |
| No WebRTC | No hay NAT que atravesar ni necesidad de códec negociado: un solo emisor, un solo receptor, un solo códec. |
| Anuncio de SPS/PPS explícito | `MediaCodec` los emite de forma fiable por su cuenta; no dependemos de que vengan dentro del primer IDR. |
| Payload de vídeo = salida cruda del encoder | El teléfono no reparsea ni reempaqueta NAL units: cero copias extra y cero riesgo de romper el flujo. |
| Ventana de envío de 1 frame | La latencia no puede crecer más allá de un frame + RTT: al llenarse la ventana se descarta y se pide un IDR (§14.4). |
| El teléfono decide resolución/fps | Es quien conoce los sensores y el encoder. El desktop solo puede *pedir* cambios (control, v1). |
| Token de un solo uso + token de reanudación | El QR no se puede reutilizar (nadie lo ve de nuevo), pero la reconexión no obliga a reescanear. |

**Modelo de latencia.** Sin un relay ni un buffer de desorden, la latencia extremo a extremo es
la suma de: exposición del sensor → encoder → cola de envío (≤ 1 frame) → red → lector →
decodificador → publicación. El objetivo del hito 1 es **< 150 ms** por WiFi.

---

## 3. Framing

Cada mensaje es **una cabecera fija de 24 bytes seguida de `payload_len` bytes de payload**.
No hay mensajes partidos ni varios mensajes por escritura: un mensaje = una unidad lógica, y
el escritor hace **un** `write_all` por mensaje (TCP puede segmentar por debajo, eso es transparente).

### 3.1 Cabecera (24 bytes)

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `magic` | bytes | 2 | `0x43 0x5A` = `"CZ"`. Cualquier otro valor ⇒ no es este protocolo |
| 2 | `version` | u8 | 1 | Versión del framing = `0` |
| 3 | `type` | u8 | 1 | Tipo de mensaje, §4 |
| 4 | `flags` | u8 | 1 | Bits por tipo, §4.2 |
| 5 | `reserved` | u8 | 1 | Emisor MUST escribir `0`. Receptor MUST rechazar si ≠ 0 |
| 6 | `header_len` | u16 | 2 | `24` en v0. Rango válido `[24, 64]` |
| 8 | `seq` | u32 | 4 | Secuencia, §3.4 |
| 12 | `timestamp_us` | u64 | 8 | Reloj monotónico del emisor, microsegundos, §3.5 |
| 20 | `payload_len` | u32 | 4 | Bytes de payload que siguen |

Total: **24 bytes**. Sin CRC: TCP ya detecta corrupción; un checksum solo añadiría trabajo por
paquete en el camino caliente.

### 3.2 Reglas de parseo (obligatorias)
1. Leer **exactamente 24 bytes**. Si el socket devuelve `EOF` a mitad de cabecera ⇒ desconexión
   abrupta (§13.2).
2. Validar en este orden y abortar sin reservar memoria:
   - `magic == "CZ"`, si no ⇒ cerrar sin respuesta (tráfico ajeno al protocolo).
   - `version == 0`, si no ⇒ `HelloAck(VERSION_UNSUPPORTED)` si el mensaje era `Hello`,
     `Bye(PROTOCOL_ERROR)` en cualquier otro caso, y cerrar.
   - `type` conocido (§4.1), si no ⇒ `Bye(UNKNOWN_TYPE)` y cerrar.
   - `reserved == 0` y `header_len ∈ [24, 64]`, si no ⇒ `Bye(PROTOCOL_ERROR)` y cerrar.
   - `payload_len` ≤ límite **del tipo** (§3.3), si no ⇒ `Bye(PAYLOAD_TOO_LARGE)` y cerrar
     **antes** de leer el payload.
3. Si `header_len > 24`, leer y **descartar** los `header_len - 24` bytes extra (extensibilidad
   futura de la cabecera). No interpretarlos.
4. Leer **exactamente** `payload_len` bytes en un buffer reutilizable.
5. Un mensaje de tipo desconocido con `type >= 0x80` también es error (reservado, no extensible).

### 3.3 Límites de tamaño

| Constante | Valor | Aplica a |
|---|---:|---|
| `MAX_HEADER_LEN` | 64 | `header_len` |
| `MAX_PAYLOAD` | 4 MiB (4 194 304) | límite duro global |
| `MAX_HELLO` | 512 | `Hello` |
| `MAX_HELLO_ACK` | 512 | `HelloAck` |
| `MAX_VIDEO_CONFIG` | 4096 | `VideoConfig` |
| `MAX_VIDEO_FRAME` | 4 MiB (4 194 304) | `VideoFrame` |
| `MAX_CONTROL` | 4096 | `Control` |
| `MAX_PING` / `MAX_PONG` | 32 | `Ping` / `Pong` |
| `MAX_BYE` | 256 | `Bye` |

`MAX_VIDEO_FRAME` corresponde a ~34 Mbit de keyframe a 30 fps: holgado para 1080p. Un valor
mayor se trata como ataque (intento de agotar memoria) y se cierra la conexión.

### 3.4 `seq`
Contador de 32 bits que el emisor incrementa **en 1 por cada mensaje de su dirección**, con vuelta
a 0 tras `0xFFFF_FFFF`.

- El emisor asigna el `seq` **cuando el frame sale del encoder**, antes de decidir si lo
  encola. Si lo descarta por congestión (§14.4), ese número **se consume igual**: el hueco es
  la señal de "aquí se perdió algo".
- El receptor cuenta los huecos. En TCP un hueco **solo** puede significar descarte en el
  emisor, y un hueco implica cadena rota ⇒ §9.4.
- `seq` es **por dirección**: el teléfono empieza en `0` con su `Hello`; el desktop empieza en
  `0` con su `HelloAck`. Son contadores independientes.

### 3.5 `timestamp_us`
Microsegundos del **reloj monotónico del emisor**: `CLOCK_MONOTONIC` en el desktop,
`System.nanoTime()/1000` en Android (`= presentationTimeUs` de `MediaCodec`). Nunca es hora de
pared. Significado por tipo de mensaje:

| Mensaje | Semántica |
|---|---|
| `Hello`, `HelloAck`, `Bye` | instante de envío |
| `VideoConfig` | instante en que el encoder quedó configurado |
| `VideoFrame` | **PTS de captura** del access unit (el que reporta `MediaCodec`) |
| `Control` | instante de emisión |
| `Ping` | instante de emisión |
| `Pong` | instante de emisión del `Pong` |

**Los relojes de los dos dispositivos no están sincronizados y pueden estar desfasados
arbitrariamente.** Un receptor MUST NOT comparar un `timestamp_us` recibido con su propio reloj,
salvo para estimar el desfase con `Ping`/`Pong` (§11.2). Dentro de una misma dirección los
timestamps son monótonos; tras reiniciar la app del teléfono la base cambia y el receptor debe
tolerar un salto (no asumir continuidad entre conexiones).

---

## 4. Mensajes

### 4.1 Tipos

| `type` | Nombre | Dirección | Payload | Sección |
|---:|---|---|---|---:|
| 0x00 | — (inválido) | — | — | El valor 0 nunca es válido: un buffer de ceros no debe parsear | — |
| `0x01` | `Hello` | teléfono → desktop | §7.2 | §7 |
| `0x02` | `HelloAck` | desktop → teléfono | §7.3 | §7 |
| `0x03` | `VideoConfig` | teléfono → desktop | §8.2 | §8 |
| `0x04` | `VideoFrame` | teléfono → desktop | §9.1 | §9 |
| `0x05` | `Control` | ambos | §10.2 | §10 |
| `0x06` | `Ping` | ambos | §11.1 | §11 |
| `0x07` | `Pong` | ambos | §11.1 | §11 |
| `0x08` | `Bye` | ambos | §12 | §12 |
| `0x09` | `AudioConfig` | teléfono → desktop | **reservado v1** | §16.1 |
| `0x0A` | `AudioFrame` | teléfono → desktop | **reservado v1** | §16.1 |
| `0x0B`–`0x7F` | — | — | reservado para el futuro; un receptor v0 cierra con `unknown_type` | — |
| `0x80`–`0xFF` | — | — | prohibido (extensión local); cierra con `unknown_type` | — |

### 4.2 `flags`

| Bit | Máscara | Tipo | Significado |
|---:|---:|---|---|
| 0 | `0x01` | `VideoFrame` | `KEYFRAME`: el access unit contiene un IDR |
| 1 | `0x02` | `VideoFrame` | `PARAM_SETS`: el payload incluye SPS/PPS antes de los slices |
| 2 | `0x04` | `Control` | `RESPONSE`: es la respuesta a un `Control` previo (§10) |
| 3–7 | — | — | reservado. Emisor MUST escribir `0`; receptor MUST ignorar bits desconocidos |

Para el resto de tipos, `flags` MUST ser `0` y el receptor MUST aceptar bits desconocidos sin
fallar (para no romper la extensibilidad).

---

## 5. Ciclo de vida de la conexión

```
   ┌──────────┐  connect   ┌────────────┐  Hello/HelloAck  ┌───────────┐
   │  IDLE    │───────────>│ CONNECTING │─────────────────>│HANDSHAKING│
   └──────────┘            └────────────┘                  └───────────┘
        ^                        │ error/timeout                  │ ok
        │ backoff                v                                v
        │                  ┌────────────┐   Bye / EOF      ┌───────────┐
        └──────────────────│  CLOSED    │<─────────────────│ STREAMING │
                           └────────────┘                  └───────────┘
```

- `STREAMING` empieza en cuanto el teléfono envía el primer `VideoConfig` + primer `VideoFrame`
  con `KEYFRAME` tras un `HelloAck(OK)`.
- Cualquier fallo de parseo, timeout o `Bye` lleva a `CLOSED` (cerrar el socket y, en el
  cliente, programar reintento §13.4).

---

## 6. Diagrama de secuencia — camino feliz

```
Teléfono (cliente)                                   Desktop (servidor, :52183)
      │                                                        │
      │ 1. TCP connect (IP/puerto del QR)                      │
      │───────────────────────────────────────────────────────>│ accept
      │ 2. Hello{ auth=pairing, token[32], caps }              │
      │───────────────────────────────────────────────────────>│ valida token (tiempo constante)
      │ 3. HelloAck{ status=0, session_id, resume_token[32] }  │
      │<───────────────────────────────────────────────────────│
      │ 4. VideoConfig{ 1280x720@30, 4 Mbps, SPS, PPS }        │
      │───────────────────────────────────────────────────────>│ aplica config
      │ 5. VideoFrame{ KEYFRAME|PARAM_SETS, IDR }              │
      │───────────────────────────────────────────────────────>│ primer frame decodificable
      │ 6. VideoFrame{ P }, VideoFrame{ P }, ...               │
      │───────────────────────────────────────────────────────>│ ventana de 1 frame
      │                                                        │
      │ 7. Ping{} cada 3 s  (sin tráfico en sentido inverso)   │
      │<───────────────────────────────────────────────────────│
      │    Pong{ ping_id, echo, t1 }                           │
      │───────────────────────────────────────────────────────>│ calcula RTT y desfase
      │                                                        │
      │ 8. Control{ RequestKeyframe }  (decoder atascado)      │
      │<───────────────────────────────────────────────────────│
      │    Control{ RESPONSE, status=0 }                       │
      │───────────────────────────────────────────────────────>│
      │    VideoFrame{ KEYFRAME, IDR }                         │
      │───────────────────────────────────────────────────────>│
      │                                                        │
      │ 9. Bye{ reason=app_quit }                              │
      │───────────────────────────────────────────────────────>│ close
```

---

## 7. Handshake y autenticación

### 7.1 Reglas generales
- El servidor **no envía nada** antes de recibir un `Hello` válido (evita fingerprinting trivial).
- El cliente MUST enviar `Hello` como **primer** mensaje, con `seq = 0`.
- El servidor MUST recibir el `Hello` en **5 s** desde el `accept`; si no, cerrar.
- El cliente MUST recibir `HelloAck` en **3 s** desde el envío del `Hello`; si no, cerrar y
  reintentar (§13.4).
- Solo se acepta **un** `Hello` por conexión. Un segundo `Hello` ⇒ `Bye(PROTOCOL_ERROR)`.
- Antes de `HelloAck(OK)` ningún otro tipo de mensaje es válido ⇒ `Bye(PROTOCOL_ERROR)`.
- **Negociación de versión:** el servidor elige `v = min(server_max, client_max)`. Si
  `v < max(server_min, client_min)`, no hay intersección ⇒ `HelloAck(VERSION_UNSUPPORTED)` y cerrar.
  En v0 todo vale `0`, así que `v` es siempre `0`.
- La cabecera de `Hello` y `HelloAck` **nunca cambia de formato entre versiones**: es la única
  forma de negociar con un par de versión desconocida.

### 7.2 `Hello` (type `0x01`)

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `auth_method` | u8 | 1 | `0` = token de emparejamiento · `1` = token de reanudación |
| 1 | `reserved` | u8 | 1 | `0` |
| 2 | `auth` | bytes | 32 | Token (32 bytes crudos) o token de reanudación |
| 34 | `session_id` | u32 | 4 | Solo con `auth_method = 1`; `0` en caso contrario |
| 38 | `min_version` | u8 | 1 | Versión mínima que habla el cliente (`0` en v0) |
| 39 | `max_version` | u8 | 1 | Versión máxima que habla el cliente (`0` en v0) |
| 40 | `capabilities` | u32 | 4 | Bits de §7.5 |
| 44 | `name_len` | u16 | 2 | Longitud en bytes del nombre del dispositivo, `0..64` |
| 46 | `name` | bytes | `name_len` | UTF-8, saneado (sin control, truncado a 64 bytes) |

Payload total: `46 + name_len` bytes. Límite: 512.

### 7.3 `HelloAck` (type `0x02`)

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `status` | u8 | 1 | §7.4 |
| 1 | `version` | u8 | 1 | Versión negociada: `min(server_max, client_max)`. Siempre `0` en v0 |
| 2 | `capabilities` | u32 | 4 | Bits del servidor (§7.5), intersección efectiva |
| 6 | `session_id` | u32 | 4 | Identificador de sesión; `0` si `status != 0` |
| 10 | `resume_token` | bytes | 32 | Token de reanudación; todo ceros si `status != 0` |
| 42 | `msg_len` | u16 | 2 | Longitud del diagnóstico legible, `0..128` |
| 44 | `msg` | bytes | `msg_len` | UTF-8, texto para logs/UI |

Payload total: `44 + msg_len` bytes. Límite: 512.

El par `(session_id, resume_token)` es lo único que el cliente necesita recordar; el
`resume_token` es opaco para él.

### 7.4 Códigos de estado

| Código | Nombre | Significado | Acción del cliente |
|---:|---|---|---|
| 0 | `OK` | Autenticado, sesión creada | Continuar con `VideoConfig` |
| 1 | `INVALID_TOKEN` | Token de emparejamiento incorrecto, caducado o ya usado | **No** reintentar en bucle: mostrar "escanea el QR otra vez" |
| 2 | `VERSION_UNSUPPORTED` | Rangos `[min_version, max_version]` sin intersección | Actualizar la app; no reintentar |
| 3 | `BUSY` | Ya hay un cliente activo | Reintentar en 5 s (máximo 3 veces) |
| 4 | `NEED_PAIRING` | `auth_method = 1` con sesión desconocida o expirada | Volver a escanear el QR |
| 5 | `RATE_LIMITED` | Demasiados intentos fallidos desde esa IP | Esperar ≥ 30 s |
| 6 | `INTERNAL_ERROR` | Fallo del servidor (p. ej. no hay puerto, sin memoria) | Reintentar con backoff |

En caso de error el servidor **envía `HelloAck` y cierra inmediatamente**. Nunca deja la conexión
abierta tras un fallo de autenticación.

### 7.5 Capacidades

| Bit | Máscara | Nombre | v0 |
|---:|---:|---|---|
| 0 | `0x0001` | `AUDIO_OPUS` | MUST `0` en v0; reservado |
| 1 | `0x0002` | `CONTROL` | MUST `1` |
| 2 | `0x0004` | `RESUME` | MUST `1` |
| 3 | `0x0008` | `PAUSE` | **sí** — acepta `Pause`/`Resume` (§10.2) |
| 4 | `0x0010` | `REMOTE_CONFIG` | **sí** — acepta `SetVideoConfig`/`SetLens` (§10.2) |
| 5–31 | — | — | reservado, `0` |

La capacidad efectiva es `caps_cliente AND caps_servidor`. Si el cliente no tiene `CONTROL`, el
servidor no le envía `Control` (y si el audio no está en ambos, no se envía audio).

### 7.6 Token: generación, uso y seguridad
- El token de emparejamiento son **32 bytes aleatorios** de un CSPRNG del sistema
  (`getrandom`/`OsRng` en Rust, `SecureRandom` en Android). Se genera en el desktop al abrir el
  QR, junto con la IP/puerto.
- **Un solo uso:** se invalida en el primer `Hello` que autentique correctamente. TTL **300 s**
  desde su generación; al caducar se muestra un QR nuevo.
- Comparación en **tiempo constante** (`subtle`/`ConstantTimeEq`); nunca `==` sobre bytes.
- **Limitación de intentos:** máximo **5 fallos por IP en 60 s**; el 6.º intento recibe
  `RATE_LIMITED` y se cierra. Esto convierte un token de 256 bits en inatacable por fuerza bruta
  y evita que un escaneo de LAN sature el servidor.
- **Sin cifrado en v0.** El token y el vídeo viajan en claro: cualquiera en la misma LAN puede
  leerlos si puede hacer sniffing. Es aceptable para el alcance del proyecto (LAN/USB doméstica);
  la solución (TLS 1.3 con certificado autofirmado y huella en el QR) está reservada para v1 (§16.4).
- El servidor MUST NOT registrar el token en logs (solo sus primeros 4 bytes como huella para
  depurar).

### 7.7 Ejemplo byte a byte — `Hello`

`auth_method = 0` (token de emparejamiento), token de ejemplo ASCII
`"0123456789abcdef0123456789abcdef"`, `session_id = 0`, `min = max = 0`,
`capabilities = 0x00000006` (`CONTROL|RESUME`), nombre `"Pixel 7"`, `seq = 0`,
`timestamp_us = 1 234 567` (`0x0012D687`).

```
offset  bytes
0x00    43 5A 00 01 00 00 18 00 00 00 00 00 87 D6 12 00
0x10    00 00 00 00 35 00 00 00 00 00 30 31 32 33 34 35
0x20    36 37 38 39 61 62 63 64 65 66 30 31 32 33 34 35
0x30    36 37 38 39 61 62 63 64 65 66 00 00 00 00 00 00
0x40    06 00 00 00 07 00 50 69 78 65 6C 20 37
```

Desglose:

```
43 5A              magic "CZ"
00                 version 0
01                 type Hello
00                 flags
00                 reserved
18 00              header_len 24
00 00 00 00        seq 0
87 D6 12 00 00 00 00 00   timestamp_us 1 234 567
35 00 00 00        payload_len 53  (= 46 + 7)
--
00                 auth_method 0
00                 reserved
30 31 ... 65 66    token (32 bytes)
00 00 00 00        session_id
00                 min_version 0
00                 max_version 0
06 00 00 00        capabilities = CONTROL | RESUME
07 00              name_len 7
50 69 78 65 6C 20 37   "Pixel 7"
```

Total del mensaje: **77 bytes**.

---

## 8. `VideoConfig` (type `0x03`)

Se envía **antes del primer `VideoFrame`** y cada vez que cambian los parámetros del stream
(resolución, rotación, SPS/PPS). El receptor aplica la configuración al mensaje siguiente en el
orden del stream (TCP garantiza el orden, no se necesita `config_id`).

### 8.1 Reglas
- Tras un `VideoConfig` el emisor MUST enviar como mínimo un `VideoFrame` con `KEYFRAME` y
  `PARAM_SETS` (realmente el encoder se reinicia: el primer frame es un IDR con SPS/PPS delante).
- El emisor MUST NOT cambiar de resolución o de SPS/PPS sin emitir un nuevo `VideoConfig`.
- El receptor MUST reemplazar su decodificador cuando cambia el SPS o el tamaño; si solo cambian
  `bitrate_bps` o `fps`, basta con actualizar métricas.

### 8.2 Payload

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `codec` | u8 | 1 | `1` = H.264/AVC (único en v0) |
| 1 | `reserved` | u8 | 1 | `0` |
| 2 | `width` | u16 | 2 | Ancho **codificado** en píxeles, par, `16..4096` |
| 4 | `height` | u16 | 2 | Alto **codificado** en píxeles, par, `16..2304` |
| 6 | `fps_num` | u16 | 2 | Numerador de fps (`1..240`) |
| 8 | `fps_den` | u16 | 2 | Denominador de fps (≥ 1) |
| 10 | `bitrate_bps` | u32 | 4 | Bitrate objetivo, `64_000..20_000_000` |
| 14 | `rotation_deg` | u16 | 2 | Rotación a aplicar por el **receptor**: `0`, `90`, `180`, `270`. **v0: debe ser `0`** |
| 16 | `sps_len` | u16 | 2 | Longitud del SPS, `1..256` |
| 18 | `sps` | bytes | `sps_len` | SPS **sin** start code; el byte de cabecera NAL (`0x67`) se conserva |
| — | `pps_len` | u16 | 2 | Longitud del PPS, `1..256` |
| — | `pps` | bytes | `pps_len` | PPS **sin** start code; el byte de cabecera NAL (`0x68`) se conserva |

Payload total: `20 + sps_len + pps_len`. Límite: 4096. Exactamente **un** SPS y **un** PPS en
v0; un PPS adicional ⇒ `Bye(PROTOCOL_ERROR)`.

`rotation_deg` existe para el futuro, pero en v0 el teléfono **pre-rota**: configura el encoder
con `width`/`height` ya orientados como se ve en pantalla y manda `rotation_deg = 0`. Toda la
complejidad de rotación queda en Android (donde el sensor ya obliga a tratarla) y el desktop y
la cámara virtual reciben frames rectos.

### 8.3 Ejemplo byte a byte — `VideoConfig`

`1280x720 @ 30/1`, 4 Mbit/s, `rotation_deg = 0`, SPS/PPS de ejemplo (recortados a efectos
ilustrativos; no son decodificables). `seq = 1`, `timestamp_us = 1 240 000` (`0x0012EBC0`).

```
offset  bytes
0x00    43 5A 00 03 00 00 18 00 01 00 00 00 C0 EB 12 00
0x10    00 00 00 00 21 00 00 00 01 00 00 05 D0 02 1E 00
0x20    01 00 00 09 3D 00 00 00 09 00 67 42 00 1F E9 01
0x30    40 7B 20 04 00 68 CE 38 80
```

Desglose:

```
43 5A              magic
00                 version 0
03                 type VideoConfig
00 00              flags, reserved
18 00              header_len 24
01 00 00 00        seq 1
C0 EB 12 00 00 00 00 00   timestamp_us 1 240 000
21 00 00 00        payload_len 33 (= 20 + 9 + 4)
--
01                 codec 1 = H.264
00                 reserved
00 05              width 1280
D0 02              height 720
1E 00              fps_num 30
01 00              fps_den 1
00 09 3D 00        bitrate_bps 4 000 000
00 00              rotation_deg 0
09 00              sps_len 9
67 42 00 1F E9 01 40 7B 20    SPS
04 00              pps_len 4
68 CE 38 80        PPS
```

Total del mensaje: **57 bytes**.

---

## 9. `VideoFrame` (type `0x04`)

### 9.1 Payload
El payload es una **copia literal** de lo que produjo el encoder para **un access unit**:

- Formato **Annex-B** (start codes de 4 bytes `00 00 00 01`, o de 3 bytes si el encoder los usa;
  el receptor debe aceptar ambos).
- Puede contener varios NAL units (p. ej. SPS, PPS y el slice IDR en un keyframe).
- **Sin fragmentación a nivel de protocolo**: un `VideoFrame` = un access unit completo. TCP ya
  segmenta. El receptor reserva una vez un buffer de `MAX_VIDEO_FRAME` y lo reutiliza.
- `flags`:
  - `KEYFRAME` (`0x01`): el access unit contiene un IDR (tipo NAL 5).
  - `PARAM_SETS` (`0x02`): el payload lleva SPS/PPS delante del slice. El receptor debe
    alimentar esos parámetros al decodificador antes del slice, y **no** tratarlos como datos
    de imagen.

Ejemplo de payload de un keyframe:

```
00 00 00 01 67 <SPS...>      SPS (NAL type 7)
00 00 00 01 68 <PPS...>      PPS (NAL type 8)
00 00 00 01 65 <slice...>    IDR slice (NAL type 5)
```

y de un frame intermedio:

```
00 00 00 01 41 <slice...>    non-IDR slice (NAL type 1)
```

### 9.2 Ejemplo de cabecera

Keyframe de 1200 bytes (`0x04B0`), `seq = 5`:

```
43 5A              magic "CZ"
00                 version 0
04                 type VideoFrame
01                 flags = KEYFRAME
00                 reserved
18 00              header_len 24
05 00 00 00        seq 5
00 00 00 00 00 00 00 00   timestamp_us (aquí: 0, se abrevia)
B0 04 00 00        payload_len 1200 (= 0x04B0)
```

### 9.3 Política de keyframes (emisor)
| Situación | Acción |
|---|---|
| Inicio del stream | Primer frame = IDR con `PARAM_SETS` |
| Periódico | IDR al menos **cada 1 s** (o cada `fps` frames), configurable |
| Petición del desktop (`Control::RequestKeyframe`) | IDR lo antes posible (`requestKeyFrame` del encoder); objetivo < 100 ms |
| Tras descartar un frame por congestión | IDR inmediato |
| Tras cambiar `VideoConfig` | IDR obligatorio |
| Petición durante un IDR ya en curso | No duplicar: basta con el que viene |

Un GOP máximo de 1 s acota a ~1 s el tiempo de recuperación tras una cadena rota, pero también
infla el bitrate. Es un parámetro del encoder, no del protocolo; 1 s es el valor por defecto.

### 9.4 Efecto de un hueco en `seq` (receptor)
H.264 predice: si se descarta el frame *N*, los frames *N+1…* no son decodificables aunque
lleguen íntegros. Por tanto:

1. Al detectar un hueco de `seq` en `VideoFrame`, marcar la cadena como rota.
2. **Descartar** todos los frames no-IDR hasta el siguiente `KEYFRAME` (no alimentarlos al
   decodificador: solo producirían basura y artefactos visibles).
3. Si el hueco supera **2 s** sin que llegue un IDR, enviar `Control::RequestKeyframe`
   (con límite de frecuencia, §10.3).
4. Contabilizar el evento en las métricas de la sesión.

---

## 10. `Control` (type `0x05`)

### 10.1 Envelope

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `op` | u8 | 1 | Operación (§10.2) |
| 1 | `status` | u8 | 1 | `0` en peticiones; código de resultado en respuestas |
| 2 | `reserved` | u16 | 2 | `0` |
| 4 | `request_id` | u32 | 4 | Lo elige quien pide; la respuesta lo repite |
| 8 | … | — | — | Datos propios de la operación |

Una respuesta es el mismo `op` con el bit `RESPONSE` (`0x04`) en `flags` y `status` relleno.
Payload sin datos: 8 bytes.

### 10.2 Operaciones

| `op` | Nombre | Dirección | Datos | v0 |
|---:|---|---|---|---|
| `0x01` | `RequestKeyframe` | desktop → teléfono | ninguno | **sí** |
| `0x02` | `Pause` | desktop → teléfono | ninguno | **sí** |
| `0x03` | `Resume` | desktop → teléfono | ninguno | **sí** |
| `0x12` | `SetLens` | desktop → teléfono | `lens_id u8` (`0` trasera, `1` frontal) | **sí** |
| `0x20` | `SetVideoConfig` | desktop → teléfono | `width u16`, `height u16`, `fps_num u16`, `fps_den u16`, `bitrate_bps u32` (12 bytes) | **sí** |
| `0x10`–`0x1F` | resto de cámara (zoom, flash) | desktop → teléfono | §16.2 | no |
| `0x21`–`0x2F` | resto de stream | desktop → teléfono | §16.3 | no |

`Pause` y `Resume` solo se envían si **ambos** anuncian `PAUSE` (`0x0008`). Un
teléfono que no la anuncie responde `status = 1` y el desktop sigue transmitiendo
como en v0 anterior a este cambio.

**Estado inicial:** justo tras el `HelloAck` correcto, el desktop envía una única
`Pause` o `Resume` según interés. El teléfono espera hasta **500 ms** esa
indicación antes de encender la cámara; si no llega, arranca igual que siempre
(compatibilidad con desktops antiguos).

**Semántica de `Pause`:**
- Idempotente: si ya está pausado responde `status = 0`.
- Libera cámara y encoder (LED apagado) pero **no cierra el socket**: la sesión
  sigue viva para `Ping`/`Pong`, `Bye` y el timeout de inactividad de 10 s.
- No se envían `VideoFrame` mientras esté pausado. Las respuestas de control
  siguen teniendo prioridad.

**Semántica de `Resume`:**
- Idempotente: si ya está transmitiendo responde `status = 0`.
- Rearranca cámara y encoder, envía un `VideoConfig` nuevo (SPS/PPS pueden
  cambiar) y a continuación un IDR. El receptor descarta el decoder anterior
  solo cuando la firma de `VideoConfig` cambia.
- Responde `status = 0` en cuanto acepta el arranque; el `VideoConfig` confirma.
  Si no llega vídeo en **5 s**, el desktop reenvía `Resume` con backoff
  (5 s, 10 s, 20 s; máximo 3 reintentos).

**Interés en el desktop:** `should_stream = !manual_pause && (preview_visible ||
vcam_viewers > 0)`. Hasta que exista la cámara virtual, `vcam_viewers = 0`, así
que basta con estar en la página Transmisión con la ventana visible. Los
cambios por navegación o minimizado se aplican en cuanto ocurren; el debounce de
400 ms/2 s se activará cuando aparezca la detección de consumidores virtuales.

**`SetVideoConfig` y `SetLens`** solo se envían si ambos anuncian `REMOTE_CONFIG` (`0x0010`).
Siguen la semántica general de §10.3: idempotentes, con `request_id` y respuesta en ≤ 2 s.
El móvil responde `status = 2` si la combinación no es compatible con su cámara/encoder y
**no cambia nada**; el desktop conserva entonces la configuración anterior. Si acepta,
reinicia cámara y encoder, emite un `VideoConfig` nuevo y un IDR. Un cambio de `fps` también
cambia la firma de configuración del receptor, que debe recrear su cámara virtual.
`bitrate_bps = 0` significa «automático» (lo elige el encoder del teléfono).

### 10.3 Semántica
- Toda petición **espera respuesta** con el mismo `op`, `RESPONSE` y el mismo `request_id`.
  Timeout de respuesta: **2 s** ⇒ se marca como fallida pero **no** se cierra la conexión.
- `status` en respuestas: `0` = OK, `1` = no soportado, `2` = valor inválido, `3` = ocupado,
  `4` = fallo interno. `1` es la respuesta obligatoria a una `op` desconocida (nunca cerrar por
  una op desconocida: es forward compatibility).
- `RequestKeyframe` con `status = 0` significa "aceptado, el IDR va en camino"; el IDR puede
  tardar hasta un frame.
- `Pause`/`Resume` se responden en **≤ 2 s** con `status = 0` (o `1` si no se soportan). El
  receptor no cierra la conexión si se supera el timeout: reenvía la petición con backoff.
- Límite de frecuencia en el receptor: máximo **1 cambio de estado por segundo** y **1 petición
  de keyframe por 250 ms** (5 por 10 s). Si se supera, se ignora localmente (se sigue mostrando
  el frame congelado y el contador se reporta en métricas). Esto evita que un decodificador roto
  genere una tormenta de IDRs que empeore la congestión.

---

## 11. `Ping` / `Pong` y keepalive

### 11.1 Payload

`Ping` (type `0x06`, 12 bytes):

| Offset | Campo | Tipo | Bytes |
|---:|---|---|---:|
| 0 | `ping_id` | u32 | 4 |
| 4 | `send_time_us` | u64 | 8 |

`Pong` (type `0x07`, 20 bytes):

| Offset | Campo | Tipo | Bytes |
|---:|---|---|---:|
| 0 | `ping_id` | u32 | 4 |
| 4 | `echo_time_us` | u64 | 8 (copia literal de `send_time_us` del `Ping`) |
| 12 | `recv_time_us` | u64 | 8 (reloj del que responde, instante en que recibió el `Ping`) |

Reglas:
- Quien recibe un `Ping` MUST responder un `Pong` **inmediatamente**, sin encolarlo detrás de
  frames de vídeo ni esperar a que termine la escritura en curso (el escritor debe tener
  prioridad para mensajes de control y pong: van delante del frame pendiente).
- Quien recibe un `Pong` cuya `ping_id` no reconoce lo descarta.
- `ping_id` es un contador local del que pregunta, independiente del `seq`.

### 11.2 Uso
- **Keepalive:** el desktop envía `Ping` cada **3 s** cuando no ha enviado nada en ese intervalo.
  Además, cualquier extremo que lleve **2 s** sin poder enviar un frame (cámara pausada) envía
  `Ping` para mantener viva la conexión.
- **RTT:** `RTT = t_llegada_pong − send_time_us` (mismo reloj, el del que pregunta).
- **Desfase de relojes** (`offset`, para medir latencia extremo a extremo, §12.3):
  con `T0 = send_time_us`, `T1 = recv_time_us` del `Pong`, `T2 =` llegada del `Pong`:
  `offset ≈ T1 − (T0 + T2)/2`, con error ±RTT/2. Se suaviza con media exponencial (α = 0.1)
  usando solo las muestras con `RTT < 3 × RTT_mínimo`.
- El RTT también alimenta la adaptación: si el RTT sostenido supera **150 ms** durante 10 s, el
  teléfono baja el bitrate un 25 % y, si sigue subiendo, baja fps o resolución.

### 11.3 Silencio
Si un extremo no recibe **ningún** mensaje durante **10 s**, considera la conexión muerta, envía
`Bye(TIMEOUT)` (mejor esfuerzo, con 500 ms de plazo) y cierra.

---

## 12. `Bye` (type `0x08`) y métricas

### 12.1 Payload

| Offset | Campo | Tipo | Bytes | Descripción |
|---:|---|---|---:|---|
| 0 | `reason` | u8 | 1 | §12.2 |
| 1 | `reserved` | u8 | 1 | `0` |
| 2 | `msg_len` | u16 | 2 | `0..128` |
| 4 | `msg` | bytes | `msg_len` | UTF-8, diagnóstico para logs/UI |

### 12.2 Motivos

| Código | Nombre | Quién | Significado |
|---:|---|---|---|
| 0 | `NORMAL` | ambos | Cierre ordenado (usuario pulsa "desconectar") |
| 1 | `APP_QUIT` | ambos | La app se está cerrando |
| 2 | `TIMEOUT` | ambos | Silencio > 10 s |
| 3 | `PROTOCOL_ERROR` | ambos | Mensaje inválido; se cierra |
| 4 | `UNKNOWN_TYPE` | ambos | Tipo de mensaje desconocido |
| 5 | `PAYLOAD_TOO_LARGE` | ambos | Longitud por encima del límite del tipo |
| 6 | `AUTH_FAILED` | servidor | Cierre por autenticación cuando ya no cabe usar `HelloAck` (reservado, poco frecuente) |
| 7 | `CAMERA_ERROR` | teléfono | El encoder o la cámara fallaron |
| 8 | `SHUTDOWN` | servidor | El desktop se está cerrando |
| 9 | `REPLACED` | servidor | Otra conexión tomó el relevo (reconexión con `resume`) |
| 10 | `INTERNAL` | ambos | Fallo interno no recuperable (memoria, IO inesperada) |

Los motivos `NORMAL`, `APP_QUIT` y `SHUTDOWN` son **terminales**: quien los recibe
cierra la sesión, invalida el `resume_token`, rota el QR (en el desktop) y **no programa
reconexión** (en el teléfono). Un `CAMERA_ERROR` u otros motivos de error no son terminales:
la sesión se conserva 60 s para permitir `resume`. Un `Bye` es siempre una notificación de
desconexión deliberada; el receptor MUST NOT responder con otro `Bye` (§12.1).

Tras enviar `Bye`, el emisor cierra el socket (half-close de escritura y `close` al cabo de
500 ms). El receptor de un `Bye` MUST cerrar sin responder otro `Bye`.

### 12.3 Métricas (no viajan por el protocolo en v0)
Se calculan localmente y se muestran en el panel del hito 6: `fps` recibidos, `kbps`, frames
descartados por el emisor (`huecos de seq`), frames descartados por el receptor (ventana llena),
errores de decodificación, `RTT` p50/p95 y latencia estimada extremo a extremo
`≈ t_recepción_desktop − (timestamp_frame − offset)` con el `offset` de §11.2.

---

## 13. Desconexión, reconexión y emparejamiento

### 13.1 Cierre ordenado
1. El que cierra envía `Bye` con un motivo explícito (§12.2). El móvil envía
   `Bye(NORMAL)` al pulsar «Detener» y `Bye(APP_QUIT)` al cerrar la app; el desktop envía
   `Bye(NORMAL)` al pulsar «Desconectar» y al cerrar la ventana.
2. Cierra el socket; el otro extremo ve el `Bye` (o un `EOF` si la red falló) y pasa a
   `CLOSED` sin responder `Bye`.
3. Si el motivo es terminal, ninguno de los dos conserva la sesión: hay que escanear el QR
   otra vez. Si no lo es, el móvil aplica el backoff de §13.4 con `resume`.

### 13.2 Desconexión abrupta (EOF, RST, cable, WiFi)
- El receptor de un `EOF` a mitad de mensaje descarta el mensaje incompleto y cierra.
- El teléfono pasa a `CLOSED` y aplica backoff. El desktop libera la sesión y vuelve a
  `LISTENING` en < 100 ms.
- Si había frames en vuelo, el teléfono MUST pedir un IDR al encoder al reconectar (lo garantiza
  el primer frame tras `VideoConfig`).

### 13.3 Reanudación sin QR
- `HelloAck(OK)` entrega `session_id` + `resume_token` (32 bytes aleatorios, distintos del token
  de emparejamiento).
- El cliente los guarda **en memoria** (no en disco; v0 no recuerda dispositivos entre reinicios).
  Al reconectar usa `auth_method = 1` con ambos.
- El servidor acepta la reanudación si: la sesión existe, el `resume_token` presentado es el
  vigente (comparación en tiempo constante) y no han pasado más de **60 s** desde la desconexión.
  **Cada reanudación rota el token**: el servidor emite uno nuevo y el anterior deja de valer.
- Si la reanudación es válida pero el socket anterior sigue medio vivo, el servidor lo cierra con
  `Bye(REPLACED)` y toma el nuevo (evita que un socket zombi bloquee `BUSY`).
- Si falla ⇒ `HelloAck(NEED_PAIRING)` y el teléfono pide escanear el QR.

### 13.4 Backoff de reconexión (cliente)
`0.5 s, 1 s, 2 s, 4 s, 8 s, 15 s` (tope), con jitter uniforme de ±20 %. Se reinicia a 0.5 s tras
60 s de conexión estable. Nunca reintentar si el último `HelloAck` fue `INVALID_TOKEN`,
`VERSION_UNSUPPORTED` o `NEED_PAIRING`: hay que intervenir (rescanear o actualizar).

### 13.5 Emparejamiento por QR (hito 3)
El desktop muestra un QR con una URI (no JSON: menos bytes, más fácil de validar):

```
camzu://pair?v=1&host=192.168.1.42&port=52183&token=<base64url>
```

| Parámetro | Obligatorio | Descripción |
|---|---|---|
| `v` | sí | Versión del **formato del QR**, `1`. Independiente de la versión del protocolo |
| `host` | sí | IPv4/IPv6 de la interfaz LAN del desktop, o `127.0.0.1` en modo USB |
| `port` | sí | Puerto TCP (por defecto **52183**, configurable) |
| `token` | sí | Token de emparejamiento de 32 bytes en **base64url sin padding** (43 caracteres) |
| `fp` | no | Reservado para v1: huella del certificado TLS (§16.4) |

Reglas:
- El QR se genera al pulsar "Emparejar" y **no** antes; se invalida a los 300 s o al usarse.
- El teléfono valida `v = 1`, decodifica el token a 32 bytes exactos y rechaza la URI si algo no
  cuadra (no intenta "adivinar").
- El teléfono no guarda el token en disco; lo mantiene solo mientras dura el intento.
- **Modo USB** (`adb reverse tcp:52183 tcp:52183`): el QR puede omitirse o llevar
  `host=127.0.0.1`; el token sigue siendo necesario. `adb reverse` reenvía al mismo puerto del
  desktop, así que el handshake es idéntico.

---

## 14. Baja latencia: reglas del emisor y del receptor

### 14.1 Presupuesto (objetivo hito 1, 720p30 por WiFi)

| Etapa | Típico | Peor |
|---|---:|---:|
| Exposición + fotograma del sensor | 16 ms | 33 ms |
| Encoder H.264 (hardware) | 8 ms | 25 ms |
| Cola de envío (≤ 1 frame) | 0–33 ms | 33 ms |
| Red WiFi LAN | 2 ms | 20 ms |
| Lector + decodificador | 8 ms | 25 ms |
| Publicación / presentación | 16 ms | 16 ms |
| **Total** | **~55 ms** | **~150 ms** |

### 14.2 Emisor (Android)
1. **Nunca bloquear el hilo del encoder.** Un hilo escritor dedicado consume de un canal
   acotado a **capacidad 1** (`try_send`); si está lleno, se aplica §14.4.
2. **Un `write_all` por mensaje**, socket con `TCP_NODELAY` (Nagle añade hasta 40 ms). Si el
   runtime permite *scatter-gather* (`writev`), enviar cabecera y payload en una sola llamada;
   si no, dos `write` consecutivos: con `TCP_NODELAY` el segundo sale de inmediato y no añade
   un segmento de espera. Evitar copiar un frame entero solo para unir cabecera y payload.
3. **No agrupar** varios frames en una escritura ni dormir entre frames: el ritmo lo marca el
   encoder.
4. **Timeout de escritura de 500 ms** (`SO_SNDTIMEO`). Si se supera, el enlace está atascado:
   cerrar la conexión (reconectar con backoff es más rápido que arrastrar 10 s de cola).
5. Al descartar frames, **pedir keyframe** al encoder inmediatamente.
6. `SO_SNDBUF` moderado (256–512 KiB). Buffers grandes esconden el problema y solo añaden latencia.
7. El servicio en primer plano mantiene el WiFi despierto (`WifiLock`/`PARTIAL_WAKE_LOCK`) para
   que no aparezcan picos de cientos de ms por ahorro de energía.

### 14.3 Receptor (desktop)
1. **Un hilo lector que nunca deja de leer**, incluso con la UI pausada o sin consumidor: lee y
   descarta. Si el lector se bloquea, TCP propaga la presión al teléfono y todo se llena.
2. **Ventana de 1 frame (latest-wins).** El lector publica el frame en un buffer de un solo slot
   protegido por un candado corto o un `swap` atómico. El decodificador toma siempre el último;
   el anterior se descarta sin decodificar. Nunca una cola FIFO: una cola *es* latencia.
3. Si la decodificación va por detrás, **saltar** frames hasta el último disponible; si se salta
   un frame no-IDR, aplicar §9.4 y pedir keyframe.
4. `TCP_NODELAY` y `SO_RCVBUF` moderado (256–512 KiB) por la misma razón que en el emisor.
5. Reutilizar buffers (un buffer de `MAX_VIDEO_FRAME` por conexión) y no copiar el payload.

### 14.4 Política de descarte (la parte importante)
Cuando el canal de salida está lleno (hay un frame esperando escritura):

1. **Se descarta el frame nuevo** (el que acaba de salir del encoder), no el que ya está en cola:
   el que está en cola ya está a medio enviar o se enviará en microsegundos.
2. Se marca `awaiting_idr = true` y se llama a `requestKeyFrame()`.
3. Mientras `awaiting_idr`, **todos** los frames no-IDR se descartan (son indecodificables
   porque su referencia se perdió). Al llegar el IDR se vuelve a la normalidad.
4. Se reduce el bitrate objetivo un 25 % (mínimo 500 kbit/s) y se recupera un 10 % por segundo
   sin descartes. Si tras 5 s de descartes el `kbps` ya es mínimo, bajar fps a 20 y luego a 15;
   después, bajar resolución (720p → 540p → 480p) y volver a emitir `VideoConfig`.

Resultado: la latencia queda acotada por **1 frame + RTT**, a costa de fluidez (fps efectivos) y,
como último recurso, de calidad. Es exactamente el intercambio que se quiere en una webcam.

### 14.5 Reglas de comportamiento en el receptor si no hay frames
- Frame congelado durante > 500 ms ⇒ mantener el último frame en pantalla y mostrar el indicador
  de "reconectando" en la UI (no vaciar la ventana).
- Sin frames > 2 s ⇒ intentar `RequestKeyframe`; > 10 s ⇒ §11.3.

---

## 15. Casos de error (tabla de referencia)

| Caso | Detección | Quién actúa | Acción |
|---|---|---|---|
| Puerto cerrado / host inalcanzable | error de `connect` | cliente | backoff §13.4 |
| `Hello` no llega en 5 s | timeout | servidor | cerrar, sin `Bye` |
| `HelloAck` no llega en 3 s | timeout | cliente | cerrar y reintentar |
| Magic incorrecto | parseo | ambos | cerrar sin respuesta (no es este protocolo) |
| `version` ≠ 0 | parseo | servidor/cliente | `Bye(PROTOCOL_ERROR)`; en `Hello`, `HelloAck(VERSION_UNSUPPORTED)` |
| `type` desconocido | parseo | ambos | `Bye(UNKNOWN_TYPE)` y cerrar |
| `header_len` fuera de `[24, 64]` | parseo | ambos | `Bye(PROTOCOL_ERROR)` y cerrar |
| `payload_len` > límite del tipo | cabecera | ambos | `Bye(PAYLOAD_TOO_LARGE)` y cerrar **antes** de leer el payload |
| Payload exacto pero campos internos incoherentes (width impar, fps 0, sps_len desbordado) | parseo del payload | ambos | `Bye(PROTOCOL_ERROR)` |
| Token inválido / caducado / usado | verificación | servidor | `HelloAck(INVALID_TOKEN)` y cerrar |
| 6.º fallo de token de la misma IP en 60 s | contador | servidor | `HelloAck(RATE_LIMITED)` y cerrar |
| Segundo cliente con la sesión activa | `Hello` nuevo | servidor | `HelloAck(BUSY)`, salvo reanudación válida ⇒ `Bye(REPLACED)` al viejo |
| `VideoFrame` antes de `VideoConfig` | orden | servidor | `Bye(PROTOCOL_ERROR)` |
| Escritura bloqueada > 500 ms | `SO_SNDTIMEO` | ambos | cerrar (en el cliente: backoff) |
| Silencio > 10 s | temporizador | ambos | `Bye(TIMEOUT)` y cerrar |
| Sin IDR decodificable > 2 s | decodificador | servidor | `Control(RequestKeyframe)` (con límite) |
| Hueco de `seq` | contador | servidor | descartar non-IDR hasta el IDR, contar en métricas |
| `op` de control desconocida | parseo | ambos | responder `Control(RESPONSE, status = 1)`, **no** cerrar |
| Respuesta de control no llega en 2 s | timeout | ambos | marcar fallida, seguir |
| `Pong` con `ping_id` desconocido | verificación | ambos | descartar |
| Cámara o encoder fallan | callback de error | teléfono | `Bye(CAMERA_ERROR)` y detener el servicio |
| Fin de memoria al reservar payload | asignación | ambos | `Bye(INTERNAL)` y cerrar (nunca `abort`) |

---

## 16. v1 / futuro (reservado, **no implementar**)

> Todo lo de esta sección existe solo para que v0 no bloquee la evolución: los números de tipo y
> de operación están reservados y no se reutilizarán con otro significado.

### 16.1 Audio (Opus)
Mismo framing, mensajes nuevos:

- `AudioConfig` (`0x09`): `codec u8 (1 = Opus)`, `sample_rate u32` (48 000), `channels u8` (1 o 2),
  `frame_us u16` (20 000), `bitrate_bps u32`, `opus_head_len u16` + `OpusHead` de pre-skip (RFC 7845).
- `AudioFrame` (`0x0A`): payload = un paquete Opus crudo. `timestamp_us` = instante de captura del
  primer sample (mismo reloj que el vídeo).
- Sincronía A/V: como vídeo y audio comparten el reloj del teléfono, el desktop los alinea por
  `timestamp_us` con un offset calculado en su propio reloj vía `Ping`/`Pong` (§11.2). Sin
  mensaje de sincronía adicional.
- En Linux se publica en un nodo PipeWire; en Windows hacia VB-Cable.

### 16.2 Control de cámara (hito 6)
| `op` | Nombre | Datos |
|---:|---|---|
| `0x10` | `SetZoom` | `zoom_x100 u16` (100 = 1.0×) |
| `0x11` | `SetFlash` | `mode u8` (0 off, 1 torch, 2 auto) |
| `0x12` | `SetLens` | **promovida a v0.3, ver §10.2** |
| `0x13` | `SetFocusPoint` | `x u16`, `y u16` normalizados a 0..1000 |
| `0x14` | `ListCapabilities` | respuesta: número de lentes, rango de zoom, resoluciones soportadas |

### 16.3 Control de stream
| `op` | Nombre | Datos |
|---:|---|---|
| `0x20` | `SetVideoConfig` | **promovida a v0.3, ver §10.2** |

`Pause`, `Resume`, `SetVideoConfig` y `SetLens` viven en §10.2; el resto de esta tabla queda
reservado para futuras opciones de stream.

El teléfono puede rechazar con `status = 2` si su encoder no soporta esa combinación; el desktop
debe entonces quedarse con lo que ya había.

### 16.4 Otros
- **UDP:** transporte alternativo con los mismos mensajes; `VideoFrame` necesitaría fragmentación
  (`frame_id`, `frag_index`, `frag_count`) y un pequeño jitter buffer. Solo si la medición del
  hito 1 demuestra que TCP no llega a 150 ms.
- **Cifrado:** TLS 1.3 con certificado autofirmado; la huella SHA-256 va en el QR (`fp`) para
  fijar el certificado (no hay CA en LAN). Alternativa más ligera: Noise XX con clave estática en
  el QR.
- **Multi-cliente:** el desktop serviría a N teléfonos; el protocolo no cambia (una sesión por
  conexión), solo el servidor.
- **Recuerdo de dispositivos:** token de larga duración por `client_id` (UUID de 16 bytes en el
  `Hello`) para no reescanear el QR en cada arranque.

---

## Apéndice A — Constantes de v0

```
MAGIC              = 43 5A              ("CZ")
VERSION            = 0
HEADER_LEN         = 24
MAX_HEADER_LEN     = 64
MAX_PAYLOAD        = 4 194 304
MAX_VIDEO_FRAME    = 4 194 304
MAX_VIDEO_CONFIG   = 4096
MAX_CONTROL        = 4096
MAX_HELLO          = 512
MAX_HELLO_ACK      = 512
MAX_BYE            = 256
MAX_PING           = 32
MAX_PONG           = 32
DEFAULT_PORT       = 52183
TOKEN_LEN          = 32
DEVICE_NAME_MAX    = 64
HELLO_TIMEOUT_MS   = 5000     (servidor esperando Hello)
HELLO_ACK_TIMEOUT_MS = 3000   (cliente esperando HelloAck)
WRITE_TIMEOUT_MS   = 500
CONTROL_TIMEOUT_MS = 2000
IDLE_TIMEOUT_MS    = 10000
PING_INTERVAL_MS   = 3000
TOKEN_TTL_S        = 300
RESUME_WINDOW_S    = 60
KEYFRAME_MAX_INTERVAL_MS = 1000
INITIAL_CONTROL_WAIT_MS  = 500     (teléfono esperando Pause/Resume tras HelloAck)
STREAM_STATE_MAX_PER_S   = 1
RESUME_VIDEO_TIMEOUT_MS  = 5000
RESUME_MAX_RETRIES       = 3
PREVIEW_MAX_W/H          = 480/270 (solo desktop, no viaja en el protocolo)
```

## Apéndice B — Checklist de conformidad

Emisor (teléfono):
- [ ] `seq` incrementa en 1 por mensaje y se consumen los números de frames descartados.
- [ ] Un `write_all` por mensaje, `TCP_NODELAY`, sin esperas artificiales.
- [ ] Cola de salida de capacidad 1 y política de descarte de §14.4 con `requestKeyFrame`.
- [ ] `VideoConfig` antes del primer frame y tras cualquier cambio; el siguiente frame es IDR.
- [ ] IDR al menos cada 1 s y a petición.
- [ ] `timestamp_us` = PTS del encoder, no un reloj nuevo por frame.
- [ ] Responde `Ping` con `Pong` sin encolarse detrás de frames.

Receptor (desktop):
- [ ] Valida cabecera en el orden de §3.2 y rechaza longitudes antes de reservar memoria.
- [ ] Lector dedicado que nunca se bloquea por la UI; ventana de 1 frame *latest-wins*.
- [ ] Soporta start codes de 3 y 4 bytes; aplica `PARAM_SETS` antes del slice.
- [ ] Huecos de `seq` ⇒ descartar non-IDR hasta el IDR y pedir keyframe (con límite).
- [ ] `RequestKeyframe` accesible desde la UI y automático cuando el decoder se atasca.
- [ ] Anuncia `PAUSE`, envía el estado inicial tras `HelloAck` y reenvía `Resume` con backoff.
- [ ] Deja de enviar `VideoFrame` en pausa sin cerrar el socket ni los `Ping`.
- [ ] `Ping` cada 3 s y cálculo de RTT y offset con suavizado.
- [x] `Bye` en todos los cierres ordenados (también del móvil); no responde `Bye` a un `Bye`.
- [x] Distingue `Bye` terminal (sin reconexión, QR nuevo) de un corte temporal (`resume`).

---

## Registro de cambios

| Fecha | Versión | Cambio |
|---|---|---|
| 2026-11-20 | v0 (borrador) | Framing de 16 bytes, tipos 0–4, sin handshake definido |
| 2026-11-20 | **v0 (final)** | Magic `"PC"` → **`"CZ"`**; cabecera de **24 bytes** con `version`, `header_len` y `seq`; tipos renumerados (0 = inválido, `Hello` = 1 … `Bye` = 8); `HelloAck` con sesión y token de reanudación; `Control` con envelope y `RequestKeyframe`; `Ping`/`Pong` con medida de desfase; límites de tamaño, timeouts y tabla de errores; política de descarte y keyframes; QR y reconexión; audio y control de cámara reservados para v1 |
| 2026-11-23 | **v0.1** | Bit 3 de capacidades pasa de `ADAPTIVE_BITRATE` (reservado) a **`PAUSE`**. Nuevas ops `Control`: **`Pause` (`0x02`)** y **`Resume` (`0x03`)**, idempotentes y sujetas a negociación. Estado inicial tras `HelloAck`, espera de 500 ms en el teléfono, reintento de `Resume` con backoff y `should_stream = !manual_pause && (preview_visible || vcam_viewers)`. Sin cambios en framing, tipos de mensaje ni política de descarte |
| 2026-11-26 | **v0.2** | Desconexión coordinada: el móvil envía `Bye(NORMAL/APP_QUIT)` y el desktop `Bye(NORMAL/SHUTDOWN)` al cerrar la ventana. Se declara `INTERNAL (10)` y se definen motivos **terminales** (`NORMAL`, `APP_QUIT`, `SHUTDOWN`): invalidan `resume_token`, rotan el QR y desactivan el backoff. `CAMERA_ERROR` sigue siendo recuperable. Sin cambios en framing, tipos ni capacidades |
| 2026-11-26 | **v0.3** | Bit 4 `REMOTE_CONFIG (0x0010)` y operaciones promovidas `SetLens (0x12, 1 byte)` y `SetVideoConfig (0x20, 12 bytes: w/h/fps_num/fps_den/bitrate)`. El móvil responde `status=2` si no admite la combinación. `fps` entra en la firma de `VideoConfig` para recrear la cámara virtual. Sin cambios en framing ni tipos de mensaje |
