# Instala la cámara virtual de Windows (Hito 4) y deja FrameServer limpio.
#
# Uso (sin administrador: se eleva solo, acepta el UAC):
#   ./scripts/install-vcam.ps1
#   ./scripts/install-vcam.ps1 -Exe target/release/Camzu.exe
#
# Qué hace, en orden:
#   1. Ejecuta `Camzu.exe --install-vcam`: copia `camzu_vcam_source.dll` a
#      %ProgramData%\Camzu, prepara la carpeta del anillo con ACL para
#      LocalService y registra el CLSID en HKLM.
#   2. Reinicia el servicio FrameServer para que suelte la DLL anterior; si no
#      se hace, Windows sigue cargando la versión vieja hasta el reinicio.
#   3. Comprueba el registro COM y la versión instalada de la DLL.
#
# Después: abre Camzu y luego la app de vídeo (OBS, Discord, Cámara...).

[CmdletBinding()]
param(
    [string]$Exe = '',
    [switch]$NoRestartFrameserver,
    # PATH del proceso que eleva. Al elevar con ShellExecute el hijo pierde el
    # PATH del shell (y con él las DLL de FFmpeg de .tools/), así que lo pasamos.
    [string]$ParentPath = ''
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
# El proceso elevado abre su propia consola; este log permite leerlo después.
$logFile = Join-Path $env:TEMP 'camzu-install-vcam.log'

# --- Autoelevación -----------------------------------------------------------
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = [Security.Principal.WindowsPrincipal]::new($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Host 'Se necesitan permisos de administrador: pidiendo elevación (UAC)...'
    Remove-Item $logFile -ErrorAction SilentlyContinue
    $arguments = @(
        '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', "`"$PSCommandPath`""
    )
    if ($Exe) { $arguments += @('-Exe', "`"$Exe`"") }
    if ($NoRestartFrameserver) { $arguments += '-NoRestartFrameserver' }
    if ($env:PATH) { $arguments += @('-ParentPath', "`"$env:PATH`"") }
    $elevated = Start-Process -FilePath 'pwsh.exe' -ArgumentList $arguments -Verb RunAs -PassThru -Wait
    Write-Host "Proceso elevado terminado con código $($elevated.ExitCode)."
    if (Test-Path $logFile) {
        Write-Host "--- $logFile ---"
        Get-Content $logFile | Write-Host
    }
    exit $elevated.ExitCode
}

Start-Transcript -Path $logFile -Force | Out-Null
if ($ParentPath) { $env:PATH = $ParentPath }

if (-not $Exe) { $Exe = Join-Path $root 'target\release\Camzu.exe' }
$Exe = [IO.Path]::GetFullPath($Exe)
if (-not (Test-Path $Exe)) {
    throw "No existe $Exe. Compila antes con: cargo build --release"
}

$dll = Join-Path (Split-Path -Parent $Exe) 'camzu_vcam_source.dll'
if (-not (Test-Path $dll)) {
    throw "Falta $dll. `cargo build --release` compila también el crate camzu-vcam-source."
}

Write-Host "== 1/3 Instalando la cámara virtual ==" -ForegroundColor Cyan
Write-Host "exe: $Exe"
& $Exe --install-vcam
if ($LASTEXITCODE -ne 0) { throw "Camzu.exe --install-vcam falló con código $LASTEXITCODE" }

if (-not $NoRestartFrameserver) {
    Write-Host "== 2/3 Reiniciando FrameServer ==" -ForegroundColor Cyan
    $service = Get-Service FrameServer -ErrorAction SilentlyContinue
    if (-not $service) {
        Write-Warning 'No existe el servicio FrameServer en este equipo.'
    } else {
        # `-Force` para arrastrar FrameServerMonitor si está corriendo.
        Stop-Service FrameServer -Force -ErrorAction SilentlyContinue
        Start-Sleep -Milliseconds 500
        Start-Service FrameServer
        Get-Service FrameServer, FrameServerMonitor -ErrorAction SilentlyContinue |
            Format-Table Name, Status, StartType -AutoSize | Out-String | Write-Host
    }
}

Write-Host "== 3/3 Comprobando ==" -ForegroundColor Cyan
# Debe coincidir con `camzu_vcam_ipc::SOURCE_CLSID`.
$clsid = '{C4A7E1B2-3D45-4F6A-9B18-7D2E5F0A1C43}'
$key = "HKLM:\SOFTWARE\Classes\CLSID\$clsid\InprocServer32"
if (Test-Path $key) {
    $registered = (Get-ItemProperty $key).'(default)'
    Write-Host "CLSID registrado -> $registered" -ForegroundColor Green
} else {
    Write-Warning "El CLSID $clsid no está registrado en HKLM."
}

$installed = Join-Path $env:ProgramData 'Camzu\camzu_vcam_source.dll'
if ((Test-Path $installed) -and (Test-Path $dll)) {
    $a = Get-Item $dll
    $b = Get-Item $installed
    if ($a.Length -eq $b.Length -and $a.LastWriteTime -eq $b.LastWriteTime) {
        Write-Host "DLL instalada al día ($($b.Length) bytes)." -ForegroundColor Green
    } else {
        Write-Warning "La DLL instalada no coincide con la compilada ($($b.Length) vs $($a.Length) bytes)."
    }
}

$log = Join-Path $env:ProgramData 'Camzu\run\vcam-source.log'
Write-Host "Diagnóstico del media source: $log"
Write-Host ''
Write-Host 'Siguiente paso: abre Camzu y después la app de vídeo (OBS, Discord, Cámara).' -ForegroundColor Cyan
try { Stop-Transcript | Out-Null } catch { }
