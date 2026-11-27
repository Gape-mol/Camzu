# Plan de desarrollo

Estado: marca cada casilla al terminar. Trabaja **un hito a la vez**.
Agente sugerido entre paréntesis.

## Hito 0: Base del proyecto
- [x] Workspace de Cargo con crates `core`, `app`, `vcam-linux`, `vcam-windows`
- [x] `AGENTS.md`, agentes de opencode y este plan
- [x] Repo en Git, primer commit, `cargo build` y `cargo test` pasan
- [x] CI básico en GitHub Actions: `fmt`, `clippy`, `test` en Linux y Windows (`@docs`)
  - `.github/workflows/ci.yml`: matriz `ubuntu-latest` + `windows-latest` con `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings` y `cargo test --workspace`. El `-D warnings` de clippy es también el chequeo de "cero warnings", sin job duplicado. Primera ejecución en GitHub pendiente de confirmar.

## Hito 1: El teléfono transmite y el desktop lo ve
Objetivo: abrir la app Android, y ver tu cámara en una ventana del PC.
- [x] Diseñar protocolo v0: handshake + paquetes de video (`@protocol`)
  - `docs/PROTOCOL.md` v0 cerrada: framing de 24 bytes, `Hello`/`HelloAck` con token de un solo uso, `VideoConfig`, `VideoFrame` (H.264 Annex-B), `Control::RequestKeyframe`, `Ping`/`Pong`, `Bye`; límites, timeouts, política de descarte y QR. Audio y control de cámara reservados para v1.
- [x] Proyecto Android: permisos, CameraX, vista previa local (`@android`)
  - `android/`: Compose + CameraX (`Preview` + `ImageAnalysis` preparada), permisos y `StreamService` (esqueleto). `./gradlew assembleDebug` comprobado.
- [x] Android: codificar H.264 con MediaCodec y enviarlo por TCP (`@android`)
  - `StreamService` captura YUV_420_888 vía CameraX, codifica H.264 y envía `Hello`/`VideoConfig`/`VideoFrame` por TCP; hilo de control responde `Ping` y acepta `RequestKeyframe`. `assembleDebug` comprobado; prueba con teléfono pendiente.
- [x] Core: servidor TCP que recibe y parsea paquetes (`@rust-core`)
  - `protocol.rs` (framing, validación, mensajes y tests), `server.rs` (handshake, token, Ping/Pong, Bye, huecos de seq).
- [x] Core: decodificar H.264 a RGBA (`@rust-core`)
  - `decode.rs` con `ffmpeg-next` 8.1 + swscale; test `server_e2e.rs` con stream H.264 real → RGBA.
- [x] App: ventana Slint que muestra los frames (`@ui`)
  - `crates/app/ui/main.slint`, panel de estado y métricas; token/puerto por CLI.
- [x] Medir latencia extremo a extremo (objetivo: < 150 ms por WiFi)
  - Medido con Motorola Edge 50 Fusion por WiFi LAN: **2–12 ms** a 720×720 y **~6 ms** a 1280×720 @ 30 fps. El panel muestra la estimación en vivo calculada con `Ping`/`Pong` + PTS. El reloj del sensor tiene un desfase fijo respecto al del sistema, así que el `Pong` usa el PTS del último frame como `recv_time_us`.
  - Corrección de color: CameraX entrega los frames directamente a la `Surface` de entrada de `MediaCodec` (sin copiar YUV a mano); antes aparecían manchas verdes/moradas. Resolución final 1280×720.

## Hito 2: Cámara virtual en Linux
Objetivo: elegir "PhoneCam" como webcam en Zoom, OBS o el navegador.
- [ ] Binario de prueba que envía un patrón de colores a v4l2loopback (`@vcam`)
- [ ] Conectar el decodificador con `LinuxVirtualCamera` (`@vcam`)
- [ ] Documentar instalación de `v4l2loopback` (`@docs`)

