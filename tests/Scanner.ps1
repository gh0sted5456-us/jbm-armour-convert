# Local scanner fixtures. Uses the verified game files without launching the game.
param([switch]$WithGame)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
$exe="$root/Reader/bin/Release/net10.0/JbmArmour.exe"
$base="$root/.work/tmp/scan-$([guid]::NewGuid().ToString('N'))"
$mod="$base/Sample"
$null=[IO.Directory]::CreateDirectory("$mod/assets")
Set-Content -LiteralPath "$mod/mod.json" -Value '{"id":"Sample"}'
Set-Content -LiteralPath "$mod/assets/list.jsonc" -Value @(
    '// non-Tiko armour fixture'
    '{"slot":{"Name":"Test top","FemaleMeshData":"demo","WearableEquipmentDataTableRowHandle":{"RowName":"T08_Armour_Body_Heavy"}},'
    '"hat":{"Name":"Hat","MaleMeshData":"male","WearableEquipmentDataTableRowHandle":{"RowName":"T08_Armour_Head_Heavy"}},'
    '"other":{"Name":"Food"},}'
)
Set-Content -LiteralPath "$mod/assets/broken.json" -Value '{'
[IO.Compression.ZipFile]::CreateFromDirectory($mod,"$base/sample.zip",[IO.Compression.CompressionLevel]::Fastest,$true)
foreach($inputPath in $mod,"$base/sample.zip"){
    $scan=& $exe --scan-zip $inputPath|ConvertFrom-Json
    if($LASTEXITCODE -or $scan.supported -or $scan.eligible -or $scan.malformed -ne 1 -or $scan.wearables -ne 2 -or $scan.items.slot -notcontains 'Head' -or $scan.items.slot -notcontains 'Torso'){throw 'Unexpected inventory'}
}
$iron='/Game/Gameplay/Character/Player/Equipment/Body/ITEM_Armour_T4_Body_Iron.ITEM_Armour_T4_Body_Iron'
$body='/Game/Gameplay/Character/Player/Equipment/Body/ITEM_Armour_Body_Iron_MeshData_Female.ITEM_Armour_Body_Iron_MeshData_Female'
$legs='/Game/Gameplay/Character/Player/Equipment/Legs/ITEM_Armour_Legs_Iron_MeshData_Male.ITEM_Armour_Legs_Iron_MeshData_Male'
@{
    misleading=@{Name='Crown';Slot='ELoadoutSlotStrategy::Legs';FemaleMeshData='Head';WearableEquipmentDataTableRowHandle=@{RowName='T08_Armour_Head_Heavy'}}
    fromGame=@{Name='Graves';'$Clone'=$iron;FemaleMeshData='xyz';WearableEquipmentDataTableRowHandle=@{RowName='Cape_Attack'}}
    direct=@{FemaleMeshData=$body}
    mixed=@{FemaleMeshData=$body;MaleMeshData=$legs}
    conflict=@{Slot='Head';'$Clone'=$iron;FemaleMeshData='xyz'}
    unknown=@{Name='Body';FemaleMeshData='SK_F_MED_BODY';Slot='BadValue'}
}|ConvertTo-Json -Depth 6|Set-Content "$mod/assets/routing.json"
function Read-Fixture {
    $inventory=& $exe --scan-zip $mod |ConvertFrom-Json
    if($LASTEXITCODE -or $inventory.supported -or $inventory.eligible -or $inventory.wearables -ne 8){throw 'Unsafe inventory'}
    $byId=@{}
    foreach($row in $inventory.items){$byId[$row.id]=$row}
    if($byId.slot.slotSource -ne 'Row hint' -or $byId.misleading.slot -ne 'Legs' -or $byId.unknown.slot -ne 'Other'){throw 'Slot precedence failed'}
    return $inventory,$byId
}
if($WithGame){
    $inventory,$byId=Read-Fixture
    if($inventory.warning -or $byId.fromGame.slot -ne 'Torso' -or $byId.fromGame.slotSource -ne 'Game item' -or
       $byId.conflict.reason -ne 'Slot conflict' -or $byId.mixed.reason -ne 'Slot conflict' -or
       $byId.direct.slot -ne 'Torso' -or !$inventory.details.$body.skeleton){
        throw "Game slot or reference check failed: $($inventory.warning) $($byId|ConvertTo-Json -Depth 3 -Compress)"
    }
}
$lastToc=$env:JBM_GAME_TOC
try{
    $env:JBM_GAME_TOC="$base/missing.utoc"
    $inventory,$byId=Read-Fixture
    if(!$inventory.warning -or $byId.fromGame.slotSource -ne 'Row hint'){throw 'Missing game data did not degrade safely'}
}finally{$env:JBM_GAME_TOC=$lastToc}
$previous=$env:JAC_SOURCE_URL
try{
    foreach($url in 'https://www.nexusmods.com/games/runescapedragonwilds/mods/993','https://www.curseforge.com/runescape-dragonwilds/mods/sample','https://nexusmods.com/runescapedragonwilds/mods/993?tab=files#test'){
        $env:JAC_SOURCE_URL=$url
        & $exe --notices $mod -|Out-Null
        if($LASTEXITCODE){throw 'Rejected a supported mod link'}
    }
    foreach($url in 'https://nexusmods.com.example.org/mods/12','https://user@nexusmods.com/game/mods/1','file:///test','javascript:alert(0)',("https://www.nexusmods.com/game/mods/12?x=1"+[char]10+"Other")){
        $env:JAC_SOURCE_URL=$url
        $failure=& $exe --notices $mod - 2>&1
        if(!$LASTEXITCODE -or "$failure" -notmatch 'HTTPS'){throw 'Invalid source URL accepted'}
    }
}finally{$env:JAC_SOURCE_URL=$previous}
'PASS - unsupported ZIP and folder inventory, malformed JSON, unrelated items and source link validation.'
