# Start the inventory pipeline GUI on this machine only (http://127.0.0.1).
# Builds the release engine if anything changed, starts `invrep serve` from the
# project root, and opens the browser once the port answers. Ctrl+C stops it.
#
# Usage (from anywhere):
#   powershell -ExecutionPolicy Bypass -File gui\start.ps1               # build, serve, open the browser
#   powershell -ExecutionPolicy Bypass -File gui\start.ps1 -Port 8780    # another port
#   powershell -ExecutionPolicy Bypass -File gui\start.ps1 -Dev          # serve gui\ from disk: edit, then reload
#   powershell -ExecutionPolicy Bypass -File gui\start.ps1 -NoBrowser    # do not open a browser
param(
    [string]$Root = (Resolve-Path "$PSScriptRoot\..").Path,
    [ValidateRange(1, 65535)][int]$Port = 8770,
    [switch]$Dev,
    [switch]$NoBrowser
)
$ErrorActionPreference = 'Stop'
$engine = Join-Path $Root 'engine'
$exe = Join-Path $engine 'target\release\invrep.exe'
$url = "http://127.0.0.1:$Port/"

function Test-Port([int]$port) {
    $client = [System.Net.Sockets.TcpClient]::new()
    try { $client.ConnectAsync('127.0.0.1', $port).Wait(200) -and $client.Connected }
    catch { $false }
    finally { $client.Dispose() }
}

if (Get-Command cargo -ErrorAction SilentlyContinue) {
    Write-Host 'Building the engine (release; instant when nothing changed)...'
    Push-Location $engine
    try {
        $ErrorActionPreference = 'Continue'   # cargo reports progress on stderr
        cargo build --release --quiet
        $built = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = 'Stop'
        Pop-Location
    }
    if ($built -ne 0) { Write-Host 'Build failed; see the errors above.' -ForegroundColor Red; exit 1 }
} elseif (-not (Test-Path $exe)) {
    Write-Host "No Rust toolchain and no built engine at $exe." -ForegroundColor Red
    Write-Host 'Install Rust (rustup), then run this script again.'
    exit 1
}

if (Test-Port $Port) {
    Write-Host "Port $Port is already in use. If the GUI is running, open $url" -ForegroundColor Yellow
    Write-Host 'Otherwise pick another port:  gui\start.ps1 -Port 8780'
    exit 1
}

$serveArgs = @('serve', '--root', $Root, '--port', $Port)
if ($Dev) { $serveArgs += @('--gui', (Join-Path $Root 'gui')) }

$opener = $null
if (-not $NoBrowser) {
    # Opens the page once the server answers; gives up after 20 seconds.
    $opener = Start-Job -ArgumentList $Port, $url -ScriptBlock {
        param($port, $url)
        $deadline = (Get-Date).AddSeconds(20)
        while ((Get-Date) -lt $deadline) {
            $client = [System.Net.Sockets.TcpClient]::new()
            try {
                if ($client.ConnectAsync('127.0.0.1', $port).Wait(200) -and $client.Connected) {
                    Start-Process $url
                    return
                }
            } catch { } finally { $client.Dispose() }
            Start-Sleep -Milliseconds 150
        }
    }
}

Write-Host "Inventory pipeline GUI: $url  (this machine only; Ctrl+C to stop)" -ForegroundColor Cyan
try {
    & $exe @serveArgs
} finally {
    if ($opener) { Remove-Job $opener -Force -ErrorAction SilentlyContinue }
}
