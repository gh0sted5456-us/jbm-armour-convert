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
if($manifest.ZipSHA256 -ne (Get-FileHash -LiteralPath "$Job/JACFighter-0.1.0-private.zip").Hash){throw 'ZIP changed'}
foreach($file in $manifest.RuntimeUnits[0].Files){
    if($file.SHA256 -ne (Get-FileHash -LiteralPath "$Job/stage/JACFighter/$($file.Path)").Hash){throw 'Runtime changed'}
}
foreach($platform in 'Steam','GamePass'){
    foreach($suffix in '','-JBM'){
        $report=Get-Content "$Job/$platform$suffix.json" -Raw|ConvertFrom-Json -AsHashtable
        if($report.reports.Count -ne 2 -or $report.inGameTested -or $report.label -ne "$platform$suffix"){throw 'Incorrect report'}
        foreach($sex in 'Female','Male'){
            $mesh=@($report.reports|Where-Object body -eq $sex)
            if($mesh.Count -ne 1){throw 'Missing body'}
            $mesh=$mesh[0]
            $fit=$mesh.fit
            $n=if($sex -eq 'Female'){64}else{56}
            if(!$mesh.neutralBuffersIdentical -or $mesh.vertices -ne 6641 -or $mesh.triangles -ne 10516 -or
               $mesh.morphs.Count -ne $n -or $mesh.maxErrorCm -ge 0.00018){throw 'Mesh readback regression'}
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
