# Runs the sample pipeline end-to-end (Windows PowerShell).
# Adapt the $sources / $maps arrays to point at your own files.
#
# Usage (from the project root):
#   .\skill\inventory-report\scripts\run_pipeline.ps1
param(
    [string]$Root = (Resolve-Path "$PSScriptRoot\..\..\..").Path
)
$ErrorActionPreference = "Stop"
$engine = Join-Path $Root "engine"
$exe = Join-Path $engine "target\release\invrep.exe"
$reports = Join-Path $Root "reports"
New-Item -ItemType Directory -Force -Path $reports | Out-Null

if (-not (Test-Path $exe)) {
    Write-Host "Building engine (release)..."
    Push-Location $engine
    # cargo writes progress to stderr; merge streams so PS 5.1 does not treat it
    # as a terminating error, then check the real exit code.
    $prev = $ErrorActionPreference; $ErrorActionPreference = 'Continue'
    cargo build --release 2>&1 | ForEach-Object { Write-Host $_ }
    $code = $LASTEXITCODE
    $ErrorActionPreference = $prev
    Pop-Location
    if ($code -ne 0) { throw "cargo build failed (exit $code)" }
}

# (source file, mapping file, output name)
$jobs = @(
    @("data\samples\source_hn.csv", "data\mappings\map_hn.json", "hn.json"),
    @("data\samples\source_sg.json", "data\mappings\map_sg.json", "sg.json")
)
$normFiles = @()
foreach ($j in $jobs) {
    $src = Join-Path $Root $j[0]; $map = Join-Path $Root $j[1]
    $out = Join-Path $reports $j[2]
    Write-Host "normalize $($j[0])"
    & $exe normalize $src --map $map | Out-File -Encoding utf8 $out
    $normFiles += $out
}

$canon = Join-Path $reports "canonical.json"
Write-Host "merge (dedup)"
& $exe merge @normFiles --dedup | Out-File -Encoding utf8 $canon

$facts = Join-Path $reports "facts.json"
$plan = Join-Path $Root "data\config\plan.csv"
Write-Host "facts (+plan)"
& $exe facts $canon --plan $plan | Out-File -Encoding utf8 $facts

Write-Host "Done. canonical.json and facts.json are in $reports"
