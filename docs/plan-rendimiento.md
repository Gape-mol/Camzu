# Plan de rendimiento

Documento de trabajo para bajar el consumo del PC y la batería del teléfono sin
sacrificar la latencia (< 150 ms por WiFi). No cambia el alcance de
`docs/PLAN.md`; propone el orden, el diseño y los criterios de aceptación. Al
cerrar cada fase, registrar el resultado en `docs/PLAN.md` o en
`docs/BENCHMARKS.md` y actualizar la casilla del hito al que pertenezca.

## Resumen

1. **La mayor ganancia es no transmitir cuando nadie mira.** Hoy el teléfono
   graba y codifica aunque ninguna app del PC use la cámara virtual. Un
   `Pause`/`Resume` en el protocolo apaga cámara y encoder y evita decodificar.
2. **En Android, la pantalla encendida pesa más que el pipeline.** El ajuste
   «Pantalla apagada» ya existe en el Figma pero no está conectado. Con
   `PARTIAL_WAKE_LOCK` + `WifiLock` la transmisión sobrevive a la pantalla
   apagada.
3. **En el desktop, el timer de 16 ms mantiene despiertos CPU y GPU.** La UI
   debe actualizarse solo cuando llega un frame o un evento, y las estrellas
   deben ser una animación que se detiene cuando la vista no se ve.
4. **El frame nunca debería pasar por RGBA a resolución completa.** La cámara
   virtual consume YUV; la vista previa puede ser una copia de 480×270 y solo
   mientras está visible.
5. **Decodificar fuera del reactor de tokio.** Así los `Ping`/`Pong` no se
   atrasan y la medición de latencia deja de estar contaminada.

## Estado actual: qué está bien y no hay que romper

| Área | Lo que ya está bien | Archivo |
|---|---|---|
| Android | Cámara → `Surface` → `MediaCodec` por hardware, sin copiar YUV a mano; es la vía más barata | `StreamService.kt` (`startCameraAndEncoder`) |
| Android | Cámara y encoder se liberan al desconectar; la vista previa local es opcional; backoff de reconexión con jitter | `StreamService.kt` (`releaseCameraAndEncoder`, `runStream`) |
| Core | Canal de frames de capacidad 1 con `try_send`: descarta en vez de acumular | `server.rs` |
| Core | Handshake, token de un solo uso, reanudación y tests de protocolo | `protocol.rs`, `server.rs` |
| Core | Latencia medida con `Ping`/`Pong` + PTS del frame | `server.rs` |

Regla: cualquier cambio de este plan debe conservar estas propiedades. En
particular, no volver a convertir YUV a mano en Android ni a usar una cola FIFO
de frames.

## Mapa de costes y prioridades

| ID | Acción | Impacto | Esfuerzo | Depende de |
|---|---|---|---|---|
| P0 | Medir una línea base (CPU, GPU, RAM, batería, latencia) | — | Bajo | — |
| P0 | `Pause`/`Resume` manual en protocolo, desktop y Android | **Muy alto** (batería) | Medio | — |
| P0 | UI del desktop bajo demanda; estrellas sin timer de 16 ms | **Alto** (CPU/GPU en reposo) | Bajo | — |
| P0 | «Pantalla apagada» real + wake/wifi locks | **Muy alto** (batería) | Bajo-Medio | — |
| P1 | Hilo de decodificación, runtime `current_thread`, quitar hilos puente | **Alto** (latencia y CPU) | Medio | — |
| P1 | Decodificación por hardware (D3D11VA / MFT) si la CPU no cabe en el presupuesto | **Alto** (CPU del PC a 1080p) | Alto | Spike del Hito 4 |
| P1 | Encoder: CBR, prioridad tiempo real, perfil, FPS de cámara, sin `sleep(50)` | Medio (batería/calidad) | Bajo | — |
| P1 | Escritor Android con descarte + petición de keyframe (§14 del protocolo) | Medio (latencia estable) | Medio | — |
| P2 | YUV directo a la cámara virtual + vista previa 480×270 | **Alto** (CPU/RAM del PC) | Alto | Hitos 2 y 4 (`vcam-*`) |
| P2 | Reutilizar buffers (access unit, planos YUV, payload) | Medio (GC/CPU) | Medio | P2 anterior |
| P2 | `Starfield` de Android pausado durante la transmisión | Bajo-Medio | Bajo | — |
| P3 | Detección automática de «alguien mira» (v4l2loopback / Media Foundation) | **Alto** (batería) | Alto | Cámara virtual implementada |
| P3 | Bandeja: destruir la ventana y liberar el renderer | Medio (RAM) | Medio | Hito 6 |
| P3 | USB como modo recomendado (el teléfono se carga) | **Alto** (batería) | Bajo | — |

## 0. Medir antes de tocar

Toda fase empieza y termina con números. Sin línea base no se puede saber si una
optimización sirvió.

### Escenarios mínimos

1. Desktop abierto, sin teléfono conectado (reposo real).
2. Desktop minimizado o en bandeja, con teléfono conectado.
3. Desktop en la página Transmisión, 720p30 y 1080p30.
4. Teléfono transmitiendo con pantalla encendida.
5. Teléfono transmitiendo con pantalla apagada / overlay negro.
6. Teléfono en pausa (nadie mirando).

