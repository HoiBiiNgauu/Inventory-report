# Live demo of the inventory-report pipeline, for a class or a reviewer.
# Each step runs the real engine, says what it shows, and prints PASS or FAIL.
# Outputs land in reports\demo\. Exit code = number of failed checks.
#
# Usage (from the project root):
#   powershell -ExecutionPolicy Bypass -File demo\run_demo.ps1            # demo + automated tests
#   powershell -ExecutionPolicy Bypass -File demo\run_demo.ps1 -SkipTests # demo only
param(
    [string]$Root = (Resolve-Path "$PSScriptRoot\..").Path,
    [switch]$SkipTests
)
$ErrorActionPreference = 'Continue'
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$engine = Join-Path $Root 'engine'
$exe = Join-Path $engine 'target\release\invrep.exe'
$out = Join-Path $Root 'reports\demo'
New-Item -ItemType Directory -Force -Path $out | Out-Null
$script:checks = 0
$script:fails = 0

function Show-Step([string]$title) { Write-Host ''; Write-Host "== $title" -ForegroundColor Cyan }
function Show-Info([string]$text) { Write-Host "        $text" }
function Test-Check([string]$label, [bool]$ok) {
    $script:checks++
    if ($ok) { Write-Host "  PASS  $label" -ForegroundColor Green }
    else { $script:fails++; Write-Host "  FAIL  $label" -ForegroundColor Red }
}
function Invoke-Engine {
    # Native stderr arrives as ErrorRecords under 2>&1; split it from stdout.
    $all = & $exe @args 2>&1
    $code = $LASTEXITCODE
    $err = $all | Where-Object { $_ -is [System.Management.Automation.ErrorRecord] } | ForEach-Object { $_.ToString() }
    $std = $all | Where-Object { $_ -isnot [System.Management.Automation.ErrorRecord] }
    [pscustomobject]@{ Code = $code; Out = ($std -join "`n"); Err = ($err -join "`n") }
}
function Save-Text([string]$name, [string]$text) {
    $p = Join-Path $out $name
    [IO.File]::WriteAllText($p, $text + "`n")  # UTF-8, no BOM
    $p
}
function Get-Fact($manifest, [string]$id) { [double]$manifest.facts.$id.value }

# --- build -------------------------------------------------------------------
if (-not (Test-Path $exe)) {
    Write-Host 'Building engine (release)...'
    Push-Location $engine
    cargo build --release 2>&1 | ForEach-Object { Write-Host $_ }
    $code = $LASTEXITCODE
    Pop-Location
    if ($code -ne 0) { Write-Host "cargo build failed (exit $code)" -ForegroundColor Red; exit 1 }
}
$hnSrc = Join-Path $Root 'data\samples\source_hn.csv'
$sgSrc = Join-Path $Root 'data\samples\source_sg.json'
$hnMap = Join-Path $Root 'data\mappings\map_hn.json'
$sgMap = Join-Path $Root 'data\mappings\map_sg.json'
$plan = Join-Path $Root 'data\config\plan.csv'

# --- 1 ----------------------------------------------------------------------
Show-Step 'Step 1. Connect two sources in different formats (course part 2)'
$hn = (Invoke-Engine ingest $hnSrc).Out | ConvertFrom-Json
$sg = (Invoke-Engine ingest $sgSrc).Out | ConvertFrom-Json
Show-Info "Hanoi CSV: $($hn.rows) rows, $($hn.columns.Count) columns. Singapore JSON: $($sg.rows) rows, $($sg.columns.Count) columns."
Test-Check 'both sources load (19 + 9 rows)' ($hn.rows -eq 19 -and $sg.rows -eq 9)

# --- 2 ----------------------------------------------------------------------
Show-Step 'Step 2. Quality profile finds the planted defects'
$p = (Invoke-Engine profile $hnSrc).Out | ConvertFrom-Json
$qtyIn = $p.column_quality | Where-Object { $_.name -eq 'qty_in' }
$qtyOut = $p.column_quality | Where-Object { $_.name -eq 'qty_out' }
Show-Info "duplicate rows: $($p.duplicate_rows); text in qty_in: $($qtyIn.mixed_type); empty qty_out cells: $($qtyOut.null_count)"
Test-Check 'duplicate row found' ($p.duplicate_rows -eq 1)
Test-Check "text value ('pending') in a number column found" ($qtyIn.mixed_type -eq $true)
Test-Check 'empty quantity cell found' ($qtyOut.null_count -eq 1)

# --- 3 ----------------------------------------------------------------------
Show-Step 'Step 3. Normalize to one schema and merge'
$hnJson = Save-Text 'hn.json' (Invoke-Engine normalize $hnSrc --map $hnMap).Out
$sgJson = Save-Text 'sg.json' (Invoke-Engine normalize $sgSrc --map $sgMap).Out
$canon = Save-Text 'canonical.json' (Invoke-Engine merge $hnJson $sgJson --dedup).Out
$rows = Get-Content $canon -Raw | ConvertFrom-Json  # no @(): PS 5.1 would wrap the array once more
$water = $rows | Where-Object { $_.sku -eq 'SKU005' -and $_.warehouse -eq 'SG' -and $_.period -eq '2026-08' }
Show-Info "merged rows: $($rows.Count) (19 + 9 - 1 duplicate)"
Show-Info "SG water, Aug: 25 boxes -> $($water.issued_qty) pcs; 36 per box -> $($water.unit_cost) per pc; '08/2026' -> '$($water.period)'"
Test-Check 'merge keeps 27 rows' ($rows.Count -eq 27)
Test-Check 'box unit converted to pieces' ([double]$water.issued_qty -eq 300 -and [double]$water.unit_cost -eq 3)

