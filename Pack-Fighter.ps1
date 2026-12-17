param([Parameter(Mandatory)][string]$TrioMember,[switch]$WithInstalledMods)
$ErrorActionPreference='Stop'
Set-Location $PSScriptRoot
if((Get-Item .).PSDrive.Name -ne 'F'){throw 'Run under F:'}
if($env:JBM_GAME_TOC){throw 'Clear JBM_GAME_TOC for both storefront checks'}
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$PWD/.work/home"
$exe="$PWD/Reader/bin/Release/net10.0/JbmArmour.exe"
$rt="$PWD/Tools/retoc/retoc.exe"
if((Get-FileHash -LiteralPath $rt).Hash -ne 'A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7'){throw 'Unexpected retoc version'}
$TrioMember=(Resolve-Path -LiteralPath $TrioMember).Path
$id=[guid]::NewGuid().ToString('N')
$job="$PWD/.work/Fighter/$id"
$mod="$job/stage/JACFighter"
$toc="$mod/paks/JACFighter/JACFighter_P.utoc"
Write-Output $job
& $exe $TrioMember --fighter $id
if($LASTEXITCODE){throw 'Writer failed'}
New-Item -ItemType Directory -Path (Split-Path $toc) | Out-Null
& $rt to-zen --version UE5_6 "$job/tree" $toc
if($LASTEXITCODE){throw 'IoStore conversion failed'}
& $rt verify $toc
if($LASTEXITCODE){throw 'IoStore integrity failed'}
$moduleId='JACFighter'
$assets=New-Item -ItemType Directory -Path "$mod/assets"
Copy-Item -LiteralPath "$PWD/license-jonesing4space.txt" -Destination $mod
[ordered]@{
    format=1;id=$moduleId;name='Fighter Torso (JAC)';version='0.1.0-private';author='Jonesing4Space'
    requires=@('TikoOSRS_FighterTorso')
    description='Private conversion test. Original Fighter Torso and Barrows gloves by Tiko Developments. Keep the original installed. Do not distribute.'
} | ConvertTo-Json | Set-Content "$mod/mod.json" -Encoding utf8NoBOM
$itemPath='/Game/RuneSchema/JACFighter/Items/jac_fighter_torso.jac_fighter_torso'
function Get-FighterWearable([string]$Body){
    $name="WEMD_JACFighter_$Body"
    "/Game/JBM/Items/JACFighter/v1/$name.$name"
}
@{
    $itemPath=[ordered]@{
        '$Clone'='/ScornedWilderness/Gameplay/Character/Player/Equipment/Body/ITEM_Armour_T8_Body_Rune.ITEM_Armour_T8_Body_Rune'
        PersistenceID='ptmSWdl3TZSBzYwXU34AVA'
        InternalName='jac_fighter_torso'
        Icon='/Game/Mods/TikoOSRS/Icons/T_Icon_TikoOSRS_FighterTorso.T_Icon_TikoOSRS_FighterTorso'
        Name='Fighter Torso (JAC)'
        FlavourText='Private armour fit test.'
        MaleMeshData=Get-FighterWearable Male
        FemaleMeshData=Get-FighterWearable Female
        '$WearableBridge'=$true
        WearableEquipmentDataTableRowHandle=@{
            DataTable='/Game/Gameplay/Character/Player/Equipment/DT_WearableEquipment.DT_WearableEquipment'
            RowName='T08_Armour_Body_Heavy'
        }
    }
} | ConvertTo-Json -Depth 6 | Set-Content "$assets/10-items.jsonc" -Encoding utf8NoBOM
& ./Tools/Test-ManagedPackageOwnership.ps1 -ModRoot $mod -Output "$job/ownership.json"
foreach($platform in 'Steam','GamePass'){
 foreach($jbm in $false,$true){
  if($jbm -and !$WithInstalledMods){continue}
  $flags=@()
  if($platform -eq 'GamePass'){$flags+='--gamepass'}
  if($jbm){$flags+='--with-jbm'}
  Write-Output "Checking $platform JBM=$jbm"
  & $exe $TrioMember --audit-fighter $id @flags
  if($LASTEXITCODE){throw 'Failed packed Fighter readback'}
 }
}
$mod="$job/stage/JACFighter"
$notice=(Get-FileHash -LiteralPath ./license-jonesing4space.txt).Hash
if((Get-FileHash -LiteralPath "$mod/license-jonesing4space.txt").Hash -ne $notice){throw 'License mismatch'}
$settings=Get-Content "$mod/mod.json" -Raw | ConvertFrom-Json
$entries=Get-Content "$assets/10-items.jsonc" -Raw | ConvertFrom-Json -AsHashtable
$item=$entries[$itemPath]
if($settings.id -cne $moduleId -or $settings.requires.Count -ne 1 -or $settings.requires[0] -cne 'TikoOSRS_FighterTorso' -or
   $entries.Count -ne 1 -or $item.InternalName -cne 'jac_fighter_torso' -or !$item.'$WearableBridge' -or
   $item.FemaleMeshData -cne (Get-FighterWearable Female) -or $item.MaleMeshData -cne (Get-FighterWearable Male)){throw 'Invalid Fighter item'}
