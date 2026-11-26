# Plan — desconexión coordinada, icono por tema y ajustes remotos

Estado: **propuesto**, pendiente de ejecutar. Documento de diseño; la fuente de verdad del
protocolo sigue siendo `docs/PROTOCOL.md`. Las decisiones de protocolo de aquí se trasladan a
ese documento **en el mismo commit** en que se implementen (changelog `v0.2`).

Alcance (tres features pedidas):

1. Si Android o el desktop piden desconectarse, avisar a la otra app para que se desconecte
   también, sin reconexión automática del teléfono.
2. El icono de launcher de Android cambia con el tema elegido (Teal / Cherry / Lemon).
3. Los cambios de resolución / fps / cámara / bitrate del desktop se muestran en **Transmisión**
   y se envían al teléfono para que los aplique de verdad.

---

## Decisiones generales

- **No se crea un mensaje nuevo para desconectar.** `Bye` ya existe en los dos sentidos
  (`PROTOCOL.md §12`); el problema no es el mensaje sino que Android no lo envía y trata
  *todos* los `Bye` como si fueran un corte temporal.
- Se distingue **desconexión ordenada (terminal)** de **corte temporal**. Terminal =
  `Bye(NORMAL|APP_QUIT|SHUTDOWN)`: se limpia el `resume_token`, se rota el QR y **no hay
  backoff**. Temporal = EOF/RST/`TIMEOUT`/errores de protocolo: se mantiene la sesión 60 s y
  el teléfono reintenta con `resume`.
- El emisor de un `Bye` **no espera respuesta** y el receptor **no responde otro `Bye`**
  (`§12.1`). Para el cierre de ventana del desktop se necesita un ack *interno* (no de red)
  para no matar el proceso antes de que el hilo del servidor escriba el `Bye`.
- Los ajustes remotos usan las operaciones ya reservadas `Control 0x20 SetVideoConfig` y
  `0x12 SetLens`, detrás de una capacidad nueva `REMOTE_CONFIG` (bit 4, `0x0010`). Si el
  otro extremo no la anuncia, los selectores se deshabilitan; nunca se envía una op que el
  par no entiende.
- `VideoConfig` sigue siendo la **fuente de verdad de lo aplicado**. La UI del desktop
  muestra lo que anuncia el teléfono, no lo que el usuario acaba de pulsar; mientras tanto
  muestra un estado «ACTUALIZANDO…».

---

## Parte A — Desconexión coordinada

### A.1 Protocolo (`docs/PROTOCOL.md`, `crates/core/src/protocol.rs`)

- `§12.2`: marcar `NORMAL (0)`, `APP_QUIT (1)` y `SHUTDOWN (8)` como **terminales**:
  - quien la recibe cierra la sesión, invalida el `resume_token` y no reanuda;
  - el teléfono **no aplica backoff**;
  - el desktop rota el token de emparejamiento igual que en su propio «Desconectar».
- `§13`: añadir una línea explícita: «un `Bye` terminal es una notificación de desconexión
  deliberada; no se responde y no se programa reconexión».
- `Checklist de conformidad`: tachar «emisor: `Bye` en todos los cierres ordenados» también
  para el móvil (hoy solo lo hace el desktop).
- Constantes: sin cambios de `type`, `flags`, tamaños ni timeouts.

### A.2 Android (`StreamService.kt`, `net/ProtocolCodec.kt`, `net/Protocol.kt`)

- Añadir `ProtocolCodec.byeFields(payload): Pair<Byte, String>?` para leer `reason` + mensaje.
- **Enviar `Bye` al desconectar desde el móvil** (`stopStreaming`, `StreamService.kt:303`):
  - `ProtocolCodec.bye(bye::NORMAL, "desconectado desde el móvil", nextSeq())` ya existe
    (`ProtocolCodec.kt:90`), solo falta usarlo.
  - Escribirlo **antes** de `socket.close()`, con `PRIORITY_CONTROL` y esperando a que el
    hilo `camzu-writer` lo vacíe (latch con tope ~500 ms). No basta con `enqueue()` y cerrar:
    el paquete se perdería. Mantener `running = true` hasta que el `Bye` esté escrito.
  - Puntos de salida a cubrir: botón «Detener» (`MainActivity.kt:231` → `ACTION_STOP`),
    `onDestroy` (`StreamService.kt:147`) y error de cámara (`StreamService.kt:683`).