# --- 4 ----------------------------------------------------------------------
Show-Step 'Step 4. Facts manifest: every number, with its formula (course part 3)'
$factsPath = Save-Text 'facts.json' (Invoke-Engine facts $canon --plan $plan).Out
$m = Get-Content $factsPath -Raw | ConvertFrom-Json
$golden = [ordered]@{
    'kpi.total_inventory_value' = 10098; 'kpi.total_issued_qty' = 4072; 'kpi.total_cogs' = 20998
    'kpi.dead_stock_sku_count' = 1; 'variance.total_delta' = 122; 'pareto.vital_few_count' = 3
}
foreach ($id in $golden.Keys) {
    $f = $m.facts.$id
    Show-Info ('{0,-28} {1,10}   = {2}' -f $id, $f.value, $f.provenance.formula)
    Test-Check "$id matches the hand-checked value $($golden[$id])" ((Get-Fact $m $id) -eq $golden[$id])
}
Show-Info "$($m.count) facts in the manifest."

# --- 5 ----------------------------------------------------------------------
Show-Step 'Step 5. Anti-hallucination gate (course parts 1 and 4)'
$clean = Save-Text 'draft_clean.md' @'
Inventory value {{kpi.total_inventory_value}} across {{kpi.sku_count}} SKUs.
Issued {{kpi.total_issued_qty}} units, {{variance.total_delta}} above plan ({{variance.total_delta_pct}}%).
'@
$fake = Save-Text 'draft_fabricated.md' @'
Inventory value {{kpi.total_inventory_value}}, growth {{kpi.fabricated_growth}}.
'@
$v1 = Invoke-Engine verify --facts $factsPath --report $clean
Test-Check 'clean draft passes verify (exit 0)' ($v1.Code -eq 0)
$v2 = Invoke-Engine verify --facts $factsPath --report $fake
$unknown = ($v2.Out | ConvertFrom-Json).unknown_citations -join ', '
Show-Info "fabricated draft: exit $($v2.Code), unknown citation: $unknown"
Test-Check 'invented figure is blocked (exit 2)' ($v2.Code -eq 2)
$final = Invoke-Engine render --facts $factsPath --report $clean
[void](Save-Text 'final_clean.md' $final.Out)
Show-Info "rendered: $(($final.Out -split "`n")[0])"
Test-Check 'render fills every citation' (-not $final.Out.Contains('{{'))

# --- 6 ----------------------------------------------------------------------
Show-Step 'Step 6. Reproducibility'
$again = Save-Text 'facts_rerun.json' (Invoke-Engine facts $canon --plan $plan).Out
Test-Check 'second run gives byte-identical facts' ((Get-FileHash $factsPath).Hash -eq (Get-FileHash $again).Hash)

# --- 7 ----------------------------------------------------------------------
Show-Step 'Step 7. What the engine does NOT catch yet (known gaps, shown live)'
$messy = Save-Text 'messy.csv' @'
month,sku,name,cat,wh,qty_open,qty_in,qty_out,qty_close,unit,cost
2026-08,SKU201,Green Tea,Beverage,HN,100,50,10,140,pcs,4
2026-08,SKU202,Seaweed,Snack,HN,20,30,12 pcs,38,pcs,7
'@
$messyCanon = Save-Text 'messy_canonical.json' (Invoke-Engine normalize $messy --map $hnMap).Out
$mm = (Invoke-Engine facts $messyCanon).Out | ConvertFrom-Json
Show-Info "SKU202 sold '12 pcs' (text). Facts: issued = $(Get-Fact $mm 'kpi.total_issued_qty'), dead-stock SKUs = $(Get-Fact $mm 'kpi.dead_stock_sku_count')  <- 12 units lost, SKU202 wrongly dead"
$literal = Save-Text 'draft_literal.md' 'Inventory value was {{kpi.total_inventory_value}}, up 37% on last quarter.'
$v3 = Invoke-Engine verify --facts $factsPath --report $literal
Show-Info "A typed-in '37%' (no {{token}}): verify exit $($v3.Code)  <- passes the gate"
Show-Info 'All nine gaps are reproduced in engine\tests\demo.rs, module known_gaps.'

# --- 8 ----------------------------------------------------------------------
if (-not $SkipTests) {
    Show-Step 'Step 8. Automated suite: engine\tests\demo.rs (guarantees + known_gaps)'
    Push-Location $engine
    $log = cargo test --release --test demo -- --nocapture 2>&1 | ForEach-Object { "$_" }
    $code = $LASTEXITCODE
    Pop-Location
    [void](Save-Text 'test_log.txt' ($log -join "`n"))
    $passed = @($log | Where-Object { $_ -match '^test (guarantees|known_gaps)::\S+ \.\.\. ok$' })
    $byModule = $passed | Group-Object { ($_ -split '::')[0] -replace '^test ', '' }
    foreach ($g in $byModule) { Show-Info "$($g.Name): $($g.Count) passed" }
    $log | Where-Object { $_ -match '^(test result|scale:)' } | ForEach-Object { Show-Info $_ }
    Test-Check 'cargo test --test demo' ($code -eq 0)
}

Write-Host ''
$color = if ($script:fails -eq 0) { 'Green' } else { 'Red' }
Write-Host "$($script:checks) checks, $($script:fails) failed. Outputs: $out" -ForegroundColor $color
exit $script:fails
