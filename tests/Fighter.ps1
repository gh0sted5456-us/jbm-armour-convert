param([Parameter(Mandatory)][string]$Job)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$exe=Join-Path $root 'Reader/bin/Release/net10.0/JbmArmour.exe'
$id=[guid]::NewGuid().ToString('N')
$bad=New-Item -ItemType Directory -Path "$root/.work/tmp/$id"
foreach($ext in 'pak','ucas','utoc'){Set-Content -LiteralPath "$bad/Changed.$ext" -Value 'invalid'}
$problem=& $exe "$bad/Changed.utoc" --fighter $id 2>&1
if(!$LASTEXITCODE -or "$problem" -notmatch 'Unsupported Fighter Torso trio' -or (Test-Path "$root/.work/Fighter/$id")){
    throw 'Unverified source reached writer'
}
$manifest=Get-Content "$Job/manifest.json" -Raw|ConvertFrom-Json
$unit=$manifest.RuntimeUnits[0]
$module=$unit.Id
$standalone=$module -ceq 'JACFighterStandalone'
if(!$standalone -and $module -cne 'JACFighter'){throw 'Unknown Fighter edition'}
$zipPath="$Job/$module-$($unit.Version).zip"
if($manifest.ZipSHA256 -ne (Get-FileHash -LiteralPath $zipPath).Hash){throw 'ZIP changed'}
$stage="$Job/stage/$module"
$metadata=Get-Content -LiteralPath "$stage/mod.json" -Raw|ConvertFrom-Json
$items=Get-Content -LiteralPath "$stage/assets/10-items.jsonc" -Raw|ConvertFrom-Json -AsHashtable
$item=$items.Values|Select-Object -First 1
if($items.Count -ne 1 -or $metadata.id -cne $module){throw 'Unexpected registration'}
if($standalone){
    $recipe=Get-Content -LiteralPath "$stage/recipes/20-recipes.jsonc" -Raw|ConvertFrom-Json
    if($metadata.requires.Count -or $item.InternalName -cne 'tikoosrs_fighter_torso' -or
       $item.PersistenceID -cne 'n945ZJooRnGm8f-xmoazeQ' -or !$item.Icon.StartsWith('/Game/JBM/') -or
       $recipe.RECIPE_TikoOSRS_FighterTorso.Properties.ItemsCreated[0].ItemData -cnotin $items.Keys){throw 'Replacement item or recipe changed'}
    $prefix="$module/"
    & $exe "$stage/paks/$module/${module}_P.utoc" --check-fighter-materials --standalone
    if($LASTEXITCODE){throw 'Standalone must resolve without the source mod'}
}else{
    if($metadata.requires.Count -ne 1 -or $metadata.requires[0] -cne 'TikoOSRS_FighterTorso' -or
       $item.InternalName -cne 'jac_fighter_torso' -or (Test-Path "$stage/recipes")){throw 'Add-on must require the original and add a distinct item'}
    $prefix="RuneSchema/mods/$module/"
}
$archive=[IO.Compression.ZipFile]::OpenRead($zipPath)
try{
    if($archive.Entries.Count -ne $unit.Files.Count){throw 'Unexpected ZIP layout'}
    foreach($file in $unit.Files){if(!$archive.GetEntry($prefix+$file.Path)){throw "Missing runtime file $($file.Path)"}}
}finally{$archive.Dispose()}
foreach($file in $manifest.RuntimeUnits[0].Files){
    if($file.SHA256 -ne (Get-FileHash -LiteralPath "$stage/$($file.Path)").Hash){throw 'Runtime changed'}
}
foreach($platform in 'Steam','GamePass'){
    foreach($suffix in '','-JBM'){
        $report=Get-Content "$Job/$platform$suffix.json" -Raw|ConvertFrom-Json -AsHashtable
        if([bool]$report.standalone -ne $standalone -or $report.reports.Count -ne 2 -or $report.inGameTested -or $report.label -ne "$platform$suffix"){throw 'Incorrect report'}
        foreach($sex in 'Female','Male'){
            $mesh=@($report.reports|Where-Object body -eq $sex)
            if($mesh.Count -ne 1){throw 'Missing body'}
            $mesh=$mesh[0]
            $fit=$mesh.fit
            $n=if($sex -eq 'Female'){64}else{56}
            if(!($mesh.neutralGeometryIdentical -or $mesh.neutralBuffersIdentical) -or $mesh.vertices -ne 6641 -or $mesh.triangles -ne 10516 -or
               $mesh.morphs.Count -ne $n -or $mesh.maxErrorCm -ge 0.00018){throw 'Mesh readback regression'}
            if($unit.Version -eq '0.4.0-private' -and (($mesh.motionVertices -gt 0) -ne $unit.Jiggle)){throw 'Motion toggle mismatch'}
            if($unit.Version -in '0.3.0-private','0.3.1-private' -and (!$report.morphUsageField -or ($sex -eq 'Female' -and $mesh.chestVertices -le 0))){throw 'Missing motion support'}
            if($suffix){
                if($fit.singleSliderCrossings.Count -ne $(if($n -eq 64){63}else{56}) -or !$fit.halfChestBicepsHands){throw 'Missing slider checks'}
                if($sex -eq 'Female' -and (!$mesh.morphs.Contains('JBM_F_StandardShape') -or
                    $fit.neutralCrossings.Torso -ge $fit.originalCrossings.Torso)){throw 'Fixed shape regression'}
            }elseif($fit.neutralCrossings.Torso -ne $fit.originalCrossings.Torso -or
                $fit.neutralCrossings.Gloves -ne $fit.originalCrossings.Gloves){throw 'Vanilla baseline changed'}
        }
    }
}
Write-Output 'PASS - rejected wrong trio before output, verified ZIP and stage, both bodies and four mount configurations.'
