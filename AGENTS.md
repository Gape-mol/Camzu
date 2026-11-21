# Camzu

Aplicación que usa la cámara y el micrófono de un teléfono Android como webcam y micrófono del computador (Windows y Linux). Proyecto de portafolio.

## Arquitectura

```
Android (Kotlin: CameraX + MediaCodec H.264)
        │  stream H.264 propio sobre TCP/UDP (LAN o USB con `adb reverse`)
        ▼
Desktop (Rust)
  crates/core         protocolo, red, decodificación, métricas, trait VirtualCamera
  crates/app          UI Slint + bandeja del sistema (tray-icon)
  crates/vcam-linux   v4l2loopback + PipeWire
  crates/vcam-windows MFCreateVirtualCamera (Windows 11) + VB-Cable para el micrófono
```

Decisión de diseño: **no se usa WebRTC**. Solo LAN/USB, así que un protocolo propio estilo scrcpy es más simple y de menor latencia. Ver `docs/PROTOCOL.md`.

## Estructura del repo

- `android/` app Kotlin (Jetpack Compose, CameraX, Foreground Service)
- `crates/` workspace de Cargo (ver arriba)
- `docs/PLAN.md` hitos y estado. **Léelo antes de empezar cualquier tarea.**
- `docs/PROTOCOL.md` especificación del protocolo de red
- `.opencode/agent/` subagentes especializados

## Comandos

```bash
cargo build                  # compilar todo el workspace
cargo run -p camzu-app    # ejecutar la app de escritorio
cargo test --workspace       # tests
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

Android: `cd android && ./gradlew assembleDebug`

## Reglas de código

### Rust
- Edición 2024. Dependencias compartidas se declaran en `[workspace.dependencies]` y se usan con `dep.workspace = true`.
- Errores: `thiserror` en librerías, `anyhow` en binarios.
- Sin `unwrap()`/`expect()` fuera de tests y de `main` (usar `?`).
- Logs con `tracing`, nunca `println!`.
- Todo código `unsafe` o FFI va aislado en un módulo pequeño con un comentario `// SAFETY:` que justifique cada bloque.
- Código específico de plataforma solo en `vcam-*`; `core` debe compilar en cualquier SO.
- Antes de dar una tarea por terminada deben pasar `cargo fmt`, `cargo clippy` y `cargo test`.

### Kotlin
- Jetpack Compose para UI, corrutinas para concurrencia, sin librerías innecesarias.
- La transmisión vive en un Foreground Service, nunca en una Activity.

## Flujo de trabajo

1. Leer `docs/PLAN.md` y trabajar solo en el hito activo.
2. Cambios pequeños y verificables; compilar después de cada cambio.
3. Si una decisión afecta la arquitectura o el protocolo, actualizar `AGENTS.md` o `docs/PROTOCOL.md` en el mismo cambio.
4. Al terminar un hito, marcar su casilla en `docs/PLAN.md`.
5. No agregar dependencias pesadas sin justificarlo en el mensaje del commit.

## Subagentes

Invócalos con `@nombre` o deja que el agente principal los use:

| Agente | Úsalo para |
|---|---|
| `@protocol` | Diseñar y documentar el protocolo de red |
| `@rust-core` | Red, decodificación, métricas en `crates/core` |
| `@android` | App Kotlin (cámara, encoder, servicio) |
| `@vcam` | Cámaras y micrófonos virtuales (Linux/Windows) |
| `@ui` | Interfaz Slint y bandeja del sistema |
| `@reviewer` | Revisión de código, solo lectura |
| `@docs` | README, diagramas y documentación técnica |