## Rediseño visual (Figma)
- Aplicado el estilo del archivo de Figma de Camzu en ambas apps: paleta menta/rosa/amarillo/lavanda con tinta `#1F2B3D`, bordes gruesos, sombras duras, tipografías Pixelify Sans y Silkscreen, y mascota Mochi exportada desde el propio Figma.
- Android: nav inferior (Inicio/Cámara/Ajustes), pantallas de inicio, escáner y transmisión con los chips y controles del diseño. Desktop: titlebar, sidebar, vistas Inicio/Transmisión/Ajustes y panel de métricas con barras segmentadas.
- Controles aún no implementados (micrófono, batería, pausa, reduce ruido, etc.) se muestran solo como parte visual, a la espera de conectar su lógica.

## Hito 3: Emparejamiento y modo USB
- [x] QR en el desktop con IP, puerto y token (`@ui`, `@protocol`)
  - El QR se genera al iniciar el desktop con `camzu://pair?v=1&host=...&port=...&token=<base64url>`. El token de un solo uso se invalida tras autenticar; se genera uno nuevo al desconectarse el teléfono.
- [x] Escaneo de QR en Android (`@android`)
  - Escáner propio con `BarcodeView` de ZXing: vertical y con marco cuadrado; valida `v=1`, IP, puerto y token de 32 bytes y rellena los campos. Se cambió de ML Kit a ZXing porque la conversión YUV→NV21 no detectaba el QR. QR ampliado en el desktop para facilitar la lectura.
  - Ajustes en Android: resolución y fps detectados de la cámara, cámara frontal/trasera, idioma (es/en/pt), información de la app y enfoque tocando la vista previa (también aplica a la cámara del servicio).
  - Desktop: `ServerEvent::VideoConfig` muestra resolución y fps anunciados por el móvil en tiempo real.
- [x] Modo USB con `adb reverse` (`@rust-core`)
  - Flag `--usb`: escucha en `127.0.0.1` y el QR usa `host=127.0.0.1`. Documentado en README junto a `adb reverse tcp:52183 tcp:52183`.
- [x] Reconexión automática (`@rust-core`, `@android`)
  - Backoff 0.5–15 s con jitter y `resume_token` en memoria (≤ 60 s). Verificado cortando el WiFi: «reanudación sí» y vídeo restablecido en ~6 s.

## Hito 4: Cámara virtual en Windows
Diseño detallado y decisión de arquitectura en `docs/PLAN-VCAM-WINDOWS.md`.
- [x] Base portable en `core`: `VirtualCamera::begin_frame`/`commit_frame` (escritura
  directa sin `Frame` intermedio), `StreamRequest.vcam_viewers`,
  `Server::with_vcam` y `should_stream = !manual_pause && (preview || viewers > 0)`.
  Cubierto por `crates/core/tests/server_e2e.rs` (NV12 directo y sin viewers).
- [x] `crates/vcam-ipc`: anillo NV12 con seqlock y mapeo de fichero en Windows;
  `crates/vcam-windows` ya crea el anillo y publica frames (`begin_frame`/`commit_frame`).
- [x] Prototipo con `MFCreateVirtualCamera` (`@vcam`): DLL COM
      (`crates/vcam-windows-source`) con `IMFMediaSource`/`IMFMediaStream`,
      barras NV12 de respaldo y registro del CLSID en `HKLM` con la DLL en
      `%ProgramData%\Camzu` (FrameServer no ve `HKCU`). Validado en Windows 11 25H2.
- [x] Integrarlo en la app detrás de `#[cfg(windows)]` (`@vcam`): `register()`
      al arrancar, contador de viewers compartido, `--no-vcam` y
      `--uninstall-vcam`. Degradación elegante si falla MF.
  - La DLL se compila con CRT estático (`.cargo/config.toml`, `+crt-static`) para no
    depender de `vcruntime140.dll` dentro de FrameServer; `scripts/install-vcam.ps1`
    instala elevado, reinicia FrameServer y verifica CLSID/DLL.
  - Comprobado con `vcam-verify` (sample NV12 1280x720) y `vcam-device-diag`
    («Camzu Camera (Windows Virtual Camera)»).
- [ ] Probar en Teams, Zoom, OBS y el navegador

