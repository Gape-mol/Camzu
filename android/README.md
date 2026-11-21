# Camzu Android

Proyecto Kotlin/Compose con CameraX, MediaCodec H.264 y cliente TCP.
Abre esta carpeta con Android Studio (o usa el wrapper versionado, Gradle 8.11.1).

```bash
./gradlew assembleDebug
```

## Emparejamiento manual (Hito 1)

Todavía no hay QR (Hito 3). Arranca el desktop:

```powershell
. ./scripts/dev-env.ps1   # desde la raíz del repo
cargo run -p camzu-app
```

La consola imprime un token hexadecimal. En la app Android introduce la IP
del PC, el puerto (52183) y ese token, y pulsa "Iniciar transmisión".
El QR y la reconexión llegan en el Hito 3.