### Qué medir

| Métrica | Windows | Android |
|---|---|---|
| CPU | `Get-Counter '\Process(Camzu)\% Processor Time'`, Process Explorer | `dumpsys cpuinfo`, `top` |
| GPU | Administrador de tareas (GPU Engine) o PresentMon | — |
| RAM | Working Set privado de `Camzu.exe` | `dumpsys meminfo com.camzu.app` |
| Batería | — | `dumpsys batterystats`, Battery Historian, `%`/hora |
| Latencia | panel de métricas (p50/p95) | — |
| Frames descartados | logs/telemetría | contador del escritor |
| Temperatura | — | `dumpsys thermalservice` |

Android:

```bash
adb shell dumpsys batterystats --reset
# 1 hora de transmisión por escenario
adb shell dumpsys batterystats --charged com.camzu.app > battery.txt
adb shell dumpsys media.camera | grep -i "device.*open"
adb shell dumpsys media.codec | grep -i codec
adb shell dumpsys thermalservice
```

Criterio de la fase: guardar una tabla antes/después en este mismo documento o
en `docs/BENCHMARKS.md`, con fecha, teléfono, PC, resolución, fps y build
(`--release` siempre).

## 1. Protocolo: `Pause` / `Resume` (la mayor ganancia)

### Problema

El teléfono no sabe si el PC está usando la cámara virtual. Aunque el desktop
esté minimizado o ninguna app haya abierto «Camzu Camera», el teléfono sigue
capturando, codificando y transmitiendo; el PC sigue leyendo y decodificando.
Eso consume batería, CPU y radio sin beneficio.

### Diseño propuesto

Añadir una capacidad y dos operaciones de `Control`, sin romper v0:

| Elemento | Valor | Dirección | Datos |
|---|---|---|---|
| `CAP_PAUSE` | `0x0008` | ambos (Hello/HelloAck) | — |
| `Pause` | `op = 0x02` | desktop → teléfono | ninguno |
| `Resume` | `op = 0x03` | desktop → teléfono | ninguno |

Reglas:

- Solo se envían si ambos lados anuncian `CAP_PAUSE`. Si el teléfono no la
  soporta, responde `status = 1` (§10.3) y el desktop mantiene el comportamiento
  actual (siempre transmitiendo).
- `Pause` es idempotente: si ya está en pausa, responde `status = 0`.
- `Resume` es idempotente: si ya está transmitiendo, responde `status = 0`.
- En pausa **no se envían `VideoFrame`**, pero la sesión sigue viva: `Ping`/
  `Pong`, `Bye` y el timeout de inactividad de 10 s siguen funcionando.
- `Pause` libera cámara y encoder; el LED de la cámara se apaga. Es también una
  mejora de privacidad.
- `Resume` vuelve a arrancar cámara/encoder y envía un `VideoConfig` nuevo
  (SPS/PPS pueden cambiar) seguido de un IDR. El desktop reinicia el decoder.
- Estado inicial: tras el `HelloAck`, el desktop envía `Resume` o `Pause` una
  vez. El teléfono espera hasta 500 ms esa indicación; si no llega, arranca
  igual que hoy (compatibilidad). Así no se enciende la cámara para nada al
  conectar.
- Límite de frecuencia: máximo un cambio de estado por segundo; el desktop
  aplica debounce (ver abajo).
- Timeout: respuesta de `Pause` en 2 s; `Resume` responde «aceptado» en cuanto
  arranca la cámara y el `VideoConfig` confirma. Si no llega vídeo en 5 s, el
  desktop reenvía `Resume` con backoff.

### Quién decide que «alguien mira»

En el desktop, una única señal agregada:

```text
should_stream = !manual_pause && (preview_visible || vcam_viewers > 0)

preview_visible = página == Transmisión && ventana visible && no minimizada
vcam_viewers    = consumidores abiertos sobre la cámara virtual
manual_pause    = botón «Pausar» del Figma
```

- **Vista previa del desktop**: cuenta como interés. Si el usuario está en la
  página Transmisión viendo la preview, no se pausa aunque no haya Zoom/OBS.
- **Cámara virtual**: en Linux, detectar aperturas del nodo de v4l2loopback; en
  Windows, contar streams activos en el source filter de Media Foundation.
  Ambas dependen de que la cámara virtual esté implementada (hitos 2 y 4). Hasta
  entonces, `Pause`/`Resume` funciona de forma manual.
- **Debounce**: 400 ms para reanudar y 2 s para pausar. Muchas apps abren la
  cámara solo para enumerar formatos; un debounce corto provoca arranques y
  paradas constantes.
- **Pausa manual**: gana sobre la detección automática. Si aparece un consumidor
  mientras está pausado manualmente, la UI lo muestra pero no reanuda sola.

Detección en Linux: hacer un spike con `inotify` sobre `/dev/videoN`
(`IN_OPEN`/`IN_CLOSE`), con `fuser`/`/proc/*/fd` como alternativa. Si no es
fiable, el fallback es pausar solo cuando la ventana está minimizada o en la
bandeja, que ya elimina la mayor parte del consumo. No inventar un ioctl que
v4l2loopback no expone.

Detección en Windows: el filtro virtual debe exponer un contador de streams
activos (`ActivateObject`/`SetStreamingState`) y el desktop lo consulta. Si el
conteo no es posible, mismo fallback.

