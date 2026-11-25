# Plan de implementación: cámara virtual en Windows (Hito 4)

> Documento de diseño. La fuente de verdad del protocolo sigue siendo
> `docs/PROTOCOL.md`; el estado de los hitos, `docs/PLAN.md`. Este documento
> desarrolla el Hito 4 y las fases 4 y 6 de `docs/plan-rendimiento.md`.
> Responsable sugerido: `@vcam`. Consumidores: `@rust-core`, `@ui`, `@docs`.

## 1. Objetivo y restricciones

Hacer que el stream H.264 del teléfono aparezca como «Camzu Camera» en OBS,
Zoom, Teams y el navegador, **sin convertir el proyecto en un consumidor de
recursos**:

- **PC**: CPU en reposo < 1 % de un núcleo; ningún buffer RGBA a resolución
  completa; RAM estable en 10 min; latencia p95 sin empeorar > 5 ms.
- **Teléfono**: el sensor y el encoder deben apagarse (`Pause`) en cuanto nadie
  esté usando la cámara virtual. El ahorro de batería depende de esto, no de la
  cámara virtual en sí.

**No hay cambios de protocolo.** `docs/PROTOCOL.md` §10.2 ya define
`should_stream = !manual_pause && (preview_visible || vcam_viewers > 0)`; lo que
falta es producir por fin ese `vcam_viewers` en Windows.

## 2. Estado actual del código

| Pieza | Estado |
|---|---|
| `crates/core/src/lib.rs` | `Frame` YUV (I420/NV12) con planos, strides y `full_range`; trait `VirtualCamera` con `preferred_format() -> Nv12`, `start`, `write_frame`, `stop` **y la ruta sin copia** `begin_frame`/`commit_frame`/`cancel_frame` (`FrameBuffer<'a>` con planos prestados). |
| `crates/core/src/decode.rs` | `H264Decoder` produce YUV bajo demanda (`FrameTargets { yuv, preview_max }`) y preview RGBA ≤ 480×270; `swscale` cacheado. Con `decode(..., Some(&mut buffer))` escribe **directo en el buffer del backend** (copia si el formato coincide, una sola pasada de `swscale` si no). |
| `crates/core/src/server.rs` | `StreamRequest { streaming, preview, vcam_viewers }` y `ServerHandle::set_vcam_viewers()`. `Server::with_vcam()` instala el backend en el hilo `camzu-decode`; `yuv = request.vcam_viewers > 0` y se usa `begin_frame`/`commit_frame` cuando hay viewers. |
| `crates/app/src/ui.rs` | `apply_interest()` ya calcula `should_stream = !manual_pause && (preview || vcam_viewers > 0)`; el timer de 1 s publica el contador `AtomicU32` de viewers. |
| `crates/vcam-ipc/` | **Hecho**: anillo NV12 portable con seqlock (`RingWriter`/`RingReader`), `MappedFile` de Windows, CLSID fijo y contador atómico de viewers en la cabecera. Es el canal entre `Camzu.exe` y FrameServer. |
| `crates/vcam-windows/` | **Hecho**: `register()` registra la DLL COM y `MFCreateVirtualCamera` en un hilo propio; `begin_frame`/`commit_frame` publican NV12 directo; `stop` suelta el anillo pero mantiene la cámara registrada mientras la app esté abierta. |
| **Nuevo** `crates/vcam-windows-source/` | **Hecho y probado en Windows 11**: DLL COM con `DllGetClassObject` que entrega un `IMFActivate`; `ActivateObject` devuelve un `IMFMediaSourceEx` con atributos de source y de stream (`MF_DEVICESTREAM_*`, perfil legacy), `IMFMediaEventGenerator` y `IMFGetService`. Entrega `IMFSample` NV12 desde el anillo (o barras de color mientras no haya escritor) y publica el contador de viewers. |
| **Nuevo** `crates/vcam-verify/` | **Hecho**: `vcam-verify` activa el CLSID como `IMFActivate` y valida un `IMFSample` con `MFCreateSourceReaderFromMediaSource`; `vcam-device-diag` enumera las cámaras MF (permite ver «Camzu Camera (Windows Virtual Camera)»). |
| `docs/PLAN.md` Hito 4 | Tres casillas sin marcar. |

