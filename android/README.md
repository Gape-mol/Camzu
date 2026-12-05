# Camzu Android

Kotlin/Compose project with CameraX, MediaCodec H.264 and a TCP client.
Open this folder with Android Studio (or use the checked-in wrapper, Gradle 8.11.1).

```bash
./gradlew assembleDebug
```

## Pairing

Start the desktop app from the repository root:

```powershell
. ./scripts/dev-env.ps1
cargo run -p camzu-app
```

In the Android app, tap **Scan PC QR code** and scan the code shown by the desktop
app. If scanning is not possible, use **Enter code** and paste the pairing link
(IP, port and token). Automatic reconnection is handled by the app.
