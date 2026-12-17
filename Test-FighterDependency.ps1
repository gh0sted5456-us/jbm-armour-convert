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
if($metadata.id -ceq 'JACFighterStandalone'){
    if($TikoZip -or $metadata.requires.Count){throw 'Standalone must work without the original.'}
    foreach($conflict in @($id,'JACFighter')){
        if(Test-Path -LiteralPath (Join-Path (Split-Path $jac) $conflict)){throw "Remove $conflict before using Standalone."}
    }
    $flags=@('--standalone')
    if($GamePass){$flags+='--gamepass'}
    if($WithJbm){$flags+='--with-jbm'}
    & $exe "$jac/paks/JACFighterStandalone/JACFighterStandalone_P.utoc" --check-fighter-materials @flags
    if($LASTEXITCODE){throw 'Standalone material readback failed'}
    return
}
if($metadata.id -cne 'JACFighter' -or $metadata.requires -cnotcontains $id){throw 'Expected the JACFighter module with its Tiko dependency.'}
$target=Join-Path (Split-Path $jac) $id
$source=$target
$trio="paks/$id/$id"
if($TikoZip){
    if(Test-Path -LiteralPath $target){throw "Original module already exists at $target. Check it without -TikoZip."}
    $source="$root/.work/FighterDependency/$([guid]::NewGuid().ToString('N'))/$id"
}
. "$root/Fighter-Source.ps1"
Confirm-FighterSource $source $TikoZip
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