> El *plumbing* portable (API sin copia, contador de viewers y `should_stream`) ya
> está implementado y cubierto por `crates/core/tests/server_e2e.rs`; lo que falta
> es el backend Windows: anillo en shared memory + media source COM.

## 3. Decisión de arquitectura

`MFCreateVirtualCamera` (Windows **build 22000+**, `mfsensorgroup.dll`, en el
crate `windows` bajo `Win32_Media_MediaFoundation`) **no entrega el media source
a la app**: registra un dispositivo cuyo `sourceId` es el CLSID de un media
source COM que **FrameServer activa en otro proceso**. El callback de
`IMFVirtualCamera::Start` solo notifica eventos
(`MF_FRAMESERVER_VCAMEVENT_EXTENDED_SOURCE_*`). Por tanto hacen falta dos
piezas y un canal entre ellas:

```
 Camzu.exe                                   FrameServer (proceso de Windows)
 ┌────────────────────────────┐              ┌──────────────────────────────────┐
 │ reactor tokio (server.rs)  │              │ camzu-vcam-source.dll (COM)      │
 │ hilo camzu-decode (YUV)    │──shared mem─>│ IMFMediaSource / IMFMediaStream  │
 │ WindowsVirtualCamera       │   NV12       │ -> IMFSample NV12 -> OBS/Zoom/...│
 │ MFCreateVirtualCamera      │<─eventos─────│ SOURCE_START / SOURCE_STOP       │
 └────────────────────────────┘              └──────────────────────────────────┘
```

- **Shared memory file-backed** (no objetos kernel con nombre: FrameServer tiene
  namespaces aislados). Un único anillo de 2–3 slots con generation counter,
  compartido por todos los consumidores.
- **Un solo `IMFMediaSource`** por dispositivo, con un único media type
  `MFVideoFormat_NV12`. Sin negociación dinámica en v1.
- La DLL COM y el escritor comparten el mismo módulo de IPC dentro de
  `crates/vcam-windows` / `crates/vcam-windows-source`.

### 3.1 Corrección al borrador inicial: `vcam_viewers`, no `vcam`

El primer borrador proponía `StreamRequest.vcam: bool` y `yuv = request.vcam`.
**Eso era incorrecto**: activaría la salida YUV a resolución completa desde el
arranque, aunque no hubiera ningún consumidor, contradiciendo
`docs/plan-rendimiento.md` §2.3. La señal correcta es el contador:

```rust
pub struct StreamRequest {
    pub streaming: bool,
    pub preview: bool,
    pub vcam_viewers: u32, // SOURCE_START (+) / SOURCE_STOP (-)
}
```

- `ServerHandle::set_vcam_viewers(n)` actualiza el `watch`.
- En el reactor, al construir `DecodeFrame`: `yuv: request.vcam_viewers > 0`.
  El reactor ya tiene el `StreamRequest` a mano, así que **no hay que pasar el
  `watch` al hilo de decode**.
- `WindowsVirtualCamera::write_frame()` no copia nada si `viewers == 0`; el
  media source reenvía el último buffer con timestamp nuevo (coste ≈ 0).
- El registro del dispositivo MF es estado de la app, **no** un flag del
  pipeline de vídeo.

### 3.1.1 Implementación real del contador de viewers
El borrador proponía usar el callback de `IMFVirtualCamera::Start` para recibir
`SOURCE_START`/`SOURCE_STOP`. Es innecesario: el media source se ejecuta en
FrameServer y puede escribir directamente un `AtomicU32` en la cabecera del
fichero compartido (`VIEWERS_OFF`). `Camzu.exe` lo lee en su timer de 1 s. Así
evitamos implementar `IMFAsyncCallback` y añadir MF al hilo de la UI.

### 3.2 Registro del dispositivo y cambio de resolución

- Registrar el dispositivo **al arrancar** con media type por defecto
  `1280×720@30`. Si solo se registrara al llegar el primer `VideoConfig`, nadie
  podría abrir la cámara antes de que el teléfono transmita, y por tanto nunca
  aparecería un viewer (problema de huevo y gallina).
- Cuando llegue un `VideoConfig` con firma distinta (w/h/SPS/PPS), recrear el
  dispositivo MF. Es raro y cuesta cero en régimen permanente; **no** escalar
  cada frame para adaptarlo al formato anunciado.
