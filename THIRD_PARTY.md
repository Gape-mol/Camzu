# Third-party software

Camzu is MIT-licensed software (see [LICENSE](LICENSE)). This document summarizes
the dependencies that require special notices when distributing binaries.

## FFmpeg

- **Usage:** H.264 decoding (`libavcodec`), color conversion and scaling
  (`libswscale`) and utilities (`libavutil`, `libswresample`), dynamically linked
  (DLLs) through the `ffmpeg-next` crate.
- **License:** LGPL 2.1 or later, as long as an **LGPL** build is used.
- **Website and source code:** <https://ffmpeg.org/>
- **Recommended Windows build:** BtbN, `ffmpeg-n8.1-latest-win64-lgpl-shared-8.1`
  (<https://github.com/BtbN/FFmpeg-Builds>).

### Rules for installers and releases

1. Distribute **LGPL builds only**. `gpl` builds include GPL components and would
   require complying with the GPL for the whole package.
2. Keep the FFmpeg DLLs as separate shared libraries (do not link them statically
   into the executable) so users can replace them.
3. Include in the installer the FFmpeg LGPL license text (shipped in the build
   folder as `LICENSE.txt`) and this file.
4. State the exact version used and where to get its source code
   (<https://ffmpeg.org/download.html>).
5. Camzu does not use FFmpeg encoders (such as `libx264`): the phone encodes and
   the PC only decodes. If a GPL encoder is ever added, this policy must be reviewed.

## Other dependencies

Rust and Android (Gradle) dependencies use permissive licenses (MIT, Apache-2.0,
BSD) unless their own package states otherwise. Before each release, regenerate
the list with `cargo about` or `cargo deny check licenses` and review the Android
libraries (CameraX, ZXing, etc.).
