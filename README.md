# Camzu

Usa la cámara y el micrófono de tu teléfono Android como webcam y micrófono del computador (Windows y Linux).

> Estado: en desarrollo. Ver [docs/PLAN.md](docs/PLAN.md) y [docs/PROTOCOL.md](docs/PROTOCOL.md).

## Arquitectura

```
Android (Kotlin: CameraX + MediaCodec H.264)
        │  stream H.264 propio sobre TCP (LAN o USB con `adb reverse`)
        ▼
Desktop (Rust)
  crates/core         protocolo, red, decodificación, métricas, trait VirtualCamera
  crates/app          UI Slint + bandeja del sistema (tray-icon)
  crates/vcam-linux   v4l2loopback + PipeWire
  crates/vcam-windows MFCreateVirtualCamera (Windows 11) + VB-Cable para el micrófono
```

No se usa WebRTC: en LAN/USB un protocolo propio estilo scrcpy es más simple y de menor latencia.

## Preparar el entorno (Windows)

El decodificador usa `ffmpeg-next`, que necesita dos dependencias nativas:

1. **FFmpeg 8.1 compartido** (BtbN builds). Se usa 8.1, no `master`: las cabeceras de `master` son más nuevas que los bindings del crate.
2. **LLVM/libclang**, porque `ffmpeg-sys-next` genera bindings con `bindgen`.

Coloca ambos en `.tools/` (ignorado por Git) y ejecuta:

```powershell
. ./scripts/dev-env.ps1
cargo build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

En Linux basta con `pkg-config`, `libclang-dev` y los paquetes de desarrollo de FFmpeg (`libavcodec-dev`, `libavformat-dev`, `libavutil-dev`, `libswscale-dev`, `libswresample-dev`, `libavdevice-dev`, `libavfilter-dev`).

## Ejecutar la app de escritorio

```powershell
cargo run -p camzu-app
```

Pulsa **«Emparejar QR»** en la ventana para mostrar el código con IP, puerto y token. También puedes generarlo al arrancar con `--pair`; el panel tiene un botón **«Cerrar QR»**. En el móvil, pulsa **«Escanear QR del PC»** (vertical, con marco cuadrado). El token es de un solo uso: se rota al mostrar el QR y se invalida cuando el teléfono autentica.

El panel muestra la resolución y los FPS **anunciados por el teléfono** en tiempo real (si cambia la configuración se actualiza solo), junto a los FPS medidos localmente.

Opciones útiles:

```powershell
cargo run -p camzu-app -- --port 52183 --token <64-hex>
cargo run -p camzu-app -- --host 192.168.1.10   # elegir interfaz LAN
cargo run -p camzu-app -- --usb --pair          # modo USB (ver abajo)
```

### Modo USB (sin WiFi)

En otra terminal, con el teléfono conectado por USB y la depuración activada:

```powershell
adb reverse tcp:52183 tcp:52183
```

Arranca el desktop con `--usb` y muestra el QR (el `host` será `127.0.0.1`). El tráfico va por el cable. Si ya habías emparejado por WiFi, escanear el QR del modo USB crea una sesión nueva.

## Compilar la app Android

Abre `android/` con Android Studio (o usa `./gradlew assembleDebug` desde `android/` con `ANDROID_HOME` configurado). El wrapper de Gradle ya está versionado. Incluye cámara, codificador H.264, cliente TCP, escáner QR y reconexión automática.

El botón **«Ajustes»** permite elegir resolución y FPS (detectados de la cámara), cámara frontal/trasera, idioma (español, inglés, portugués) y consultar la información de la app. **Toca la vista previa** para enfocar en ese punto; el enfoque se aplica también a la cámara que transmite.

## Cómo trabajar con este repo

1. Lee `AGENTS.md` y `docs/PLAN.md`; trabaja solo en el hito activo.
2. Cambios pequeños y verificables; compila después de cada cambio.
3. Antes de dar una tarea por terminada: `cargo fmt`, `cargo clippy` y `cargo test`.
