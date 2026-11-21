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

La ventana muestra la IP y el puerto de escucha en el estado; el token de emparejamiento se imprime en la consola. Puedes fijar otro puerto o token con:

```powershell
cargo run -p camzu-app -- --port 52183 --token <64-hex>
```

## Compilar la app Android

Abre `android/` con Android Studio (o usa `./gradlew assembleDebug` desde `android/` con `ANDROID_HOME` configurado). El wrapper de Gradle ya está versionado. Hito 1: vista previa local; el envío H.264 llega en el siguiente paso.

## Cómo trabajar con este repo

1. Lee `AGENTS.md` y `docs/PLAN.md`; trabaja solo en el hito activo.
2. Cambios pequeños y verificables; compila después de cada cambio.
3. Antes de dar una tarea por terminada: `cargo fmt`, `cargo clippy` y `cargo test`.