## Hito 5: Micrófono
- [ ] Protocolo: paquetes de audio (Opus) y sincronía A/V (`@protocol`)
- [ ] Android: capturar y codificar audio (`@android`)
- [ ] Linux: nodo virtual de PipeWire (`@vcam`)
- [ ] Windows: salida hacia VB-Cable (`@vcam`)

## Hito 6: Pulido de portafolio
- [ ] Bandeja del sistema y arranque minimizado (`@ui`)
- [x] Panel de métricas: latencia, bitrate, fps (`@ui`)
  - La preview se actualiza solo cuando hay frame y la latencia se calcula con `Ping`/`Pong` + PTS.
- [ ] Control remoto de cámara: zoom, lente, flash (`@protocol`, `@android`, `@ui`)
- [ ] Decodificación por hardware (`@rust-core`)
- [ ] README con GIF, diagrama y decisiones técnicas (`@docs`)
- [ ] Instaladores y release en GitHub (`@docs`)
- [ ] Revisión final de todo el código (`@reviewer`)

## Rendimiento (2026-11-23, `docs/plan-rendimiento.md`)
Trabajo de las fases 1–5 del plan de rendimiento; los números y lo que queda por medir están en
`docs/BENCHMARKS.md`.

- [x] UI del desktop bajo demanda: sin timer de 16 ms, `UiBridge` latest-wins y estrellas con
  `animation-tick()` solo en Transmisión y con la ventana visible. El timer de 1 s solo atiende
  eventos de Windows para la barra de título.
- [x] `Pause`/`Resume` (`CAP_PAUSE`, ops `0x02`/`0x03`) en protocolo, core, UI y Android; el
  teléfono libera cámara/encoder sin cerrar la sesión y espera 500 ms el estado inicial.
- [x] Decodificación en el hilo `camzu-decode`, runtime `current_thread` y sin hilos puente.
- [x] `Frame` con planos YUV/strides, `preferred_format()`, swscale cacheado y preview ≤ 480×270.
- [x] Android: pantalla apagada con overlay + locks, `Starfield` estático al transmitir, encoder
  CBR/prioridad, `CountDownLatch` en vez de `sleep(50)` y escritor prioritario con descarte.
- [ ] Medir CPU/GPU, batería y latencia con el teléfono de referencia en los seis escenarios.
  Parcial: CPU y latencia medidos en USB/720p30 debug (`docs/BENCHMARKS.md`);
  faltan batería, temperatura, GPU, WiFi y 1080p30 en release.
- [ ] Reducir copias del payload y conectar la cámara virtual para producir salida YUV.

## Hito 7 (propuesto): desconexión coordinada, icono por tema y ajustes remotos
Diseño detallado en `docs/PLAN-CONTROL-REMOTO.md`. Hacer una parte a la vez, en este orden:
- [x] A. Desconexión coordinada: `Bye` desde el móvil, `Bye` al cerrar la ventana del PC y
      distinción entre cierre terminal (sin reconexión, QR nuevo) y corte temporal (con `resume`).
      Verificado en el teléfono en ambos sentidos (Bye del móvil y WM_CLOSE del PC, con
      banner «El PC se ha desconectado» en la app). 4 tests e2e.
- [x] B. Icono de launcher de Android por tema (Teal/Cherry/Lemon) con `activity-alias`.
      Verificado en el teléfono: al tocar Teal, `enabledComponents` pasa a `MainTeal` (antes
      Lemon) sin matar el proceso. Falta ver el icono en el launcher y cambiar el tema transmitiendo.
- [x] C. Cambios de resolución/fps/cámara/bitrate desde Ajustes: mostrar lo aplicado en
      Transmisión y enviarlo al móvil vía `Control` (`SetVideoConfig`, `SetLens`).
      Compila y pasan los tests e2e del flujo completo; falta la prueba manual con el teléfono.

## Criterios de "hecho" para cualquier tarea
- Compila y los tests pasan (`cargo fmt`, `cargo clippy`, `cargo test`).
- Probado manualmente con el flujo real cuando aplica.
- Documentación actualizada si cambió algo visible.
