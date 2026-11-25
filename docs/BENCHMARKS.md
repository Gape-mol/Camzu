# Mediciones de rendimiento

Resultados del plan de rendimiento (`docs/plan-rendimiento.md`). Las cifras con
batería/temperatura siguen pendientes: hacen falta sesiones largas con
`dumpsys batterystats`.

## Entorno

| Dato | Valor |
|---|---|
| Fecha | 2026-11-23/24 |
| PC | Windows, `cargo run -p camzu-app -- --usb`, build **debug** |
| Teléfono | Motorola Edge 50 Fusion, Android 15, APK `assembleDebug` |
| Conexión | USB con `adb reverse tcp:52183 tcp:52183` |
| Resolución | 1280×720 @ 30 fps |
| Método CPU | `Get-Process Camzu.CPU` (segundos de CPU del proceso) |
| Latencia | logs `latencia ... us=` del reactor (`Ping`/`Pong` + PTS) |

## Fase 1 — Desktop en reposo

Sin teléfono, build debug, 6 s de observación:

| Métrica | Antes (timer 16 ms) | Después |
|---|---:|---:|
| CPU acumulada en 6 s | no medido | **0,00 s** |
| Hilos del proceso | 6 (main + 2 puente + multi-thread runtime + …) | **4** |
| Working set | no medido | 21,3 MB |
| Repintados periódicos | 60/s por `slint::Timer` | 0 (animación condicionada) |
| Timer restante | 16 ms | 1 s, solo reacciona a mensajes de Windows |

## Fase 2 — Pause/Resume (medido con teléfono real)

| Escenario | CPU del desktop | Vídeo | Cámara del teléfono |
|---|---:|---|---|
| Conectado en Inicio (pausado) | **0,078 s / 8 s** (~1 % de un núcleo) | ningún `VideoFrame` | `DISCONNECT device 0` en `dumpsys media.camera` |
| Página Transmisión (720p30) | **1,484 s / 5 s** (~30 % de un núcleo, debug) | 30 fps, preview activa | `CONNECT device 0` |
| Repetición en streaming | 2,219 s / 8 s (~28 %) | estable | — |

- `stream: pause` → `Control Pause recibido` → `DISCONNECT device 0`: 0,3 s.
- `stream: resume` → `Control Resume recibido` → `VideoConfig enviado`: **0,54 s**.
- El LED se apaga en pausa (confirmado por la desconexión del dispositivo de cámara).
- Falta medir en `--release`: la CPU del build debug no es representativa.

## Fase 3 — Latencia extremo a extremo

Muestras del reactor con 720p30 por USB (microsegundos): `11432, 4565, 11524,
15324, 10531, 10580, 14160, 12222`. RTT de `Ping`/`Pong`: 1,6–3,4 ms.

Durante las pruebas aparecieron dos valores corruptos (60000 ms y 0 ms) causados
porque el `Pong` se encolaba con un PTS antiguo o se calculaba durante la pausa.
Corregido en esta sesión:

- El `Pong` se regenera en el hilo escritor con el PTS vigente en ese instante.
- El servidor ignora `Pong` sin vídeo en el último segundo y reinicia el offset
  cuando cambia `VideoConfig` (Resume).

Tras el arreglo la latencia vuelve al rango histórico (2–12 ms por WiFi en
`docs/PLAN.md`). Queda calcular p50/p95 en release y por WiFi.

## Escenarios pendientes (§0 del plan)

| # | Escenario | CPU/GPU desktop | RAM desktop | Batería/temperatura | Latencia p95 |
|---:|---|---|---|---|---|
| 1 | Desktop abierto, sin teléfono | medido en debug | medido en debug | — | — |
| 2 | Minimizado / bandeja, con teléfono | pendiente | pendiente | — | pendiente |
| 3 | Transmisión, 720p30 | medido en debug | pendiente | — | pendiente |
| 3b | Transmisión, 1080p30 | pendiente | pendiente | — | pendiente |
| 4 | Teléfono, pantalla encendida | — | — | pendiente | — |
| 5 | Teléfono, pantalla apagada | — | — | pendiente | — |
| 6 | Teléfono en pausa | medido (desktop) | pendiente | pendiente | — |

Comandos para completar la tabla:

```powershell
Get-Counter '\Process(Camzu)\% Processor Time'
(Get-Process Camzu).Threads.Count
(Get-Process Camzu).WorkingSet64
```

```bash
adb shell dumpsys batterystats --reset
adb shell dumpsys batterystats --charged com.camzu.app > battery.txt
adb shell dumpsys media.camera | grep -i "device.*open"
adb shell dumpsys media.codec | grep -i codec
adb shell dumpsys thermalservice
```

## Notas sobre la salida YUV

El decoder ya produce YUV bajo demanda y la preview se escala a ≤ 480×270, pero
sin backend de cámara virtual (hitos 2 y 4) no se solicita la salida YUV completa.
El ahorro real de CPU/RAM al escribir directamente en v4l2loopback / Media
Foundation queda pendiente de esos hitos.