- Conversión I420 → NV12: **una sola** pasada de `swscale` cacheada en
  `decode.rs`, escribiendo **directo en el slot del anillo** con
  `VirtualCamera::begin_frame()`. Si el decoder ya entrega NV12 (decode por
  hardware, ver fase 0) el camino es un `memcpy` por plano. Respetar
  `FrameBuffer.full_range`.

### 3.3 Anillo compartido: seqlock, no «último gana» a secas

El escritor y FrameServer corren en procesos distintos y a ritmos distintos. Sin
sincronización, el lector puede copiar un frame **a medio escribir** (imagen
rasgada) justo cuando llega el siguiente. El anillo usa:

- **2–3 slots** con `slot_state` atómico: `FREE`, `WRITING`, `READY`, `READING`.
- El escritor reclama un `FREE`, lo marca `WRITING`, escribe y lo publica como
  `READY` con `generation += 1`.
- El lector toma el `READY` de mayor `generation`, lo marca `READING`, copia y lo
  devuelve a `FREE`. Un slot `READING` no se reescribe: el escritor pasa al
  siguiente y, si todos están ocupados, **descarta** el frame (latest-wins).
- Nunca se bloquea el hilo `camzu-decode` esperando al lector; el coste de un
  frame descartado es cero.

Esto sustituye al «generation counter» del borrador, que no impedía leer a la
vez que se escribía.

### 3.4 MF vs DirectShow: por qué no se implementan ambos

| Criterio | Media Foundation (`MFCreateVirtualCamera`) | Filtro DirectShow (estilo OBS) |
|---|---|---|
| Soporte oficial | Sí, API documentada desde Win 11 22000 | No; funciona por convención de FrameServer/`CLSID_VideoInputDeviceCategory` |
| Windows 10 | No (requiere 22000+) | Sí |
| Consumo | FrameServer obligatorio, 2 procesos + IPC | El filtro vive en el proceso consumidor; sin IPC |
| Compatibilidad apps | Cámara, Teams, Zoom, Chrome (MF por defecto) | OBS sí; Chrome/Teams dependen del puente DS→MF |
| Esfuerzo | Alto (COM media source + registro) | Medio (filtro + registro) |
| Riesgo | Empaquetado/registro COM | API no soportada; puede romperse |

**Decisión:** MF es la opción principal. DirectShow queda como plan B documentado
solo si la fase 0 demuestra que el registro/empaquetado MF es inviable o si hay
que dar soporte a Windows 10. No se implementan los dos.

## 4. Cambios por componente

| Archivo / crate | Cambio |
|---|---|
| `Cargo.toml` (workspace) | Añadir `windows` (features indicativas: `Win32_Foundation`, `Win32_Media_MediaFoundation`, `Win32_Media_KernelStreaming`, `Win32_System_Com`, `Win32_System_Memory`, `Win32_Storage_FileSystem`). Confirmar la lista exacta en la fase 0. |
| `crates/vcam-windows/Cargo.toml` | Dependencias Windows solo en `[target.'cfg(windows)'.dependencies]`; el crate debe seguir compilando en Linux (CI). |
| `crates/vcam-windows/src/lib.rs` | Reexportar `WindowsVirtualCamera`; módulo `win/` bajo `#[cfg(windows)]`, stub en otros SO. |
| `crates/vcam-windows/src/win/` | **Hecho (lado escritor)**: anillo NV12 file-backed con seqlock (§3.3), `begin_frame`/`commit_frame`/`cancel_frame` sin COM, fallback `write_frame` I420→NV12. Pendiente: `MFCreateVirtualCamera` + callback de viewers. |
| **Nuevo** `crates/vcam-ipc/` | **Hecho**: layout del anillo portable (`RingWriter`/`RingReader` con estados atómicos), `RingFrame` prestado (sin depender de `camzu-core`/FFmpeg), `MappedFile` de Windows y ruta compartida `%LOCALAPPDATA%\Camzu\vcam-frame.bin`. Tests de ida y vuelta, slots ocupados y cancelación. |
| `crates/core/src/decode.rs` | **Hecho**: `decode(..., direct: Option<&mut FrameBuffer>)` escribe directo en el buffer del backend; `swscale` cacheado por (src, dst). |
| `crates/core/src/server.rs` | **Hecho**: `StreamRequest.vcam_viewers`, `ServerHandle::set_vcam_viewers()`, `Server::with_vcam()`, `DecodeFrame.yuv = request.vcam_viewers > 0` y ruta `begin_frame`/`commit_frame` en `decode_loop`. Pendiente: `stop()` del backend al cerrar y recrear el dispositivo en `DecodeJob::Configure` con firma nueva. |
| `crates/app/src/ui.rs` | **Hecho**: `apply_interest()` ya usa `(preview \|\| vcam_viewers > 0)` y el timer publica el contador. Pendiente: chip «N apps usando la cámara», aviso de permiso/Windows antiguo. |
| `crates/app/src/main.rs` | `--no-vcam`, `--install-vcam`, `--uninstall-vcam` (registro COM y ciclo de vida del dispositivo). Backend enlazado solo con `#[cfg(windows)]`. |
| Docs | `README`: permiso Windows «aplicaciones de escritorio → Cámara», registro único de la DLL, uso en OBS/Zoom/Teams; marcar Hito 4 en `PLAN.md` y fases 4/6 en `plan-rendimiento.md`; `BENCHMARKS.md`: CPU/RAM/latencia con 0 y 1 consumidor. |

