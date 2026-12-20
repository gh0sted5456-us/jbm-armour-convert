# Private Windows prototype. Paths come from the native file picker or drag-and-drop.
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
Set-Location -LiteralPath $root
$inputFile=$env:JAC_INPUT
$body=$env:JAC_BODY
$mode=$env:JAC_MODE
if(!$env:JAC_PORTABLE -and (Get-Item -LiteralPath $root).PSDrive.Name -notin 'F','D'){throw 'Use a development checkout on F: or D:.'}
if($body -ceq 'Vanilla' -and $mode -ceq 'Standalone'){$mode='MeshOnly'}
if($body -cne 'Vanilla' -or $mode -cne 'MeshOnly'){throw 'This source cannot produce a full replacement ZIP.'}
$exe=Join-Path $root 'Reader/bin/Release/net10.0/JbmArmour.exe'
if(!(Test-Path -LiteralPath $exe)){throw 'Reader missing. Run Build.ps1 first.'}
$ErrorView='ConciseView'
function Find-OutputJob($Lines,[string]$Category){
    $parent=[IO.Path]::GetFullPath("$root/.work/$Category")
    foreach($line in $Lines){
        if("$line" -match '^[A-Za-z]:[\\/].*[\\/][0-9a-f]{32}$'){
            $folder=[IO.Path]::GetFullPath("$line")
            if([IO.Path]::GetDirectoryName($folder) -eq $parent){return $folder}
        }
    }
    throw 'The converter returned no output directory.'
}
$notices=@{LicenseTxt=$env:JAC_LICENSE;NoticeFingerprint=$env:JAC_NOTICE_HASH}
if($env:JAC_NOTICE_HASH -and $env:JAC_NOTICE_HASH -cnotmatch '^[A-F0-9]{64}$'){throw 'Review the mod notices before conversion.'}
try {
    $env:JAC_PROGRESS='1'
    [Console]::WriteLine('JAC_PROGRESS=3|Checking input and selection')
    if($env:JAC_AUTOFIT -eq '1'){
        if($body -cne 'Vanilla' -or $mode -cne 'MeshOnly'){throw 'Use Standalone with automatic fitting.'}
        $env:JAC_MODE='MeshOnly'
        $id=[guid]::NewGuid().ToString('N')
        $job="$root/.work/Batch/$id"
        & $exe --auto $inputFile $id
        if($LASTEXITCODE){throw 'Automatic fit failed. Check the selected rigs and original ZIP.'}
    }elseif($body -ceq 'Vanilla' -and $env:JAC_BATCH -eq '1'){
        $ids=ConvertFrom-Json -InputObject $env:JAC_SELECTION -NoEnumerate
        if($ids -isnot [array] -or !$ids.Count){throw 'Select at least one armour item.'}
        $rigid=ConvertFrom-Json -InputObject $env:JAC_RIGID -NoEnumerate
        if($rigid -isnot [array]){throw 'Invalid jiggle selection.'}
        $hidden=@()
        if($env:JAC_HIDE_HAIR){$hidden=ConvertFrom-Json -InputObject $env:JAC_HIDE_HAIR -NoEnumerate}
        if($hidden -isnot [array]){throw 'Invalid hair selection.'}
        $lines=& ./Pack-Batch.ps1 -HideHairIds $hidden -SelectedIds $ids -RigidIds $rigid -ZipPath $inputFile -Mode $mode @notices -WarningAction Continue
        $job=Find-OutputJob $lines Batch
    }elseif($body -ceq 'Vanilla' -and $mode -ceq 'MeshOnly'){
        $lines=& ./Pack-Batch.ps1 -FighterOnly -ZipPath $inputFile -Mode MeshOnly @notices
        $job=Find-OutputJob $lines Batch
    }elseif($body -ceq 'Vanilla'){
        [Console]::WriteLine('JAC_PROGRESS=15|Reading Fighter Torso')
        $lines=& ./Pack-Fighter.ps1 -TrioMember $inputFile -Mode $mode @notices -WarningAction Continue
        $job=Find-OutputJob $lines Fighter
    }elseif($body -ceq 'RBBB' -and $mode -ceq 'Standalone'){
        [Console]::WriteLine('JAC_PROGRESS=12|Fitting Steel Armour')
        . "$root/Platforms.ps1"
        $flags=@()
        if($platforms[0] -eq 'GamePass'){$flags+='--gamepass'}
        $proofLines=& $exe $inputFile --steel @flags
        if($LASTEXITCODE){throw 'Steel mesh checks failed. Use the original RBBB 3 container.'}
        $proofJob=Find-OutputJob $proofLines $platforms[0]
        $lines=& ./Pack-Steel.ps1 -Proof "$proofJob/Steel.jbmproof" -NoticeSource $inputFile @notices
        $job=Find-OutputJob $lines Steel
    }else{throw 'RBBB Steel currently supports Standalone only.'}
    [Console]::WriteLine('JAC_PROGRESS=96|Checking the final ZIP and mesh report')
    $pairs=Get-Content -LiteralPath "$job/comparison.json" -Raw|ConvertFrom-Json
    if(!$pairs){throw 'Missing comparison data.'}
    if($body -ceq 'RBBB'){
        $before=Get-Content -LiteralPath "$proofJob/source-mesh.json" -Raw|ConvertFrom-Json
        $female=@($pairs|Where-Object sex -ceq 'Female')
        if(!$before.mesh -or $female.Count -ne 1){throw 'Steel comparison incomplete.'}
        $female[0]|Add-Member -NotePropertyName original -NotePropertyValue $before
        ConvertTo-Json -InputObject $pairs -Depth 12|Set-Content "$job/comparison.json" -Encoding utf8NoBOM
    }
    $manifest=Get-Content -LiteralPath "$job/manifest.json" -Raw|ConvertFrom-Json
    $files=@(Get-ChildItem -LiteralPath $job -File -Filter '*.zip')
    if($files.Count -ne 1 -or (Get-FileHash -LiteralPath $files[0].FullName).Hash -cne $manifest.ZipSHA256){throw 'Output verification failed.'}
    Write-Output "JAC_OUTPUT=$($files[0].FullName)"
}catch{
    [Console]::Error.WriteLine("JAC_ERROR=$($_.Exception.Message)")
    exit 1
}