- **Respetar el `Bye` recibido** (`readLoop`, `StreamService.kt:532`):
  - si `reason ∈ {NORMAL, APP_QUIT, SHUTDOWN}`: marcar `peer_closed`, borrar
    `resumeToken`, actualizar el estado de la UI y terminar sin backoff;
  - si es `TIMEOUT`/protocolo/EOF: comportamiento actual (reconectar con `resume`).
  - `runStream` (`StreamService.kt:342`) comprueba `peer_closed` antes de calcular el backoff.
- Exponer el estado a la UI con el mismo patrón que ya usa `streaming` en `MainActivity`
  (`MainActivity.kt:228`): `disconnectedByPeer` → texto «El PC se ha desconectado».

### A.3 Desktop (`crates/core/src/server.rs`, `crates/app/src/ui.rs`, `main.slint`)

- `ServerEvent::ClientDisconnected { reason: String }` (`server.rs:89`): pasar a un tipo
  (`origin: DisconnectOrigin { Phone, Pc, Error }` + mensaje) para que la UI no tenga que
  parsear texto. En la rama de lectura, si llega un `Bye` terminal del teléfono, marcar
  `user_disconnect = true` (hoy solo se marca al desconectar desde el PC) para que se
  invalide la sesión y se generen un QR y un token nuevos.
- **Cerrar la ventana también avisa** (`ui.rs:667`): hoy `on_close_window` solo llama a
  `quit_event_loop()`, sin `Bye`. Cambiar el canal `disconnect: watch<u64>` por uno que
  pueda llevar un `oneshot` de confirmación, o añadir un canal paralelo, y hacer que el
  handler encole el cierre y espere (con timeout de 500 ms) a que `server.rs:747` haya
  escrito el `Bye` antes de salir. `Ctrl+C` / cierre de proceso sigue la misma ruta si es
  factible en `main.rs`.
- `main.slint`: el chip/estado de Transmisión distingue «Desconectado desde el PC» de
  «El teléfono se ha desconectado»; el evento `ClientDisconnected` ya devuelve a Inicio.

### A.4 Pruebas

- `crates/core/tests/server_e2e.rs`: extender `desktop_disconnect_sends_bye_and_notifies_ui`
  (línea 358) con el caso inverso: el cliente envía `Bye(NORMAL)` ⇒ evento con
  `origin = Phone`, sesión borrada y un `Hello` con el `resume_token` antiguo recibe
  `NEED_PAIRING`.
- Manual: pulsar «Desconectar» en el PC (el móvil debe volver a Inicio sin reintentar) y
  pulsar «Detener» en el móvil (el PC debe volver a Inicio con QR nuevo). Repetir cerrando
  la ventana del desktop con el teléfono transmitiendo.

---

## Parte B — Icono de launcher según el tema

### B.1 Recursos

- Los PNG `drawable-nodpi/app_icon_{teal,cherry,lemon}.png` que ya hay son solo la
  ilustración de Inicio (`MainActivity.kt:261`). Necesitan su propio conjunto de
  **launcher**:
  - `mipmap-anydpi-v26/ic_launcher_{teal,cherry,lemon}.xml` (+ `_round`) con
    `background` y `foreground` adaptativos por tema;
  - PNGs por densidad en `mipmap-*/` como fallback para API ≤ 25;
  - colores de fondo alineados con `CamzuColors` (`Theme.kt:34`): teal / cherry / lemon,
    con la mascota Mochi en primer plano.

### B.2 Manifiesto y selección

- `AndroidManifest.xml`: quitar `MAIN`/`LAUNCHER` de `.MainActivity` y crear tres
  `<activity-alias>` (`.MainTeal`, `.MainCherry`, `.MainLemon`) apuntando a `.MainActivity`,
  cada uno con `android:icon`, `android:roundIcon`, `exported="true"` y el intent-filter.
  Solo el del tema guardado arranca habilitado (`android:enabled="true"` en uno, `false`
  en los otros) para no duplicar iconos.
- Helper `LauncherIcons.apply(context, themeIndex)` que llama a
  `PackageManager.setComponentEnabledSetting(..., DONT_KILL_APP)` para dejar activo solo
  el alias elegido. **Usar `DONT_KILL_APP` es obligatorio**: si no, se mata el proceso y
  con él el `StreamService`.
- Llamadas al helper:
  - `CamzuThemeState.select()` (`Theme.kt:28`, desde `AppearanceCard` en
    `SettingsPage.kt:321`), para que el cambio sea inmediato;
  - `CamzuThemeState.load()` / `MainActivity.onCreate` (`MainActivity.kt:110`), para
    reparar el estado tras una actualización o restauración de la app.
