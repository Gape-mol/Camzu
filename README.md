# Camzu

[English](README.md) · [Español](README.es.md)

Use your Android phone's camera and microphone as a webcam and microphone for your computer (Windows and Linux).

> Status: under development. See [docs/PLAN.md](docs/PLAN.md) and [docs/PROTOCOL.md](docs/PROTOCOL.md). The technical docs in `docs/` are written in Spanish.

## Architecture

```
Android (Kotlin: CameraX + MediaCodec H.264)
        │  custom H.264 stream over TCP (LAN, or USB via `adb reverse`)
        ▼
Desktop (Rust)
  crates/core         protocol, networking, decoding, metrics, VirtualCamera trait
  crates/app          Slint UI (system tray planned)
  crates/vcam-linux   v4l2loopback + PipeWire
  crates/vcam-windows MFCreateVirtualCamera (Windows 11) + VB-Cable for the microphone
```

WebRTC is not used: on a LAN or over USB, a custom scrcpy-style protocol is simpler and has lower latency.

## Setting up the environment (Windows)

The decoder uses `ffmpeg-next`, which needs two native dependencies:

1. **FFmpeg 8.1 shared, LGPL variant** (BtbN builds, `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`). Version 8.1 is used instead of `master` because `master` headers are newer than the crate's bindings. The `gpl` variant also builds, but it must not be bundled in installers (see [THIRD_PARTY.md](THIRD_PARTY.md)).
2. **LLVM/libclang**, because `ffmpeg-sys-next` generates its bindings with `bindgen`.

Place both in `.tools/` (ignored by Git) and run:

```powershell
. ./scripts/dev-env.ps1
cargo build
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

On Linux you only need `pkg-config`, `libclang-dev` and the FFmpeg development packages (`libavcodec-dev`, `libavformat-dev`, `libavutil-dev`, `libswscale-dev`, `libswresample-dev`, `libavdevice-dev`, `libavfilter-dev`).

## Running the desktop app

```powershell
cargo run -p camzu-app
```

The pairing QR code is generated at startup and encodes the IP, the port and the token. On the phone, tap **Scan PC QR code** (portrait, with a square frame). The token is single-use and is invalidated once the phone authenticates.

The panel shows the resolution and FPS **announced by the phone** in real time (it updates by itself when the settings change), next to the locally measured FPS.

Useful options:

```powershell
cargo run -p camzu-app -- --port 52183 --token <64-hex>
cargo run -p camzu-app -- --host 192.168.1.10   # choose the LAN interface
cargo run -p camzu-app -- --usb                 # USB mode (see below)
```

### USB mode (no WiFi)

In another terminal, with the phone connected over USB and USB debugging enabled:

```powershell
adb reverse tcp:52183 tcp:52183
```

Start the desktop app with `--usb` and show the QR code (the `host` will be `127.0.0.1`). Traffic goes through the cable. If you had already paired over WiFi, scanning the USB-mode QR code creates a new session.

**Recommended for long sessions:** over USB the phone charges while it streams. It requires USB debugging, and some manufacturers kill `adb` when the screen locks, so test it on your specific device.

The **"Screen off"** setting shows a black overlay with brightness 0 (double tap to exit); the service holds a `PARTIAL_WAKE_LOCK` and a `WifiLock` so the session survives. On LCD screens the backlight stays on, so the real saving should be measured with `dumpsys batterystats`. The desktop **"Pause"** button releases the phone's camera and encoder without closing the session; the LED turns off and reconnecting is instant when you press **"Resume"**. More details and measurements are in `docs/BENCHMARKS.md`.

### Virtual camera on Windows (Windows 11 22000+)

**One-time installation (administrator):** run `Camzu.exe --install-vcam` from an elevated terminal, or `./scripts/install-vcam.ps1` (it elevates itself, restarts FrameServer and checks the registration). It copies `camzu_vcam_source.dll` to `%ProgramData%\Camzu` and registers its CLSID in `HKLM`. This step is mandatory: FrameServer and Frame Server Monitor load the DLL under `Local Service`/`Local System` accounts and cannot see an `HKCU` registration or a DLL inside the user profile. Without it `MFCreateVirtualCamera` exists but `Start` returns `E_NOINTERFACE` and the camera does not show up.

The DLL is built with the static CRT (`.cargo/config.toml`, `-C target-feature=+crt-static`) so it does not depend on `vcruntime140.dll` inside FrameServer. When you reinstall the DLL you must restart the service (`net stop FrameServer` + `net start FrameServer`, elevated console) and open Camzu **before** the video app; otherwise FrameServer keeps using the previous version loaded in memory.

After that, starting the desktop app creates the **"Camzu Camera"** device with `MFCreateVirtualCamera` and removes it on exit. The compiled DLL sits next to `Camzu.exe` in `target/debug` or `target/release`.

Before using it, enable **Privacy & security → Camera → Let desktop apps access your camera** in Windows. If the permission is off, or the system is older than Windows 11, the app keeps working with the preview and logs a warning.

```powershell
cargo build --workspace
# Once, as administrator (installs the DLL and restarts FrameServer):
./scripts/install-vcam.ps1
# Manual equivalent, in an elevated terminal:
.\target\debug\Camzu.exe --install-vcam
.\target\debug\Camzu.exe --uninstall-vcam   # removes the COM registration and exits

cargo run -p camzu-app -- --no-vcam          # disables the virtual camera
```

The camera always outputs NV12 1920×1080@30: the phone's stream is scaled to that format, so changing resolution, FPS or lens does not force you to reopen the camera in OBS or Discord. While no phone is connected it shows a "Waiting for your phone" screen. It appears in OBS, Zoom, Teams, the Camera app and the browser as "Camzu Camera". The panel shows how many applications are using it; with 0 consumers and the window minimized, the phone stops streaming. To check the media source without opening OBS: `cargo run -p camzu-vcam-verify`. To list the cameras Media Foundation sees ("Camzu Camera (Windows Virtual Camera)" should appear while the app is open): `cargo run -p camzu-vcam-verify --bin vcam-device-diag`. Technical details are in `docs/PLAN-VCAM-WINDOWS.md`.

## Building the Android app

Open `android/` with Android Studio (or run `./gradlew assembleDebug` from `android/` with `ANDROID_HOME` set). The Gradle wrapper is checked in. The app includes the camera, the H.264 encoder, the TCP client, the QR scanner and automatic reconnection.

The **"Settings"** screen lets you choose resolution and FPS (detected from the camera), front/rear lens, language (Spanish, English, Portuguese), and shows app information. **Tap the preview** to focus at that point; focus also applies to the camera that is streaming.

## Working on this repo

1. Read `AGENTS.md` and `docs/PLAN.md`; work only on the active milestone.
2. Keep changes small and verifiable; build after every change.
3. Before calling a task done: `cargo fmt`, `cargo clippy` and `cargo test`.

## License

Camzu is released under the [MIT license](LICENSE). Third-party dependencies and their licenses are listed in [THIRD_PARTY.md](THIRD_PARTY.md).
