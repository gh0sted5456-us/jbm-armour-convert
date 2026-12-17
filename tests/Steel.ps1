param([Parameter(Mandatory)][string]$TrioMember,[switch]$GamePass)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$exe = Join-Path $root 'Reader/bin/Release/net10.0/JbmArmour.exe'
$flags = @()
if($GamePass){$flags += '--gamepass'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$bad=New-Item -ItemType Directory -Path "$root/.work/tmp/$([guid]::NewGuid().ToString('N'))"
Set-Content -LiteralPath "$bad/Partial.pak" -Value 'incomplete'
$problem = & $exe "$bad/Partial.pak" 2>&1
if ($LASTEXITCODE -eq 0 -or "$problem" -notmatch 'Missing Partial.utoc') {throw "Invalid companion result $problem"}
$lines = & $exe $TrioMember '--steel' @flags
$lines | Write-Output
if ($LASTEXITCODE) {throw 'Reader failed'}
$out = $lines[0]
$inv = Get-Content "$out/inventory.json" -Raw | ConvertFrom-Json
$proof = Get-Content "$out/proof.json" -Raw | ConvertFrom-Json
$steel = @($inv.rows | Where-Object status -eq 'Steel candidate')
if ($inv.rows.Count -ne 76 -or $inv.errors.Count -or $steel.Count -ne 1 -or $steel[0].slots.Count -ne 7 -or
    $steel[0].sections[0].triangles -ne 151625 -or $steel[0].sections[0].NumVertices -ne 83215) {throw 'Bad inventory'}
if (!$proof.geometryPassed -or $proof.poses.Count -ne 63 -or $proof.targets.Count -ne 59 -or
    $proof.artifact.sha256 -ne (Get-FileHash "$out/Steel.jbmproof").Hash -or
    $proof.targets -notcontains 'JBM_F_BreastVolume' -or $proof.gameTested -or $proof.cooked) {throw 'Bad offline proof'}
Write-Output 'PASS - incomplete trio rejected, 76 pieces scanned, Steel proof round-tripped, 63 offline checks passed.'