- Riesgo conocido: deshabilitar el alias desde el que se está ejecutando `MainActivity`
  puede reciclar la tarea y provocar un parpadeo/recreación de la Activity. El servicio
  es un componente separado y debe seguir transmitiendo. Verificar en el dispositivo;
  si el parpadeo molesta, re-lanzar `MainActivity` por el alias nuevo con
  `FLAG_ACTIVITY_CLEAR_TOP | FLAG_ACTIVITY_SINGLE_TOP` antes de deshabilitar el viejo.

### B.3 Pruebas

- Cambiar tema en Ajustes y comprobar en el launcher (y en el cajón de apps) que aparece
  un solo icono y del color correcto, en API 26+ y en un dispositivo API ≤ 25 si hay.
- Reiniciar la app y el teléfono: el icono debe permanecer. Transmitir, cambiar el tema y
  comprobar que el vídeo no se corta.

---

## Parte C — Ajustes remotos y visualización en Transmisión

### C.1 Protocolo (`docs/PROTOCOL.md`, `protocol.rs`)

- Capacidad nueva: bit 4 `REMOTE_CONFIG = 0x0010` en `§7.5`; la anuncian Android
  (`ProtocolCodec.kt:46`) y el desktop (`server.rs:358`). Solo si la intersección la tiene,
  se envían estas `Control`.
- Promover a v0.2 dos operaciones hoy reservadas en `§10.2` / `§16.2` / `§16.3`:
  - `0x20 SetVideoConfig` — datos: `width u16`, `height u16`, `fps_num u16`,
    `fps_den u16`, `bitrate_bps u32` (14 bytes, little-endian).
  - `0x12 SetLens` — datos: `lens_id u8` (`0` trasera, `1` frontal), coherente con
    `SettingsStore.camera`.
- Misma semántica que `Pause`/`Resume` (`§10.3`): petición con `request_id`, respuesta
  con `FLAG_RESPONSE`, timeout 2 s **sin cerrar la conexión**, `status = 0` OK,
  `status = 1` no soportado, `status = 2` combinación no admitida por el encoder.
- El móvil responde `status = 2` sin cambiar nada si la combinación no es soportada; el
  desktop conserva la configuración anterior. Tras aceptar, el móvil emite un
  `VideoConfig` nuevo y un IDR (`§8.1`, `§9.3`), y el desktop reinicia el offset de reloj
  como ya hace en `Resume` (`server.rs:730`).

### C.2 Desktop

- `main.slint`
  - Transmisión (`817-922`): el chip de `874-879` pasa a mostrar
    `resolución · fps FPS · bitrate · cámara`, alimentado por el `VideoConfig` real, más
    un chip «ACTUALIZANDO…» mientras la petición está en vuelo. El `fps` de entrada ya
    existe (`571-579`); añadir `bitrate-label` y `lens-label`.
  - Ajustes (`952-972`, `1017-1022`): añadir `picked(i) => { ... }` a los `Selector` de
    resolución, fps, cámara y bitrate (`Selector` ya expone `picked` en la línea 171).
    Al conectar, sincronizar los índices con el `VideoConfig` recibido en vez de forzar
    la configuración guardada.
  - Callback nueva `stream-settings-changed()` hacia Rust.
- `crates/app/src/settings.rs`: persistir también los cuatro índices (hoy solo guarda
  `theme` y `mascot`), para recordar la elección del usuario entre sesiones.
- `crates/app/src/ui.rs`
  - Handlers de los selectores → `ServerHandle::set_video_config(..)` / `set_lens(..)`.
  - `apply_events` (`401-477`): `ServerEvent::VideoConfig` pasa a incluir `bitrate_bps`
    (`server.rs:93`) y actualiza el chip; nuevo `ServerEvent::StreamConfigResult { op, status }`
    para limpiar «ACTUALIZANDO…» o revertir el selector y mostrar «No admitido».
- `crates/core/src/server.rs`
  - Ampliar `StreamRequest` (o añadir un watch dedicado) con la configuración deseada y
    enviar el `Control` correspondiente en la rama `stream.changed()` (`714-746`), con
    `request_id` y control de timeout, reutilizando `send_control_response`/pending.
  - Solo enviar si `CAP_REMOTE_CONFIG` está en la intersección de capacidades del
    `HelloAck`; si no, emitir un evento que deshabilite los selectores.
  - Tras un `VideoConfig` con firma distinta (w/h/SPS/PPS), avisar a la cámara virtual:
    en Windows hay que **recrear** el dispositivo MF, no escalar frames
    (`docs/PLAN-VCAM-WINDOWS.md:101-109`).

