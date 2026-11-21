# Entorno de desarrollo local en Windows (no versionado: .tools/ está ignorado).
# Uso: . ./scripts/dev-env.ps1
$root = Split-Path -Parent $PSScriptRoot

$ffmpeg = Get-ChildItem -Path "$root\.tools" -Directory -Filter 'ffmpeg-n8.1-*' |
    Select-Object -First 1
$llvm = Get-ChildItem -Path "$root\.tools" -Directory -Filter 'clang+llvm-*-windows-msvc' |
    Select-Object -First 1

if (-not $ffmpeg -or -not $llvm) {
    Write-Warning 'Faltan FFmpeg 8.1 o LLVM en .tools/. Consulta README.md.'
    return
}

$env:FFMPEG_DIR = $ffmpeg.FullName
$env:LIBCLANG_PATH = Join-Path $llvm.FullName 'bin'
$env:PATH = "$($ffmpeg.FullName)\bin;$($llvm.FullName)\bin;$env:PATH"
Write-Host "FFMPEG_DIR=$env:FFMPEG_DIR"
Write-Host "LIBCLANG_PATH=$env:LIBCLANG_PATH"