### Cambios por componente

- `crates/core/src/protocol.rs`: `CAP_PAUSE`, ops `0x02`/`0x03`, tests de
  codificación/decodificación y de compatibilidad.
- `crates/core/src/server.rs`: `ServerHandle` gana una forma de publicar el
  interés (`watch` o `mpsc` de comandos); la sesión activa envía `Pause`/
  `Resume` y expone `ServerEvent::StreamState`.
- `crates/app/src/ui.rs`: botón «Pausar»/«Reanudar» conectado; estado visible en
  la UI; la página Transmisión alimenta `preview_visible`.
- `android/.../StreamService.kt`: manejar `TYPE_CONTROL` op `0x02`/`0x03` sin
  bloquear el hilo lector; `pauseStream()` libera cámara/encoder pero no cierra
  el socket; `resumeStream()` los vuelve a arrancar.
- `docs/PROTOCOL.md`: §10.2 (operaciones) y changelog; si se prefiere agruparlas
  como control de stream, §16.3. Es un cambio de protocolo, así que se documenta
  en el mismo commit.

### Aceptación

- Sin consumidores y con la ventana en la bandeja, el teléfono deja de enviar
  `VideoFrame` en ≤ 2 s y libera cámara/encoder (LED apagado).
- `Resume` produce el primer frame visible en < 1 s.
- Al desconectar/reconectar, el desktop reenvía el estado inicial y no se
  enciende la cámara si no hace falta.
- Los tests de protocolo cubren idempotencia, compatibilidad sin `CAP_PAUSE` y
  timeout de respuesta.

## 2. Desktop (Rust + Slint)

### 2.1 Timer de 16 ms, estrellas y redibujado continuo

**Estado actual:** `crates/app/src/ui.rs` arranca un `slint::Timer` repetido cada
16 ms. En cada tick comprueba el estilo de la ventana, actualiza
`star_progress`, drena eventos y frames y, por cada frame, vuelve a fijar
`resolution` y `has_frame`. Eso ocurre 60 veces por segundo aunque no haya
conexión, aunque la ventana esté minimizada y aunque no haya frame nuevo.

**Cambio:**

- Eliminar el timer repetido. La UI se despierta solo cuando llega un frame o un
  evento.
- Un único puente con «latest-wins»: el servidor/hilo de decode guarda el último
  frame en un slot y, si no hay una actualización programada, llama a
  `slint::invoke_from_event_loop`. Si ya hay una programada, solo reemplaza el
  frame; no se encola nada.
- Los eventos (`Listening`, `ClientConnected`, `Bitrate`, `LatencyMs`, …) se
  agrupan y se aplican en la misma actualización.
- No volver a fijar `resolution`/`has_frame` en cada frame: solo cuando cambien.
- Estrellas: mover la animación a Slint (`animation-tick()` o una animación
  declarativa) y activarla solo en la página Transmisión, cuando no hay frame y
  la ventana es visible. Si la versión de Slint no permite pausarla, usar un
  `Timer` de un solo disparo rearmado únicamente en ese estado. El objetivo es
  que en reposo no haya ningún repintado periódico.
- La comprobación del estilo de la barra de título (Windows) se mueve a
  `WM_ACTIVATE`/`WM_WINDOWPOSCHANGED` en el subclass, o como mucho a un timer de
  1 s solo mientras la ventana está visible. No necesita 60 Hz.
- Al minimizar o estar en la bandeja, dejar de convertir frames para la preview
  (ver 2.3). El servidor puede seguir enviando a la cámara virtual.

**Aceptación:** con la ventana abierta y sin conexión, el proceso no despierta a
60 Hz y el CPU medio es < 1 % de un núcleo. Minimizado, el consumo de CPU/GPU de
la UI es prácticamente cero.

### 2.2 Hilos: decodificación fuera del reactor

**Estado actual:** `handle_connection` decodifica dentro de la tarea async
(`decoder.decode(...)`), y el runtime es `new_multi_thread()` con un worker por
núcleo. Mientras FFmpeg decodifica, el reactor no atiende `Ping`/`Pong`; la
latencia medida sube y el `Pong` puede llegar tarde. Además hay dos hilos
`std` que solo reenvían canales (`main.rs`).

**Cambio:**

- Runtime `tokio::runtime::Builder::new_current_thread().enable_all()`: una sola
  conexión no justifica un worker por núcleo.
- Hilo dedicado `camzu-decode` que posee `H264Decoder`. El reactor solo lee,
  parsea y reenvía access units; nunca llama a FFmpeg.
- Entrada del hilo de decode: canal acotado (1–2) con política de descarte
  según §14.3/§14.4 del protocolo. Si se descarta un frame no-IDR, se marca
  `awaiting_idr` y se pide keyframe al teléfono.
- Salida: el frame decodificado va al puente de la UI y/o a la cámara virtual;
  si el consumidor va lento, se descarta el frame nuevo, no se acumula.
- Peticiones de keyframe desde el hilo de decode al escritor mediante un canal
  pequeño; el reactor no se bloquea.
- Eliminar los dos hilos puente: un solo `UiBridge` (o un `ServerSink`) recibe
  frames y eventos. El core no debe depender de Slint.