### C.3 Android

- `net/Protocol.kt`: constantes `CAP_REMOTE_CONFIG`, `CONTROL_SET_VIDEO_CONFIG`, `CONTROL_SET_LENS`.
- `net/ProtocolCodec.kt`: ampliar el parser de `Control` (`controlFields`, línea 137) para
  devolver también los datos (por ejemplo un `data class ControlRequest(op, requestId, data)`),
  sin romper Pause/Resume/RequestKeyframe.
- `StreamService.kt`
  - `readLoop` (`507-531`): nuevos `case`s que, como Pause/Resume, delegan en
    `lifecycleExecutor` mediante `applyRemoteSettings(...)` y responden siempre con
    `controlResponse`.
  - `applyRemoteSettings`: validar contra las resoluciones/fps soportados ya calculados
    para la cámara elegida; actualizar `streamWidth/streamHeight/streamFps/streamFront`;
    `releaseCameraAndEncoder()` (`447`) + `startCameraAndEncoder()` (`587`); el nuevo
    `VideoConfig` + IDR ya se emiten en `INFO_OUTPUT_FORMAT_CHANGED` (`693-721`).
  - Persistir lo aplicado con `SettingsStore.saveResolution/saveFps/saveCamera` y publicar
    un estado de runtime (singleton `mutableStateOf` o broadcast) para que la UI lo vea.
- `SettingsPage.kt` (`140-181`): `controlledByPc` deja de depender solo de `streaming`
  (`MainActivity.kt:244`) y pasa a reflejar el estado del servicio; los valores mostrados
  son los aplicados por el PC. Al desconectar se liberan los controles locales con los
  valores ya persistidos.

### C.4 Pruebas

- Unitarias en Rust: round-trip de `Control` con datos de `SetVideoConfig` y `SetLens`
  (`protocol.rs:696+`), y rechazo de longitudes incorrectas.
- `server_e2e.rs`: cambio de resolución/fps en vivo ⇒ el receptor aplica el nuevo
  `VideoConfig`, recibe un IDR y emite `StreamConfigResult { status: 0 }`; y un `status = 2`
  ⇒ el servidor no cambia su configuración vigente.
- Manual en el móvil: cambiar resolución, fps, cámara y bitrate desde el desktop durante
  una transmisión; comprobar en el chip de Transmisión el valor aplicado, que la imagen
  se recupera en < 1 s, que la app Android muestra «DESDE PC» con los valores nuevos y
  que la cámara virtual Windows sigue produciendo vídeo (dispositivo recreado).

---

## Orden de ejecución y criterios de «hecho»

1. **Parte A** (protocolo → core → Android → UI). Es la que más toca reconexión; conviene
   hacerla primero y verificarla con el teléfono antes de seguir.
2. **Parte B** (recursos + manifiesto + helper). Independiente de A y C; se puede hacer en
   paralelo pero se valida en dispositivo.
3. **Parte C** (protocolo → core → desktop → Android). La más larga; requiere acordar antes
   qué combinaciones de resolución/fps ofrece el desktop, porque hoy hay opciones
   (3840x2160, 60 fps) que el encoder puede rechazar.

Criterios para cada parte: `cargo fmt && cargo clippy --workspace --all-targets -- -D warnings
&& cargo test --workspace`, `./gradlew assembleDebug`, prueba manual con el flujo real, y
`docs/PROTOCOL.md` + `docs/CAMBIOS_ANDROID.md` / `docs/CAMBIOS_DESKTOP.md` actualizados.
Al terminar cada parte, marcar su casilla en `docs/PLAN.md`.

## Decisiones confirmadas

- Un `Bye` terminal **siempre borra el QR**, también cuando lo inicia el móvil: se invalida
  el `resume_token` y hay que escanear de nuevo. No se permite `resume` en ese caso.
- Los ajustes impuestos por el PC **se persisten en el móvil**, para que la UI y el próximo
  arranque coincidan con lo que se vio en Transmisión.
- El cambio de cámara frontal/trasera **se incluye en el primer alcance** (`SetLens`),
  junto a resolución, fps y bitrate. Es la parte con más riesgo (rebind de CameraX +
  recreación del encoder), por lo que se probará antes de dar la Parte C por terminada.