## 5. Diseño del media source COM

Seguir la estructura del sample *SimpleMediaSource* de
`microsoft/Windows-Camera`:

1. `GetCharacteristics`, `CreatePresentationDescriptor`: un stream con un
   `IMFStreamDescriptor` y un `IMFMediaTypeHandler` que anuncia **un único**
   `MFVideoFormat_NV12`, `MF_MT_FRAME_SIZE`, `MF_MT_FRAME_RATE`,
   `MF_MT_PIXEL_ASPECT_RATIO` 1:1 e `MF_MT_INTERLACE_MODE` progresivo.
2. `Start`/`Pause`/`Stop`/`Shutdown`: encolar `MESourceStarted`,
   `MEStreamStarted`, etc. con `IMFMediaEventQueue` y un `PROPVARIANT` de
   tiempo 0. El queue hace de `IMFMediaEventGenerator` (no reimplementar
   `BeginGetEvent`/`EndGetEvent` a mano).
3. `IMFMediaStream::RequestSample`: crear `IMFSample` con `MFCreateSample` +
   `MFCreateMemoryBuffer`, hacer `Lock`, copiar Y y UV desde el slot `READY` más
   reciente (seqlock de §3.3) y fijar tiempo/duración en unidades de 10 MHz
   (`timestamp_us * 10`), y encolar `MEMediaSample`. Esta copia a la memoria del
   `IMFSample` es **obligatoria**: FrameServer es otro proceso y el buffer debe
   sobrevivir al slot. Si no hay frame nuevo, reutilizar el último `IMFSample`
   cambiando solo el timestamp.
4. Registro: CLSID fijo bajo **`HKLM\Software\Classes\CLSID`** con
   `ThreadingModel=Both`. **No basta HKCU**: el media source lo activan
   FrameServer y Frame Server Monitor (`Local Service` / `Local System`), que no
   ven el HKCU del usuario. La DLL se copia a `%ProgramData%\Camzu` para que esos
   servicios puedan leerla; hace falta administrador (`--install-vcam`).
   `MFVirtualCameraLifetime_Session` para que la cámara desaparezca al cerrar;
   `MFVirtualCameraAccess_CurrentUser` (el dispositivo es por usuario, pero el
   registro COM es global).
5. `DllGetClassObject`/`DllCanUnloadNow` y superar el contador de referencias
   para que FrameServer no descargue la DLL con un stream activo.

## 6. Fases

### Fase 0 — Spike (2–3 días; decide el resto)
- [x] Confirmar build ≥ 22000 y `MFCreateVirtualCamera` accesible desde `windows 0.62`.
      Queda confirmar en el equipo real: si el permiso de privacidad está
      desactivado, `MFCreateVirtualCamera` devuelve `E_ACCESSDENIED` y la app
      sigue funcionando solo con preview.