**Aceptación:** con el decoder saturado, el RTT de `Ping`/`Pong` no se desvía
más de ~5 ms respecto al reposo; la latencia p95 no supera 150 ms por WiFi; el
número de hilos del proceso baja y el uso de RAM también.

### 2.3 YUV directo y vista previa reducida

**Estado actual:** `H264Decoder::decode` hace `swscale` a RGBA a resolución
completa, copia fila a fila a un `Vec` y la UI hace
`SharedPixelBuffer::clone_from_slice`. A 1080p son ~8 MB por frame y se mueven
cientos de MB por segundo, aunque la cámara virtual necesite YUV y la preview
solo se vea en una caja de 436×242.

**Cambio:**

- El decoder entrega YUV (NV12/I420/YUYV según el backend), no RGBA.
- `Frame` describe formato, planos y strides:

  ```rust
  pub struct Frame {
      pub width: u32,
      pub height: u32,
      pub format: PixelFormat,
      pub planes: [Vec<u8>; 3],
      pub strides: [usize; 3],
      pub timestamp_us: u64,
  }
  ```

- `VirtualCamera` declara su formato preferido (`preferred_format()`) y ofrece la
  ruta sin copia intermedia:

  ```rust
  fn begin_frame(&mut self, w: u32, h: u32, ts: u64) -> Option<FrameBuffer<'_>>;
  fn commit_frame(&mut self) -> anyhow::Result<()>;
  fn cancel_frame(&mut self);
  ```

  `FrameBuffer` presta los planos (`[&mut [u8]; 3]`) y los strides del destino,
  de modo que `swscale` escribe **directo en el buffer del backend**. Si el
  formato coincide no hay conversión; si no, una sola pasada de `swscale` al
  formato destino. `write_frame(&Frame)` queda como fallback para backends sin
  buffer prestado. Ya implementado en `crates/core`.
- La preview se genera aparte, solo cuando `preview_visible` es verdadero:
  `swscale` directo del frame decodificado a RGBA 480×270 (o el alto que
  corresponda al aspecto). Es la única copia que llega a Slint.
- Si no hay cámara virtual activa y solo se ve la preview, no se produce la
  salida YUV completa: se escala directo a la preview.
- Cachear los contextos de `swscale` por `(formato origen, w, h, formato destino,
  w, h)`. Hoy la clave solo mira el origen.
- Cuidar el rango de color (limited/full) y la matriz BT.601/709; probar con
  barras de color y comparar contra el frame decodificado.

**Aceptación:** a 1080p30 no se asigna ni se copia un buffer RGBA de resolución
completa; la preview no supera 480×270; el uso de CPU del desktop baja al menos
un 30 % respecto a la línea base (medir) y la imagen sigue siendo correcta en
OBS/Zoom/navegador.

### 2.4 Reutilizar buffers

**Estado actual:** por frame se reservan el `Vec` del access unit, el `Packet`,
el frame RGBA y el `Vec` de salida; además `vec![0u8; …]` se pone a cero antes de
sobrescribirse.

**Cambio:**

- `H264Decoder` conserva un `Vec<u8>` para ensamblar SPS/PPS + access unit y lo
  reutiliza (`clear` + `extend_from_slice`).
- Los planos del frame se reservan con capacidad y se llenan con
  `extend_from_slice`, sin el `vec![0; n]` inicial.
- Pool de frames/`ByteArray` si la medición muestra que el allocator pesa. Un
  `Frame` puede devolver su buffer a un pool al hacer `Drop`, o usar
  `Arc<FrameInner>` y reciclar cuando `strong_count == 1`.
- El `Packet` de FFmpeg es la asignación más pequeña; medir antes de añadir FFI
  para reutilizarlo. Si se hace, aislarlo en el módulo de decode con su
  `// SAFETY:`.

**Aceptación:** RSS estable durante 10 minutos de stream; sin picos de
asignación por frame en un perfil; mismo rendimiento o mejor.

### 2.5 Bandeja: destruir la ventana

**Estado actual:** no hay bandeja todavía (el `tray-icon` está comentado en
`crates/app/Cargo.toml`); cerrar la ventana termina el proceso. El timer y la
preview siguen vivos mientras la ventana existe.

**Cambio (cuando llegue el Hito 6):**

- El servidor y la bandeja viven independientemente de la ventana. `main` deja
  de depender de que `App` exista.
- «Minimizar a la bandeja»: poner `preview_wanted = false`, soltar el `App` y su
  renderer (no solo `hide()`), y conservar un `UiState` con conexión, QR,
  métricas y página.
- Al restaurar: recrear `App`, reaplicar `UiState` y reactivar la preview si la
  página es Transmisión.
- «Salir» desde la bandeja es lo único que cierra el servidor y termina el
  proceso.
- Medir el Working Set antes y después de destruir la ventana. Si el backend de
  Slint retiene recursos de GPU, documentarlo y evaluar recrear el renderer.

**Aceptación:** con la ventana en la bandeja, la RAM del renderer se libera (o
se reduce de forma medible) y no se convierte ningún frame para la UI; el stream
a la cámara virtual continúa si hay consumidores.

## 3. Android (batería y estabilidad)

### 3.1 «Pantalla apagada» de verdad

