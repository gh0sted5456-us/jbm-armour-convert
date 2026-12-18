# Local scanner fixtures. Does not load the game or contact a website.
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