- [ ] **Spike de decodificación por hardware** (D3D11VA / MFT): medir CPU y
      decodificar 1080p30 con el decoder actual por software. Si la CPU no baja
      del presupuesto (< 1 núcleo en reposo, margen razonable transmitiendo),
      el decode hardware deja de ser «pulido» y pasa a ser requisito del Hito 4.
      No bloquea la fase 1: se puede prototipar el media source con barras.
- [x] **Decisión de empaquetado**: no basta HKCU. FrameServer y Frame Server
      Monitor cargan la DLL con cuentas de servicio, así que el CLSID va en HKLM
      y la DLL en `%ProgramData%\Camzu`. `Camzu.exe --install-vcam` (elevado) lo
      instala; `--uninstall-vcam` lo quita. MSIX/MSI queda para el instalador
      final, pero el registro manual ya funciona.
- [x] Verificar que `#[implement(IMFMediaSource, IMFMediaEventGenerator)]`
      genera la vtable correcta (compila; la validación en FrameServer sigue
      pendiente).
- [ ] Comprobar permiso de privacidad: sin «permitir a apps de escritorio»,
      `MFCreateVirtualCamera` devuelve `E_ACCESSDENIED`. Nunca llamarlo desde el
      hilo de UI (riesgo de deadlock con el diálogo de consentimiento).

### Fase 1 — Prototipo con patrón de color (3–5 días)
- [x] DLL COM + `MFCreateVirtualCamera` + media source que entrega barras NV12
      1280×720@30 (barras generadas una sola vez y reutilizadas).
- [x] Verificar que «Camzu Camera (Windows Virtual Camera)» aparece en la
      enumeración de Media Foundation con `vcam-device-diag` **sin conectar el
      teléfono**. Falta la comprobación visual en la app Cámara y OBS.
- [x] Añadir `vcam_verify` (`cargo run -p camzu-vcam-verify`): activa el CLSID,
      crea un `IMFSourceReader`, lee un `IMFSample` y muestra su tamaño y bytes.
      **Ejecutado en Windows 11**: 1 382 400 bytes NV12 (1280×720) con barras
      SMPTE (`E2` en Y) y salida correcta. La prueba destapó y permitió corregir
      varios bugs: doble `Release` al reconstruir `IMFMediaSource`, guid nulo en
      los eventos, `punkState` nulo en `BeginGetEvent`, falta del evento
      `MENewStream`, stream id 0 y barras sin reservar buffer.

### Fase 2 — IPC y lado escritor (2–3 días)
- [x] Shared memory file-backed (`camzu-vcam-ipc`); anillo de 3 slots con
      seqlock de §3.3; un solo anillo para todos los lectores.
- [x] `begin_frame()`/`commit_frame()` del backend: `swscale` escribe directo en
      el slot, sin `Frame` intermedio; descarta si no hay slot libre
      (latest-wins).
- [x] 0 viewers ⇒ no se pide `begin_frame`; el media source reutiliza el último
      buffer (o barras) y solo cambia el timestamp del `IMFSample`.
- [x] El contador de viewers se publica en la cabecera del anillo y la UI lo
      sondea cada segundo (`UiBridge::set_vcam_viewers`).

### Fase 3 — Conectar decoder y app (1–2 días)
- [x] `set_vcam_viewers()` desde el contador compartido que escribe el media
      source al entrar/salir (`Start`/`Stop`/`Shutdown`).
- [x] `DecodeFrame.yuv` y conversión NV12 en `decode.rs` (ruta `begin_frame`).
- [x] Ciclo de vida: `register()` al arrancar, recreación del dispositivo si
      cambia la resolución y degradación elegante con `--no-vcam`, Windows
      antiguo o permiso denegado (sigue funcionando la preview).
      `--uninstall-vcam` quita el registro COM y sale.
- [ ] Comprobar que la latencia no sube > 5 ms.

### Fase 4 — Viewers y `should_stream` (1 día)
- [ ] Debounce 400 ms / 2 s en `ui.rs` (muchas apps abren la cámara solo para
      enumerar formatos).
- [ ] Pausa manual gana siempre; UI muestra el número de consumidores.
- [ ] Verificar: sin consumidores y ventana en bandeja ⇒ teléfono deja de enviar
      `VideoFrame` en ≤ 2 s y el LED se apaga.