**Estado actual:** el toggle existe en `SettingsPage.kt` y guarda
`screen_off`, pero nadie lo lee. La pantalla encendida consume más que el
pipeline completo.

**Diseño:**

- Leer `SettingsStore.flag(context, "screen_off", false)` al iniciar/transmitir.
- Modo «pantalla apagada»: overlay negro a pantalla completa, brillo de ventana
  a `0f` (`window.attributes.screenBrightness = 0f`, restaurar a `-1f` al salir)
  y sin `FLAG_KEEP_SCREEN_ON`. El servicio mantiene la cámara; la Activity puede
  pausarse sin cortar el stream.
- Salida del modo: doble toque o botón de la notificación. La notificación
  también ofrece «Detener».
- Explicar una vez que el botón de encendido apaga la pantalla de verdad y que
  la app sigue transmitiendo; el overlay es para quien quiere hacerlo desde la
  app.
- No usar `DevicePolicyManager.lockNow()` por defecto: requiere administrador de
  dispositivo y añade fricción. Evaluarlo solo si el overlay no alcanza en
  pantallas LCD.
- En USB el teléfono se carga; mostrar el chip «USB · cargando» y no insistir
  con el ahorro.

**Aceptación:** con el modo activo, el teléfono sigue transmitiendo y el
consumo por hora baja de forma medible frente a pantalla encendida. En OLED la
ganancia debe ser clara; en LCD documentar que el backlight sigue encendido.

### 3.2 `Starfield` sin animación durante la transmisión

**Estado actual:** `Starfield.kt` usa `rememberInfiniteTransition`, así que
dibuja a 60 fps mientras la app está visible, incluso transmitiendo.

**Cambio:**

- Separar `Starfield` animado y `Starfield` estático. El animado solo se compone
  cuando no hay transmisión y la pantalla está encendida; durante el stream se
  usa una posición fija.
- No leer el valor animado si no se va a animar: una transición que sigue en
  composición consume frames aunque nadie lea el valor.
- El escáner de QR puede mantener la animación porque es de corta duración.

**Aceptación:** con la transmisión activa y sin preview local, la UI de Android
no redibuja a 60 fps.

### 3.3 `PARTIAL_WAKE_LOCK` + `WifiLock`

**Estado actual:** el manifiesto ya declara `WAKE_LOCK`, pero el servicio no
adquiere ningún lock; con la pantalla apagada Android puede dormir CPU o Wi-Fi.

**Cambio:**

- En `StreamService.startStreaming()`:

  ```kotlin
  wakeLock = (getSystemService(POWER_SERVICE) as PowerManager)
      .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "Camzu:stream")
      .apply { setReferenceCounted(false); acquire() }

  wifiLock = (applicationContext.getSystemService(WIFI_SERVICE) as WifiManager)
      .createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "Camzu:wifi")
      .apply { setReferenceCounted(false); acquire() }
  ```

- Liberarlos en `stopStreaming()` y `onDestroy()`; usar `try/finally` para que no
  queden adquiridos si falla el arranque.
- En pausa (`Pause`), liberar cámara/encoder; decidir si se mantiene el
  `PARTIAL_WAKE_LOCK` para conservar la sesión y los `Ping` (medir). Si se
  libera, aceptar que la conexión pueda caer y reconectar al reanudar.
- `WIFI_MODE_FULL_LOW_LATENCY` en API 29+ es una alternativa; comparar consumo y
  latencia.

**Aceptación:** una hora de stream con la pantalla apagada no pierde la
conexión ni muestra picos de cientos de ms; al detener no quedan locks
adquiridos (`dumpsys power`).

### 3.4 Configuración del encoder y FPS de la cámara

**Estado actual:** solo se fijan bitrate, frame rate e intervalo de keyframe
(1 s). No se fija `KEY_BITRATE_MODE`, ni prioridad, ni perfil, ni el rango de
FPS de la cámara.

**Cambio:**

```kotlin
format.setInteger(MediaFormat.KEY_BITRATE_MODE,
    MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR)
format.setInteger(MediaFormat.KEY_PRIORITY, 0)          // tiempo real
format.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2)  // 2 s; keyframe a demanda
format.setInteger(MediaFormat.KEY_PROFILE,
    MediaCodecInfo.CodecProfileLevel.AVCProfileBaseline)
format.setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)      // API 29+
format.setInteger(MediaFormat.KEY_LATENCY, 1)           // API 30+
format.setInteger(MediaFormat.KEY_PREPEND_HEADER_TO_SYNC_FRAMES, 1) // API 29+
```

- Consultar `codec.codecInfo.getCapabilitiesForType(...).encoderCapabilities`
  antes de forzar CBR; si no lo soporta, dejar el modo por defecto. Lo mismo con
  el perfil.
- Fijar el rango de FPS de la cámara para que el sensor no siga a 30 cuando se
  piden 24:

  ```kotlin
  Preview.Builder()
      .setTargetFrameRate(Range(streamFps, streamFps))
      .build()
  ```

  Si el dispositivo no soporta ese rango a la resolución elegida, capturar la
  excepción y volver al comportamiento actual.
- Keyframe cada 2 s: el protocolo ya pide keyframe bajo demanda cuando hay
  pérdida (§9.4/§14.4), así que no hace falta gastar bits cada segundo.
