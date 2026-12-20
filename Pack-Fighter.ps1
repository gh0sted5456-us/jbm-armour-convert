param([Parameter(Mandatory)][string]$TrioMember,[string]$LicenseTxt,[string]$NoticeFingerprint,[switch]$WithInstalledMods,[switch]$DonorOnly,
      [ValidateSet('AddOn','Standalone','LegacyShader')][string]$Mode='Standalone')
$ErrorActionPreference='Stop'
. "$PSScriptRoot/Notices.ps1"
. "$PSScriptRoot/Platforms.ps1"
Set-Location $PSScriptRoot
if((!$env:JAC_PORTABLE -and (Get-Item .).PSDrive.Name -notin 'F','D')){throw 'Run under F:'}
if($env:JBM_GAME_TOC){throw 'Clear JBM_GAME_TOC for both storefront checks'}
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$PWD/.work/home"
$exe="$PWD/Reader/bin/Release/net10.0/JbmArmour.exe"
$rt="$PWD/Tools/retoc/retoc.exe"
if((Get-FileHash -LiteralPath $rt).Hash -ne 'A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7'){throw 'Unexpected retoc version'}
. "$PSScriptRoot/Fighter-Source.ps1"
if($Mode -eq 'Standalone'){
    if(Test-Path -LiteralPath $TrioMember -PathType Container){
        $TrioMember=Join-Path $TrioMember 'paks/TikoOSRS_FighterTorso/TikoOSRS_FighterTorso.utoc'
    }
    & ./Pack-Batch.ps1 -FighterOnly -ZipPath $TrioMember -Mode MeshOnly -LicenseTxt $LicenseTxt -NoticeFingerprint $NoticeFingerprint -WithInstalledMods:$WithInstalledMods
    return
}
$standalone=$Mode -eq 'LegacyShader'
if($standalone){$Mode='Standalone'}
$moduleId=if($standalone){'JACFighterStandalone'}else{'JACFighter'}
$version='0.4.0-private'
$id=[guid]::NewGuid().ToString('N')
$job="$PWD/.work/Fighter/$id"
$mod="$job/stage/$moduleId"
$toc="$mod/paks/$moduleId/${moduleId}_P.utoc"
$TrioMember=(Resolve-Path -LiteralPath $TrioMember).Path
$NoticeSource=$TrioMember
$original='TikoOSRS_FighterTorso'
if([IO.Path]::GetExtension($TrioMember) -eq '.zip'){
    $src="$PWD/.work/FighterInput/$id/$original"
    Confirm-FighterSource $src $TrioMember
    $TrioMember="$src/paks/$original/$original.utoc"
}elseif(Test-Path -LiteralPath $TrioMember -PathType Container){
    $src=$TrioMember
    Confirm-FighterSource $src
    $TrioMember="$src/paks/$original/$original.utoc"
}elseif($standalone){
    $src=Split-Path (Split-Path (Split-Path $TrioMember))
    if(!(Test-Path -LiteralPath "$src/mod.json")){throw 'Standalone requires the full TikoOSRS_FighterTorso folder or TikoMods ZIP for the original item and recipe.'}
    Confirm-FighterSource $src
}
$modeFlags=@()
if($standalone){$modeFlags+='--standalone'}
Write-Output $job
if($env:JAC_PROGRESS -eq '1' -and $env:JAC_BATCH -ne '1'){[Console]::WriteLine('JAC_PROGRESS=32|Writing morph targets')}
& $exe $TrioMember --fighter $id @modeFlags
if($LASTEXITCODE){throw 'Writer failed'}
Export-FighterMaterials $job $TrioMember $rt $standalone
New-Item -ItemType Directory -Path (Split-Path $toc) | Out-Null
& $rt to-zen --version UE5_6 "$job/tree" $toc
if($LASTEXITCODE){throw 'IoStore conversion failed'}
& $rt verify $toc
if($LASTEXITCODE){throw 'IoStore integrity failed'}
$assets=New-Item -ItemType Directory -Path "$mod/assets"
Copy-Item -LiteralPath "$PWD/license-jonesing4space.txt" -Destination $mod
function Get-FighterWearable([string]$Body){
    $name="WEMD_JACFighter_$Body"
    "/Game/JBM/Items/JACFighter/v1/$name.$name"
}
if($standalone){
    [ordered]@{
        format=1;id=$moduleId;name='Fighter Torso (JAC Standalone)';version=$version
        author='Jonesing4Space, original armour by Tiko Developments'
        requires=@()
        description='Private replacement for TikoOSRS_FighterTorso. Remove the original and JACFighter before use. JBM optional.'
    } | ConvertTo-Json | Set-Content "$mod/mod.json" -Encoding utf8NoBOM
    $originalItems=Get-Content -LiteralPath "$src/assets/10-items.jsonc" -Raw|ConvertFrom-Json -AsHashtable
    $oldPath="/Game/RuneSchema/$original/Items/tikoosrs_fighter_torso.tikoosrs_fighter_torso"
    $itemPath=$oldPath.Replace($original,$moduleId)
    $item=$originalItems[$oldPath]
    $item.Icon=$item.Icon.Replace('/Game/Mods/TikoOSRS/','/Game/JBM/JACFit/v1/')
    $item.MaleMeshData=Get-FighterWearable Male
    $item.FemaleMeshData=Get-FighterWearable Female
    @{$itemPath=$item}|ConvertTo-Json -Depth 12|Set-Content "$assets/10-items.jsonc" -Encoding utf8NoBOM
    $recipe=Get-Content -LiteralPath "$src/recipes/20-recipes.jsonc" -Raw|ConvertFrom-Json -AsHashtable
    $output=$recipe.RECIPE_TikoOSRS_FighterTorso.Properties.ItemsCreated[0]
    if($output.ItemData -cne $oldPath){throw 'Original recipe changed'}
    $output.ItemData=$itemPath
    New-Item -Path "$mod/recipes" -ItemType Directory|Out-Null
    $recipe|ConvertTo-Json -Depth 12|Set-Content "$mod/recipes/20-recipes.jsonc" -Encoding utf8NoBOM
    @(
        'Fighter Torso standalone | local private test'
        'Close Dragonwilds. Keep your original download outside the game.'
        'Remove TikoOSRS_FighterTorso and the JACFighter add-on from RuneSchema/mods if present.'
        'Place the JACFighterStandalone folder directly inside RuneSchema/mods.'
        'Use one version only. Keep UE4SS and RuneSchema enabled. JBM is optional.'
        'Test on a disposable character. Existing save compatibility is unverified.'
        'For rollback, close the game, remove this folder and restore the original module.'
        'Original Fighter Torso, gloves, materials, textures, item and recipe by Tiko Developments.'
        'The Jonesing4Space notice applies only to original conversion work. Do not redistribute.'
    )|Set-Content "$mod/INSTALL.txt" -Encoding utf8NoBOM
}else{
    [ordered]@{
        format=1;id=$moduleId;name='Fighter Torso (JAC)';version=$version;author='Jonesing4Space'
        requires=@('TikoOSRS_FighterTorso')
        description='Private conversion test. Original Fighter Torso and Barrows gloves by Tiko Developments. Keep the original installed. Do not distribute.'
    } | ConvertTo-Json | Set-Content "$mod/mod.json" -Encoding utf8NoBOM
    $itemPath='/Game/RuneSchema/JACFighter/Items/jac_fighter_torso.jac_fighter_torso'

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
}
& ./Tools/Test-ManagedPackageOwnership.ps1 -ModRoot $mod -Output "$job/ownership.json"
if($env:JAC_PROGRESS -eq '1' -and $env:JAC_BATCH -ne '1'){[Console]::WriteLine('JAC_PROGRESS=68|Scanning converted meshes on installed builds')}
foreach($platform in $platforms){
 foreach($jbm in $false,$true){
  if($jbm -and !$WithInstalledMods){continue}
  $flags=@()
  if($platform -eq 'GamePass'){$flags+='--gamepass'}
  if($jbm){$flags+='--with-jbm'}
  Write-Output "Checking $platform JBM=$jbm"
  & $exe $TrioMember --audit-fighter $id @modeFlags @flags
  if($LASTEXITCODE){throw 'Failed packed Fighter readback'}
 }
}
$notice=(Get-FileHash -LiteralPath ./license-jonesing4space.txt).Hash
if((Get-FileHash -LiteralPath "$mod/license-jonesing4space.txt").Hash -ne $notice){throw 'License mismatch'}
$settings=Get-Content "$mod/mod.json" -Raw | ConvertFrom-Json
$entries=Get-Content "$assets/10-items.jsonc" -Raw | ConvertFrom-Json -AsHashtable
$item=$entries[$itemPath]
if($settings.id -cne $moduleId -or $entries.Count -ne 1 -or !$item.'$WearableBridge' -or
   $item.FemaleMeshData -cne (Get-FighterWearable Female) -or $item.MaleMeshData -cne (Get-FighterWearable Male)){throw 'Invalid Fighter item'}