$rows=@(foreach($file in Get-ChildItem -LiteralPath $mod -File -Recurse |Sort-Object FullName){
    [ordered]@{Path=[IO.Path]::GetRelativePath($mod,$file.FullName).Replace('\','/');Bytes=$file.Length;SHA256=(Get-FileHash -LiteralPath $file.FullName).Hash}
})
if($rows.Count -ne 6){throw 'Unexpected runtime files'}
$zipPath="$job/JACFighter-0.1.0-private.zip"
$zip=[IO.Compression.ZipFile]::Open($zipPath,'Create')
try{
    foreach($r in $rows){
        $entry="RuneSchema/mods/JACFighter/"+$r.Path
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$mod/$($r.Path)",$entry,[IO.Compression.CompressionLevel]::Fastest)|Out-Null
    }
}finally{$zip.Dispose()}
$zip=[IO.Compression.ZipFile]::OpenRead($zipPath)
try{
    if($zip.Entries.Count -ne $rows.Count){throw 'Unexpected archive entries'}
    foreach($r in $rows){
        $e=$zip.GetEntry("RuneSchema/mods/JACFighter/"+$r.Path)
        if(!$e -or $e.Length -ne $r.Bytes){throw 'Archive incomplete'}
        $s=$e.Open()
        try{if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s)) -ne $r.SHA256){throw 'Archive readback failed'}}finally{$s.Dispose()}
    }
}finally{$zip.Dispose()}
$unit=[ordered]@{
    Id=$settings.id;Version=$settings.version;Preview=$true
    Paths=[ordered]@{Steam='Steam/Binaries/Win64/ue4ss/Mods/RuneSchema/mods/JACFighter';GamePass='Game Pass/Binaries/WinGDK/ue4ss/Mods/RuneSchema/mods/JACFighter'}
    Files=$rows;Verification='Offline only. 4 packages. Tool readback with both storefronts and optional JBM if selected. No in-game acceptance.'
}
[ordered]@{SchemaVersion=1;RuntimeUnits=@($unit);ZipSHA256=(Get-FileHash -LiteralPath $zipPath).Hash;SourceMemberSHA256=(Get-FileHash -LiteralPath $TrioMember).Hash} | ConvertTo-Json -Depth 10 | Set-Content "$job/manifest.json" -Encoding utf8NoBOM
Write-Warning 'JACFighter requires the original TikoOSRS_FighterTorso folder alongside it. Installing the ZIP alone leaves the torso and gloves without their materials. See Test-Fighter.md.'
Get-FileHash -LiteralPath $zipPath |Format-List