- Derivar el bitrate de resolución/fps (por ejemplo 720p ≈ 2 Mbps, 1080p ≈ 4
  Mbps) o exponerlo en Ajustes; hoy 2 Mbps se usa para todo.

**Aceptación:** `dumpsys media.codec` muestra CBR/prioridad aplicados (o el
fallback documentado); el sensor entrega los fps pedidos; la calidad subjetiva
no empeora y el consumo baja.

### 3.5 Quitar el `Thread.sleep(50)`

**Estado actual:** `runStream` espera la desconexión con
`while (running.get() && connected) Thread.sleep(50)`: 20 despertares por
segundo mientras está conectado.

**Cambio:** un `CountDownLatch` por conexión, contado desde `readLoop` al salir,
desde un error de escritura y desde `stopStreaming()`. `runStream` hace
`latch.await()` y se despierta solo cuando la conexión termina. El backoff por
`Thread.sleep` se queda, porque ahí sí está desconectado.

**Aceptación:** mientras transmite, el hilo principal del servicio no despierta
por polling; el cierre de socket desbloquea la espera.

### 3.6 Escritor dedicado y política de descarte

**Estado actual:** `encodeLoop` escribe el frame directamente en el socket y
hace `flush`. Si la red se atasca, el encoder se bloquea, los buffers de
`MediaCodec` se llenan y la latencia crece en vez de saltarse frames. No hay
cola ni descarte, aunque el protocolo lo exige en §14.2/§14.4.

**Cambio:**

- Hilo escritor dedicado con cola acotada de capacidad 1 para vídeo. El encoder
  solo encola con `trySend`; nunca escribe en el socket.
- Si la cola está llena: se descarta el frame nuevo, se marca `awaitingIdr` y se
  pide keyframe (con límite de frecuencia). Mientras `awaitingIdr`, se descartan
  los no-IDR.
- Reducir el bitrate objetivo un 25 % (mínimo 500 kbps) al descartar y
  recuperarlo un 10 % por segundo con `setParameters(KEY_VIDEO_BITRATE)`.
- `TCP_NODELAY` ya está; fijar `SO_SNDBUF` moderado (256–512 KiB). Para el
  timeout de escritura de 500 ms, usar un watchdog que cierre el socket si un
  `write` se queda bloqueado; el cierre desde otro hilo lo desbloquea.
- Las respuestas de control (`Pong`, `Control RESPONSE`) deben tener prioridad
  sobre el vídeo. Un solo escritor que drene primero la cola de control evita
  que un `write` de vídeo retrase un `Pong`.

**Aceptación:** con la red estrangulada, la latencia no crece sin límite; se
observan descartes y keyframes en los logs; al recuperar, el vídeo se restablece
en ≤ 2 s. El hilo del encoder no se bloquea.

### 3.7 Copias de frame

**Estado actual:** por frame se copia `MediaCodec → ByteArray`, luego
`ensureAnnexB` (normalmente sin copia) y luego `ProtocolCodec.frame` copia el
payload a otro `ByteArray`. Es poco ancho de banda, pero genera basura para el
GC.

**Cambio:**

- Un `ByteArray` reutilizable por el hilo del encoder para `buffer.get(...)`.
- Escribir la cabecera de 24 bytes reutilizada y el payload directamente
  (dos `write`, o un `BufferedOutputStream` que los una). Evitar
  `ProtocolCodec.frame` para vídeo.
- Para un keyframe, escribir start code + SPS + start code + PPS + payload en
  secuencia, sin concatenar en un array nuevo.
- Si el escritor dedicado necesita el buffer después de encolarlo, usar un pool
  pequeño (2–3 buffers) con devolución; no compartir el mismo array entre hilos.
- Mantener `ensureAnnexB`/`hasParameterSets` tal cual; solo se ejecutan de forma
  relevante en keyframes.

**Aceptación:** en un perfil de 10 minutos, las asignaciones por frame bajan de
forma clara y el GC no aparece en los logs; el contenido enviado es idéntico
(comparar bytes de un keyframe).

## 4. USB y batería

- Por USB el teléfono se carga mientras transmite: es la solución más simple al
  problema de batería. El modo USB ya existe (`--usb` + `adb reverse`); debe
  quedar como opción recomendada en la UI y el README.
- Mostrar en Android un chip «USB · cargando» cuando el modo es USB y evitar
  recomendaciones de ahorro agresivas.
- Documentar que `adb reverse` requiere depuración USB y que algunos fabricantes
  matan `adb` al bloquear la pantalla; probarlo en el teléfono de referencia.

## 5. Plan por fases

Cada fase termina con `cargo fmt`, `cargo clippy --workspace --all-targets -- -D
warnings`, `cargo test --workspace` y una medición antes/después.

### Fase 0 — Línea base
- [ ] Medir los seis escenarios de §0 en release y guardar la tabla (`@rust-core`, `@ui`, `@android`, `@docs`).
- [ ] Confirmar el teléfono/PC de referencia y las versiones de build.

### Fase 1 — Ganancia barata en el desktop
- [x] Quitar el timer de 16 ms; puente de UI bajo demanda con latest-wins (`@ui`).
- [x] Estrellas como animación de Slint o timer condicionado a visibilidad (`@ui`).
- [x] Comprobación de la barra de título por eventos, no por tick (`@ui`).
  Se marca `WM_NCCALCSIZE`/`WM_NCACTIVATE`/`WM_SIZE`/`WM_WINDOWPOSCHANGED`/
  `WM_SHOWWINDOW` en el subclass y un único timer de 1 s hace el trabajo.
