# Entorno de desarrollo local en Windows (no versionado: .tools/ está ignorado).
# Uso: . ./scripts/dev-env.ps1
$root = Split-Path -Parent $PSScriptRoot

$ffmpeg = Get-ChildItem -Path "$root\.tools" -Directory -Filter 'ffmpeg-n8.1-*' |
    Select-Object -First 1
$llvm = Get-ChildItem -Path "$root\.tools" -Directory -Filter 'clang+llvm-*-windows-msvc' |
    Select-Object -First 1
$android = Get-ChildItem -Path "$root\.tools" -Directory -Filter 'android-sdk' |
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

if ($android) {
    $env:ANDROID_HOME = $android.FullName
    $env:ANDROID_SDK_ROOT = $android.FullName
    # admite tanto sdkmanager "classic" como el zip de cmdline-tools suelto
    $env:ADB_VENDOR_KEYS = Join-Path $env:USERPROFILE '.android'
    $env:PATH = "$($android.FullName)\platform-tools;$($android.FullName)\cmdline-tools\latest\bin;$env:PATH"
    Write-Host "ANDROID_HOME=$env:ANDROID_HOME"
    if (-not $env:JAVA_HOME) {
        $java = Get-ChildItem -Path "$env:USERPROFILE\Java" -Directory -Filter '*jdk*' |
            Select-Object -First 1
        if ($java) {
            $env:JAVA_HOME = $java.FullName
            Write-Host "JAVA_HOME=$env:JAVA_HOME"
        }
    }
} else {
    Write-Warning 'No se encontró .tools/android-sdk: adb y Gradle no estarán en PATH.'
}
