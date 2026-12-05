# Camzu

[English](README.md) · **Español**

Usa la cámara y el micrófono de tu teléfono Android como webcam y micrófono del computador (Windows y Linux).

> Estado: en desarrollo. Ver [docs/PLAN.md](docs/PLAN.md) y [docs/PROTOCOL.md](docs/PROTOCOL.md).

## Arquitectura

```
Android (Kotlin: CameraX + MediaCodec H.264)
        │  stream H.264 propio sobre TCP (LAN o USB con `adb reverse`)
        ▼
Desktop (Rust)
  crates/core         protocolo, red, decodificación, métricas, trait VirtualCamera
  crates/app          UI Slint (la bandeja del sistema está planificada)
  crates/vcam-linux   v4l2loopback + PipeWire
  crates/vcam-windows MFCreateVirtualCamera (Windows 11) + VB-Cable para el micrófono
```

No se usa WebRTC: en LAN/USB un protocolo propio estilo scrcpy es más simple y de menor latencia.

## Preparar el entorno (Windows)

El decodificador usa `ffmpeg-next`, que necesita dos dependencias nativas:

1. **FFmpeg 8.1 compartido, variante LGPL** (BtbN builds, `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`). Se usa 8.1, no `master`: las cabeceras de `master` son más nuevas que los bindings del crate. La variante `gpl` también compila, pero no debe incluirse en instaladores (ver [THIRD_PARTY.md](THIRD_PARTY.md)).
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

El QR de emparejamiento se genera al iniciar la app y muestra la IP, el puerto y el token. En el móvil, pulsa **Escanear QR del PC** (vertical, con marco cuadrado). El token es de un solo uso y se invalida cuando el teléfono autentica.

El panel muestra la resolución y los FPS **anunciados por el teléfono** en tiempo real (si cambia la configuración se actualiza solo), junto a los FPS medidos localmente.

Opciones útiles:

```powershell
cargo run -p camzu-app -- --port 52183 --token <64-hex>
cargo run -p camzu-app -- --host 192.168.1.10   # elegir interfaz LAN
cargo run -p camzu-app -- --usb          # modo USB (ver abajo)
```

### Modo USB (sin WiFi)

En otra terminal, con el teléfono conectado por USB y la depuración activada:

```powershell
adb reverse tcp:52183 tcp:52183
```

Arranca el desktop con `--usb` y muestra el QR (el `host` será `127.0.0.1`). El tráfico va por el cable. Si ya habías emparejado por WiFi, escanear el QR del modo USB crea una sesión nueva.

**Modo recomendado para largas sesiones:** por USB el teléfono se carga mientras transmite. Requiere depuración USB; algunos fabricantes matan `adb` al bloquear la pantalla, así que conviene probarlo en el dispositivo concreto.

El ajuste **«Pantalla apagada»** muestra un overlay negro con brillo 0 (doble toque para salir); el servicio mantiene un `PARTIAL_WAKE_LOCK` y un `WifiLock` para que la sesión sobreviva. En pantallas LCD el backlight sigue encendido: el ahorro real se mide con `dumpsys batterystats`. El botón **«Pausar»** del desktop libera cámara y encoder del teléfono sin cerrar la sesión; el LED se apaga y la reconexión es inmediata al pulsar **«Reanudar»**. Ver más detalles y mediciones en `docs/BENCHMARKS.md`.

### Cámara virtual en Windows (Windows 11 22000+)

**Instalación única (administrador):** ejecuta `Camzu.exe --install-vcam` desde una terminal elevada, o `./scripts/install-vcam.ps1` (se eleva solo, reinicia FrameServer y comprueba el registro). Copia `camzu_vcam_source.dll` a `%ProgramData%\Camzu` y registra su CLSID en `HKLM`. Es obligatorio: FrameServer y Frame Server Monitor cargan la DLL con cuentas `Local Service`/`Local System` y no ven un registro `HKCU` ni una DLL dentro del perfil de usuario. Sin este paso `MFCreateVirtualCamera` existe pero `Start` devuelve `E_NOINTERFACE` y la cámara no aparece.

La DLL se compila con el CRT estático (`.cargo/config.toml`, `-C target-feature=+crt-static`) para no depender de `vcruntime140.dll` dentro de FrameServer. Al reinstalar la DLL hay que reiniciar el servicio (`net stop FrameServer` + `net start FrameServer`, consola elevada) y abrir Camzu **antes** que la app de vídeo; si no, FrameServer sigue usando la versión anterior cargada en memoria.

Después, al arrancar el desktop se crea el dispositivo **«Camzu Camera»** con `MFCreateVirtualCamera` y se retira al cerrar. La DLL compilada queda junto a `Camzu.exe` en `target/debug` o `target/release`.

Antes de usarla, activa en Windows **Privacidad y seguridad → Cámara → Permitir que las aplicaciones de escritorio accedan a la cámara**. Si el permiso está desactivado o el sistema es anterior a Windows 11, la app sigue funcionando con la preview y registra un aviso en los logs.

```powershell
cargo build --workspace
# Una sola vez, como administrador (instala la DLL y reinicia FrameServer):
./scripts/install-vcam.ps1
# Equivalente manual, en una terminal elevada:
.\target\debug\Camzu.exe --install-vcam
.\target\debug\Camzu.exe --uninstall-vcam   # quita el registro COM y sale

cargo run -p camzu-app -- --no-vcam          # desactiva la cámara virtual
```

La cámara entrega siempre NV12 1920×1080@30: el stream del teléfono se escala a ese formato, así que cambiar resolución, FPS o lente no obliga a reabrir la cámara en OBS o Discord. Mientras no haya un teléfono conectado muestra la pantalla «Esperando tu teléfono». Aparece en OBS, Zoom, Teams, la app Cámara y el navegador como «Camzu Camera». El panel indica cuántas aplicaciones la están usando; con 0 consumidores y la ventana minimizada el teléfono deja de transmitir. Para comprobar el media source sin abrir OBS: `cargo run -p camzu-vcam-verify`. Para listar las cámaras que ve Media Foundation (debe aparecer «Camzu Camera (Windows Virtual Camera)» mientras la app esté abierta): `cargo run -p camzu-vcam-verify --bin vcam-device-diag`. El detalle técnico está en `docs/PLAN-VCAM-WINDOWS.md`.

## Compilar la app Android

Abre `android/` con Android Studio (o usa `./gradlew assembleDebug` desde `android/` con `ANDROID_HOME` configurado). El wrapper de Gradle ya está versionado. Incluye cámara, codificador H.264, cliente TCP, escáner QR y reconexión automática.

El botón **«Ajustes»** permite elegir resolución y FPS (detectados de la cámara), cámara frontal/trasera, idioma (español, inglés, portugués) y consultar la información de la app. **Toca la vista previa** para enfocar en ese punto; el enfoque se aplica también a la cámara que transmite.

## Cómo trabajar con este repo

1. Lee `AGENTS.md` y `docs/PLAN.md`; trabaja solo en el hito activo.
2. Cambios pequeños y verificables; compila después de cada cambio.
3. Antes de dar una tarea por terminada: `cargo fmt`, `cargo clippy` y `cargo test`.

## Licencia

Camzu se distribuye bajo la licencia [MIT](LICENSE). Las dependencias de terceros y sus licencias están en [THIRD_PARTY.md](THIRD_PARTY.md).