- [x] Medir CPU/GPU en reposo, minimizado y con stream.
  Medido en debug con USB y 720p30: 0,00 s/6 s sin conexión, 0,078 s/8 s pausado
  y 1,484 s/5 s transmitiendo. Ver `docs/BENCHMARKS.md`; falta `--release` y GPU.

### Fase 2 — `Pause`/`Resume` manual
- [x] Especificar `CAP_PAUSE`, `Pause`, `Resume` y el estado inicial en `docs/PROTOCOL.md` (`@protocol`).
- [x] Implementar y testear en `core` (`@rust-core`).
- [x] Botón Pausar/Reanudar y estado en la UI del desktop (`@ui`).
- [x] Manejo en `StreamService` sin bloquear el lector (`@android`).
  `applyStreamControl()` delega en `lifecycleExecutor`; el lector solo responde.
- [ ] Medir batería pausado vs transmitiendo; verificar LED y CPU del PC.
  LED verificado: `dumpsys media.camera` registra `DISCONNECT device 0` al
  recibir `Pause`. Falta medir %/hora.

### Fase 3 — Hilos y decodificación del desktop
- [x] Hilo `camzu-decode` y canal con descarte (`@rust-core`).
- [x] Runtime `current_thread`; eliminar hilos puente (`@rust-core`).
  Queda un solo `UiBridge` con latest-wins alimentado desde la tarea del reactor.
- [x] Medir RTT de `Ping`/`Pong` y latencia p95 con el decoder saturado.
  RTT 1,6–3,4 ms y latencia 4–15 ms en USB/720p30. Falta p95 en WiFi/release.
  Se corrigió el cálculo: el `Pong` se regenera al escribirlo y el servidor
  ignora muestras sin vídeo reciente o tras un cambio de `VideoConfig`.

### Fase 4 — YUV, preview y buffers
- [x] `Frame` YUV + `preferred_format()` en `VirtualCamera` (`@rust-core`, `@vcam`).
- [x] `swscale` directo a YUV para vcam y a 480×270 RGBA para preview (`@rust-core`).
  El decoder produce YUV bajo demanda y la preview se escala directamente a
  480×270; sin backend de cámara virtual no se solicita la salida YUV completa.
- [x] API sin copia `begin_frame`/`commit_frame` y `swscale` directo al buffer del
  backend (`@rust-core`); `write_frame(&Frame)` queda como fallback.
- [x] Contador `vcam_viewers` en `StreamRequest` y `should_stream` en la UI
  (`@rust-core`, `@ui`).
- [x] Media Foundation: `camzu-vcam-ipc` entrega NV12 al anillo y el media source
      copia directo al `IMFSample` (una pasada) sin RGBA (`@vcam`). Falta Hito 2
      (v4l2loopback) y validar el resultado en OBS/Zoom.
- [x] Reutilizar buffers: el access unit y la cola de trabajos se reutilizan y los
  planos se reservan sin inicializar a cero. Falta medir RSS/asignaciones.
- [ ] Probar color y compatibilidad en OBS/Zoom/navegador.
- [ ] **Decode por hardware** (D3D11VA/MFT) si la medición en release muestra que
  la CPU no cabe en el presupuesto de §6; spike en la fase 0 del Hito 4.

### Fase 5 — Batería y red en Android
- [x] Modo «pantalla apagada» conectado al ajuste (`@android`).
  `ScreenOffActivity` con brillo 0, doble toque para salir y broadcast de salida
  al detener. El servicio adquiere locks para que la sesión sobreviva.
- [x] `Starfield` estático durante el stream (`@android`).
- [x] `PARTIAL_WAKE_LOCK` + `WifiLock` (`@android`).
  Se mantienen también en pausa para conservar `Ping`/`Pong` y la sesión.
- [x] Encoder CBR/prioridad/perfil + FPS de cámara (`@android`).
  CBR solo si el codec lo anuncia; perfil no forzado; keyframe cada 2 s; bitrate
  2 Mbps para 720p y 4 Mbps para 1080p; rango de FPS fijo con fallback.
- [x] `CountDownLatch` en vez de `sleep(50)` (`@android`).
- [x] Escritor dedicado, descarte, keyframe y control de bitrate (`@android`).
  Escritor prioritario con cola de vídeo de 1, petición de IDR con límite de
  frecuencia y bitrate que baja 25 % al descartar y se recupera 10 %/s.
- [ ] Reducir copias del payload (`@android`).
- [ ] Medir %/hora, temperatura y estabilidad en los seis escenarios.

### Fase 6 — Detección automática y bandeja
- [ ] Spike de detección de consumidores en v4l2loopback (`@vcam`).
- [x] Contador de streams en el media source de Windows (`@vcam`): escribe un
      `AtomicU32` en la cabecera del anillo al entrar/salir; la UI lo sondea
      cada segundo. Falta el debounce 400 ms / 2 s.
