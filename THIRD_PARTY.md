# Software de terceros

Camzu es software MIT (ver [LICENSE](LICENSE)). Este documento resume las
dependencias que requieren un aviso especial al distribuir binarios.

## FFmpeg

- **Uso:** decodificación H.264 (`libavcodec`), conversión y escalado de color
  (`libswscale`) y utilidades (`libavutil`, `libswresample`), enlazados de forma
  dinámica (DLL) a través del crate `ffmpeg-next`.
- **Licencia:** LGPL 2.1 o posterior, siempre que se use una build **LGPL**.
- **Sitio y código fuente:** <https://ffmpeg.org/>
- **Build recomendada para Windows:** BtbN, `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`
  (<https://github.com/BtbN/FFmpeg-Builds>).

### Reglas para instaladores y releases

1. Distribuir **solo builds LGPL** de FFmpeg. Las builds `gpl` incluyen
   componentes GPL y obligarían a cumplir la GPL en el paquete completo.
2. Mantener las DLL de FFmpeg como bibliotecas compartidas separadas (no
   enlazarlas estáticamente al ejecutable) para que el usuario pueda sustituirlas.
3. Incluir en el instalador el texto de la licencia LGPL de FFmpeg (viene en la
   carpeta de la build como `LICENSE.txt`) y este archivo.
4. Indicar la versión exacta usada y dónde obtener su código fuente
   (<https://ffmpeg.org/download.html>).
5. Camzu no usa codificadores de FFmpeg (como `libx264`): el teléfono codifica
   y el PC solo decodifica. Si algún día se añade un codificador GPL, hay que
   revisar esta política.

## Otras dependencias

Las dependencias de Rust y de Android (Gradle) usan licencias permisivas
(MIT, Apache-2.0, BSD) salvo que su propio paquete indique lo contrario. Antes de
cada release conviene regenerar la lista con `cargo about` o `cargo deny check licenses`
y revisar las bibliotecas de Android (CameraX, ZXing, etc.).
