# Packages the latest JBM morph data and vanilla Dragonwilds armor morph catalog
# into .work/github-morphs/ with morphs-manifest.json (SHA-256 verified) so JBM can
# publish independent morph updates on GitHub (tag: morphs-latest).
param(
    [string]$Version = 'M480',
    [string]$Notes = 'M429/M438/M465/M470/M478/M480 JBM body morphs (FlatChest V4b + Male true sculpted breasts with 9 JBM breast morphs & 12 per-side cancels + Female GB_Bulge groin clearance) + indexed vanilla Dragonwilds armor morph catalog.'
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$outDir = Join-Path $root '.work/github-morphs'
New-Item -ItemType Directory -Path $outDir -Force | Out-Null

$indexSrc = Join-Path $root '.work/portable/armour-index.json'
if (!(Test-Path -LiteralPath $indexSrc)) {
    $indexSrc = Join-Path $root 'private/armour-index.json'
}
if (!(Test-Path -LiteralPath $indexSrc)) {
    throw 'Missing armour-index.json. Run JbmArmour.exe --index-armour first.'
}

# Build structured vanilla-armor-morphs.json catalog from armour-index.json
$rawIndex = Get-Content -LiteralPath $indexSrc -Raw | ConvertFrom-Json
$armors = @()
foreach ($e in $rawIndex) {
    $fname = ($e.path -split '/')[-1]
    $sex = if ($fname -match '_M_') { 'M' } else { 'F' }
    $slot = if ($fname -match '(?i)HEAD|HELM|HOOD|HAT|CROWN') { 'Head' }
            elseif ($fname -match '(?i)LEGS|LOWER|SKIRT|PANTS|GREAVES|CHAPS') { 'Legs' }
            else { 'Torso' }
    $armors += [ordered]@{
        path     = $e.path
        sex      = $sex
        slot     = $slot
        skeleton = $e.rig
        bones    = if ($e.joints) { $e.joints.Count } else { 0 }
        morphs   = [int]$e.morphs
    }
}
$catalogPath = Join-Path $outDir 'vanilla-armor-morphs.json'
ConvertTo-Json -InputObject ([ordered]@{
    schema    = 1
    version   = $Version
    generated = (Get-Date).ToUniversalTime().ToString('o')
    count     = $armors.Count
    armors    = $armors
}) -Depth 6 | Set-Content -LiteralPath $catalogPath -Encoding utf8NoBOM

$sources = [ordered]@{
    'Female.npz'               = Join-Path $root 'private/Female.npz'
    'Male.npz'                 = Join-Path $root 'private/Male.npz'
    'FemaleUV.bin'             = Join-Path $root 'private/FemaleUV.bin'
    'Motion-v1.bin'            = Join-Path $root 'private/Motion-v1.bin'
    'armour-index.json'        = $indexSrc
    'vanilla-armor-morphs.json'= $catalogPath
}

$files = [ordered]@{}
foreach ($kv in $sources.GetEnumerator()) {
    if (!(Test-Path -LiteralPath $kv.Value)) { throw "Missing required morph asset: $($kv.Value)" }
    $dest = Join-Path $outDir $kv.Key
    if ([IO.Path]::GetFullPath($kv.Value) -ne [IO.Path]::GetFullPath($dest)) {
        Copy-Item -LiteralPath $kv.Value -Destination $dest -Force
    }
    $fi = Get-Item -LiteralPath $dest
    $files[$kv.Key] = [ordered]@{
        sha256 = (Get-FileHash -LiteralPath $dest -Algorithm SHA256).Hash
        size   = $fi.Length
    }
}

$manifest = [ordered]@{
    schema        = 1
    version       = $Version
    published_utc = (Get-Date).ToUniversalTime().ToString('o')
    notes         = $Notes
    files         = $files
}
$manifestPath = Join-Path $outDir 'morphs-manifest.json'
ConvertTo-Json -InputObject $manifest -Depth 6 | Set-Content -LiteralPath $manifestPath -Encoding utf8NoBOM

Write-Host "Packaged GitHub JBM Morph Release ($Version) -> $outDir"
Write-Host "  Files: $($files.Keys -join ', ') ($($armors.Count) vanilla armors indexed)"
Write-Host "Upload all files in $outDir to GitHub Release tag 'morphs-latest'."
