# Camzu

Usa la cámara y el micrófono de tu teléfono Android como webcam y micrófono del computador (Windows y Linux).

> Estado: en desarrollo. Ver [docs/PLAN.md](docs/PLAN.md).

## Cómo trabajar con este repo

1. Instala Rust con [rustup.rs](https://rustup.rs) (en Windows también necesitas las "Build Tools de Visual Studio" con el componente C++).
2. Compila y prueba: `cargo build` y `cargo test --workspace`.
3. Ejecuta la app: `cargo run -p camzu-app`.
4. Abre el repo con opencode en la raíz (`opencode`) y empieza por el hito activo de `docs/PLAN.md`.

## Arquitectura

Ver [AGENTS.md](AGENTS.md).