- [x] Agregador `should_stream` en el desktop (`@rust-core`, `@ui`).
  `should_stream = !manual_pause && (preview || vcam_viewers > 0)`, con el
  contador publicado por `ServerHandle::set_vcam_viewers`. Falta el debounce
  400 ms / 2 s.
- [ ] Bandeja: destruir la ventana y liberar el renderer (`@ui`, `@rust-core`).
- [ ] Medir batería con detección automática y RAM en bandeja.
- [ ] Revisión final (`@reviewer`).

## 6. Criterios de aceptación globales

| Métrica | Objetivo |
|---|---|
| CPU del desktop en reposo (ventana abierta, sin conexión) | < 1 % de un núcleo, sin despertares a 60 Hz |
| CPU/GPU del desktop minimizado o en bandeja | Prácticamente cero; sin conversión de preview |
| Memoria del desktop | Sin crecimiento en 10 min; RSS estable |
| Latencia WiFi p95 | ≤ 150 ms y sin empeorar > 10 ms respecto a la línea base |
| RTT de `Ping`/`Pong` con decoder saturado | Desviación ≤ 5 ms respecto al reposo |
| Frame 1080p | Sin RGBA a resolución completa; preview ≤ 480×270 |
| Red saturada | Descartes visibles, keyframe solicitado, latencia acotada |
| Android pausado | Cámara y encoder liberados; CPU < 2 %; LED apagado |
| Reanudación | Primer frame en < 1 s |
| Batería | Mejora medible en pantalla apagada y pausa; comparar WiFi vs USB |
| Estabilidad | Sin fugas de locks, sin warnings de clippy, tests verdes |

Los porcentajes concretos de mejora se fijan después de la Fase 0; no se deben
inventar antes de medir.

## 7. Riesgos y decisiones abiertas

| Tema | Riesgo | Decisión propuesta |
|---|---|---|
| Pantalla apagada | En LCD el backlight sigue encendido; el overlay no ahorra todo | Overlay + brillo 0 + botón de encendido documentado; medir OLED y LCD |
| Detección en v4l2loopback | `inotify`/`fuser` pueden dar falsos negativos o requerir privilegios | Spike de 1 día; fallback a pausar solo con ventana minimizada |
| Detección en Windows | El filtro MF puede no exponer un contador fiable | Contador propio en el source filter; si no, fallback |
| Formato YUV | NV12 vs I420 vs YUYV y rango limited/full pueden dar color incorrecto | `preferred_format()` por backend + prueba de barras de color |
| Zero-copy con FFmpeg | La vida útil del `AVFrame` y los refcounts son delicados | `swscale` escribe directo al `FrameBuffer` prestado (ya hecho); el `AVFrame` solo se lee dentro de `decode`. No retener punteros al `AVFrame` fuera de la llamada |
| Copias en Windows | FrameServer es otro proceso: el `IMFSample` necesita memoria propia | Dos pasadas inevitables (`swscale`→anillo, anillo→`IMFSample`); medir antes de intentar compartir buffers entre procesos |
| `Resume` lento | Arrancar cámara puede tardar > 2 s | Responder «aceptado» y confirmar con `VideoConfig`; timeout de 5 s |
| Pausa y reconexión | El teléfono podría arrancar la cámara antes de saber si hace falta | Estado inicial tras `HelloAck` + espera de 500 ms con fallback |
| Bandeja | Slint puede retener recursos del renderer | Medir RAM al destruir; si no se libera, documentarlo |
| `current_thread` | Cualquier llamada bloqueante accidental congela todo | Prohibir FFmpeg y `sleep` en el reactor; revisión de `@reviewer` |
| OEM Android | Algunos fabricantes limitan servicios en segundo plano | Probar en el Motorola de referencia y en un Samsung/Xiaomi |

## 8. Lo que no hay que hacer

- No migrar a WebRTC ni a UDP por este plan: el protocolo actual no es el
  cuello de botella y añade complejidad.
- No bajar la resolución a ciegas: 720p ya es barato; el problema es el trabajo
  que se hace cuando nadie mira.
- No micro-optimizar las copias del `ProtocolCodec` antes de arreglar el
  escritor bloqueante y el descarte.
- No usar `spawn_blocking` por frame sin límite: un hilo dedicado con canal
  acotado es más predecible.
- No animar las estrellas desde Rust a 60 Hz.
- No destruir el decoder en cada `VideoConfig` si la firma no cambió.
- No volver a introducir conversión YUV manual en Android.

## 9. Referencias

- `docs/PLAN.md` — hitos y estado.
- `docs/PROTOCOL.md` — §9.4 (keyframes), §10 (Control), §14 (rendimiento y
  descarte), §16.3 (control de stream).
- `crates/app/src/ui.rs` — timer, eventos y preview.
- `crates/app/ui/main.slint` — `star-progress`, vista previa y botón Pausar.
- `crates/core/src/decode.rs` — `H264Decoder` y `swscale`.
- `crates/core/src/server.rs` — handshake, decodificación y canal de frames.
- `crates/app/src/main.rs` — runtime, canales e hilos puente.
- `android/.../StreamService.kt` — cámara, encoder, socket y reconexión.
- `android/.../ui/Starfield.kt` — animación infinita.
- `android/.../ui/SettingsPage.kt` — ajuste «Pantalla apagada».
- `android/.../net/ProtocolCodec.kt` — framing y copias.
