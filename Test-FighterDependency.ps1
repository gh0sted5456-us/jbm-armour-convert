# Read-only install check. With -TikoZip, stage just the missing original module on F:.
param([Parameter(Mandatory)][string]$JacRoot,[string]$TikoZip,[switch]$GamePass,[switch]$WithJbm)
$ErrorActionPreference='Stop'
$root=$PSScriptRoot
if((Get-Item -LiteralPath $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
$exe="$root/Reader/bin/Release/net10.0/JbmArmour.exe"
$jac=(Resolve-Path -LiteralPath $JacRoot).Path
$metadata=Get-Content -LiteralPath "$jac/mod.json" -Raw|ConvertFrom-Json
$id='TikoOSRS_FighterTorso'
if($metadata.id -cne 'JACFighter' -or $metadata.requires -cnotcontains $id){throw 'Expected the JACFighter module with its Tiko dependency.'}
$target=Join-Path (Split-Path $jac) $id
$source=$target
$trio="paks/$id/$id"
$expected=[ordered]@{
    'mod.json'='C3D6B79A2BCD2252A9D47326C300A8AF659588698AC9DC2D424C98B1F94C4C39'
    'assets/10-items.jsonc'='44F56B098E3C36FC60542F00AC46BBA6FABE1D2623C231506C198B84D0F329B4'
    'recipes/20-recipes.jsonc'='904486A7CD5034146F8528AB6334BF495918E2E72F66588A6C6107DADBA0376E'
    "$trio.pak"='75E7144577253917F6DA7312EF5E585B12FB728226A22B0938323751A6B555CD'
    "$trio.utoc"='B9F5000785F7712B2DCF876FA945EAB70218A59D5FE2B1AE62CFB0E1246E45E8'
    "$trio.ucas"='7B907B769FB01CC6A6130A00FE48164C98A96C48F0A2064A2E0F4500FF39B3B3'
}
if($TikoZip){
    if(Test-Path -LiteralPath $target){throw "Original module already exists at $target. Check it without -TikoZip."}
    $source="$root/.work/FighterDependency/$([guid]::NewGuid().ToString('N'))/$id"
    $zip=[IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $TikoZip).Path)
    try{
        $prefix="RuneSchema/mods/$id/"
        $entries=@($zip.Entries|Where-Object {$_.FullName.StartsWith($prefix) -and $_.Name})
        if($entries.Count -ne $expected.Count){throw 'Unexpected original Fighter Torso file list'}
        foreach($rel in $expected.Keys){
            $entry=$zip.GetEntry($prefix+$rel)
            if(!$entry -or $entry.Length -gt 24MB){throw "Missing or oversized Fighter file $rel"}
            $stream=$entry.Open()
            try{$hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))}
            finally{$stream.Dispose()}
            if($hash -cne $expected[$rel]){throw "Unsupported version of $rel. Expected TikoMods 1.0.0."}
        }
        foreach($rel in $expected.Keys){
            $dest=Join-Path $source $rel
            [IO.Directory]::CreateDirectory((Split-Path $dest))|Out-Null
            [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($prefix+$rel),$dest,$false)
        }
    }finally{$zip.Dispose()}
}
if(!(Test-Path -LiteralPath $source -PathType Container)){
    throw "Missing $id next to JACFighter. Its original materials, textures, masks and icon are required. Supply -TikoZip to stage the matching module locally."
}
foreach($rel in $expected.Keys){
    $file=Join-Path $source $rel
    if(!(Test-Path -LiteralPath $file -PathType Leaf) -or (Get-FileHash -LiteralPath $file).Hash -cne $expected[$rel]){
        throw "Missing or changed original module file $rel"
    }
}
$flags=@()
if($GamePass){$flags+='--gamepass'}
if($WithJbm){$flags+='--with-jbm'}
& $exe "$jac/paks/JACFighter/JACFighter_P.utoc" --check-fighter-materials "$source/$trio.utoc" @flags
if($LASTEXITCODE){throw 'Material readback failed'}
if($TikoZip){
    Write-Output "Verified local source folder $source"
    Write-Output "After closing the game, copy this folder to $target"
    Write-Output 'Game files unchanged. Keep this original third-party module private.'
}else{
    Write-Output 'Verified the original Fighter Torso dependency beside JACFighter.'
}