if($standalone){
    Confirm-FighterSource $src
    $saved=Get-Content "$mod/recipes/20-recipes.jsonc" -Raw|ConvertFrom-Json
    if($settings.requires.Count -or $item.InternalName -cne 'tikoosrs_fighter_torso' -or $item.PersistenceID -cne 'n945ZJooRnGm8f-xmoazeQ' -or
        !$item.Icon.StartsWith('/Game/JBM/JACFit/v1/Icons/') -or
        $saved.RECIPE_TikoOSRS_FighterTorso.Properties.ItemsCreated[0].ItemData -cne $itemPath){throw 'Standalone identity or reference mismatch'}
    $zipRoot="$moduleId/"
    $fileCount=8
    $packageCount=17
}else{
    if($settings.requires.Count -ne 1 -or $settings.requires[0] -cne $original -or $item.InternalName -cne 'jac_fighter_torso'){throw 'Invalid add-on dependency'}
    $zipRoot="RuneSchema/mods/$moduleId/"
    $fileCount=6
    $packageCount=7
}
if((Get-Content "$job/ownership.json" -Raw|ConvertFrom-Json).packages.Count -ne $packageCount){throw 'Wrong cooked package count'}
$review=Get-ConversionNotices -SourcePath $NoticeSource -LicenseTxt $LicenseTxt -Stage $mod -Edition $Mode -Expected $NoticeFingerprint
$rows=@(foreach($file in Get-ChildItem -LiteralPath $mod -File -Recurse |Sort-Object FullName){
    [ordered]@{Path=[IO.Path]::GetRelativePath($mod,$file.FullName).Replace('\','/');Bytes=$file.Length;SHA256=(Get-FileHash -LiteralPath $file.FullName).Hash}
})
if($rows.Count -ne ($fileCount + 1 + $review.files.Count)){throw 'Unexpected runtime files'}
if($DonorOnly){return}
$zipPath="$job/$moduleId-$version.zip"
$zip=[IO.Compression.ZipFile]::Open($zipPath,'Create')
try{
    foreach($r in $rows){
        $entry=$zipRoot+$r.Path
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$mod/$($r.Path)",$entry,[IO.Compression.CompressionLevel]::Fastest)|Out-Null
    }
}finally{$zip.Dispose()}
$zip=[IO.Compression.ZipFile]::OpenRead($zipPath)
try{
    if($zip.Entries.Count -ne $rows.Count){throw 'Unexpected archive entries'}
    foreach($r in $rows){
        $e=$zip.GetEntry($zipRoot+$r.Path)
        if(!$e -or $e.Length -ne $r.Bytes){throw 'Archive incomplete'}
        $s=$e.Open()
        try{if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s)) -ne $r.SHA256){throw 'Archive readback failed'}}finally{$s.Dispose()}
    }
}finally{$zip.Dispose()}
$unit=[ordered]@{
    Mode=$Mode;Id=$settings.id;Version=$settings.version;Preview=$true
    Paths=[ordered]@{Steam="Steam/Binaries/Win64/ue4ss/Mods/RuneSchema/mods/$moduleId";GamePass="Game Pass/Binaries/WinGDK/ue4ss/Mods/RuneSchema/mods/$moduleId"}
    Files=$rows;Jiggle=($env:JAC_JIGGLE -ne '0');CheckedPlatforms=$platforms;NoticeFingerprint=$review.fingerprint;Verification="Offline only. $packageCount packages. Tool readback on detected storefronts and optional JBM if selected. No in-game acceptance."
}
[ordered]@{SchemaVersion=1;RuntimeUnits=@($unit);ZipSHA256=(Get-FileHash -LiteralPath $zipPath).Hash;SourceMemberSHA256=(Get-FileHash -LiteralPath $TrioMember).Hash} | ConvertTo-Json -Depth 10 | Set-Content "$job/manifest.json" -Encoding utf8NoBOM
if($standalone){Write-Output 'Remove TikoOSRS_FighterTorso and JACFighter before placing JACFighterStandalone in RuneSchema/mods.'}
else{Write-Warning 'JACFighter requires the original TikoOSRS_FighterTorso folder alongside it. Installing the ZIP alone leaves the torso and gloves without their materials. See Test-Fighter.md.'}
Write-Output "Private conversion complete. Find your ZIP here."
Write-Output $zipPath
