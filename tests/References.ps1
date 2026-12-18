param([Parameter(Mandatory)][string]$ZipPath,[Parameter(Mandatory)][string]$Runtime)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if($root -notmatch '^[FD]:' -or $Runtime -notmatch '^[FD]:'){throw 'Use local D: or F: paths.'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:DOTNET_ROOT_X64=$env:DOTNET_ROOT="$Runtime/dotnet"
$env:DOTNET_MULTILEVEL_LOOKUP='0'
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
$reader="$Runtime/Reader/bin/Release/net10.0/JbmArmour.exe"
$references=Get-Content -LiteralPath "$Runtime/private/armour-index.json" -Raw|ConvertFrom-Json
if(!$references.Count -or !$references.Where({$_.path -like '*/SK_F_MED_BODY_IronArmour_01'})){throw 'Missing Iron Armour reference'}
# Same permitted test assets in a module without a writer profile. Never install the fixture.
$fixture="$root/.work/portable/inspection-fixture.zip"
$inputZip=[IO.Compression.ZipFile]::OpenRead($ZipPath)
try{
    $file=[IO.File]::Create($fixture)
    $zip=[IO.Compression.ZipArchive]::new($file,'Create')
    try{
        foreach($entry in $inputZip.Entries.Where({$_.FullName.StartsWith('RuneSchema/mods/TikoOSRS_Bandos/')})){
            $name=$entry.FullName.Replace('TikoOSRS_Bandos','InspectionFixture')
            $dest=$zip.CreateEntry($name,'NoCompression').Open()
            $src=$entry.Open()
            try{$src.CopyTo($dest)}finally{$src.Dispose();$dest.Dispose()}
        }
    }finally{$zip.Dispose();$file.Dispose()}
}finally{$inputZip.Dispose()}
foreach($flag in 'Steam','GamePass'){
    $flags=@()
    if($flag -eq 'GamePass'){$flags+='--gamepass'}
    $scan=& $reader --scan-zip $fixture @flags|ConvertFrom-Json
    if($LASTEXITCODE -or $scan.wearables -ne 2 -or $scan.eligible -ne 2 -or !$scan.automatic -or !$scan.supported){throw 'Expected automatic matching'}
    $meshes=@($scan.details.PSObject.Properties.Value)
    if($meshes.Count -ne 4){throw "Expected four inspected meshes. $($scan.warning)"}
    foreach($mesh in $meshes){
        $ref=$mesh.reference
        if($ref.evidence -notin 'Shared skeleton','Shared rig · body fit' -or $mesh.mesh -notlike '/Game/Mods/*Bandos*'){throw "Unexpected source or reference for $($mesh.mesh) $($mesh.error)"}
        if($mesh.mesh -like '*_BODY_*'){
            if($ref.path -notlike '*/IronArmour_01/SK_*_BODY_IronArmour_01' -or $ref.morphs -le 0){throw 'Expected an Iron Armour torso candidate'}
        }elseif($ref.path -or $ref.candidates -lt 2 -or !($ref.matches -like '*/IronArmour_01/SK_*_LEGS_IronArmour_01')){
            throw 'Ambiguous leg skeleton must not select a donor'
        }
    }
    "PASS $flag, $($references.Count) JBM references, four source meshes, automatic rig fitting."
}