### Fase 5 — Prueba y cierre (2 días)
- [ ] Probar en app Cámara, OBS, Zoom, Teams y Chrome.
- [ ] `cargo fmt`, `cargo clippy --workspace --all-targets -- -D warnings`,
      `cargo test --workspace` en Linux **y** Windows.
- [ ] Documentación, casillas marcadas y números en `BENCHMARKS.md`.

**Orientación: ~10–15 días** de trabajo enfocado, con la fase 0 como punto de
decisión.

## 7. Costes esperados y mitigaciones

| Objetivo | Cómo se cumple | Coste residual / mitigación |
|---|---|---|
| CPU en reposo | 0 viewers ⇒ sin YUV, sin sample pump, sin decodificación completa. | Registro MF inicial y eventos de enumeración; baratos. Medir. |
| CPU transmitiendo | NV12 directo, nunca RGBA full-size; preview ≤ 480×270 solo si visible. | **Dos pasadas** de datos por frame: `swscale`→slot del anillo y slot→`IMFSample` (copia obligatoria). NV12 720p = **1,32 MiB**/frame (~40 MiB/s a 30 fps); 1080p = **2,97 MiB**/frame (~89 MiB/s). Sin la ruta directa serían cuatro pasadas. No intentar zero-copy entre procesos sin medir. |
| RAM | Sin buffer RGBA completo; anillo de 2–3 slots NV12 + buffers de FrameServer. | Anillo: 2 slots 1080p = **5,9 MiB**, 3 slots = **8,9 MiB** (720p: 2,6 / 4,0 MiB). La DLL consume Working Set en FrameServer, no en `Camzu.exe`; contabilizarlo. |
| Batería | `Pause` cuando `viewers == 0`, con debounce. | Teams/Zoom pueden mantener el stream abierto entre llamadas ⇒ el teléfono sigue transmitiendo. Mitigación: pausa manual siempre gana y la UI muestra el número de apps. No prometer ahorro automático al 100 %. |
| Latencia | `write_frame`/`begin_frame` = memcpy o `swscale` corto bajo mutex; ni MF ni COM en el reactor ni en Slint. | +0,1–0,5 ms estimados; criterio: p95 sin empeorar > 5 ms. |

Windows no tiene equivalente a v4l2loopback: la vía oficial MF **siempre**
implica FrameServer + COM + IPC y es estructuralmente más cara que el Hito 2 en
Linux. El ahorro de batería real ya estaba resuelto en el protocolo; aquí solo
se conecta al contador de consumidores de Windows **sin volver a encender el
encoder por defecto**.

## 8. Riesgos y decisiones abiertas

| Riesgo | Decisión propuesta |
|---|---|
| Registro COM insuficiente ⇒ Windows enumera la cámara pero las apps no la inician. | Spike de fase 0; detectarlo en el arranque y explicarlo en la UI. |
| Permiso de cámara denegado ⇒ `E_ACCESSDENIED`. | Mensaje accionable en la UI + documento con el paso de privacidad. |
| Cambio de resolución del móvil ⇒ media type anunciado ya no coincide. | Recrear el dispositivo (raro) y avisar de que hay que reabrir la cámara. No escalado por frame en v1. |
| Color incorrecto (rango limited/full, BT.601/709). | Probar con barras antes de cerrar la fase 3; respetar `Frame.full_range`. |
| Múltiples consumidores a ritmos distintos. | Un anillo compartido con seqlock (§3.3); el lector lento se queda con el frame más reciente y nunca lee uno a medio escribir. |
| CPU alta decodificando 1080p por software. | Spike de decode hardware en fase 0; si no cabe en el presupuesto, D3D11VA/MFT es requisito, no extra. Medir antes de comprometer el media type. |
| Bloqueos MF/COM. | Hilo propio con `CoInitializeEx`; prohibido MF en el reactor o en el event loop de Slint. |

## 9. Referencias

- `docs/PLAN.md` — Hito 4.
- `docs/PROTOCOL.md` §10.2 — `should_stream` y `vcam_viewers`.
- `docs/plan-rendimiento.md` §2.3, §6, Fase 4 y Fase 6.
- `crates/core/src/{lib,decode,server}.rs`, `crates/app/src/ui.rs`.
- Microsoft: `MFCreateVirtualCamera`, `IMFVirtualCamera`, sample
  `Windows-Camera/Samples/VirtualCamera` (SimpleMediaSource).
