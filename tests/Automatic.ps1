# Offline regression. Supply the local, permitted collection. Never install a fixture.
param([Parameter(Mandatory)][string]$ZipPath)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$reader="$root/Reader/bin/Release/net10.0/JbmArmour.exe"
$job=[guid]::NewGuid().ToString('N')
$inputZip="$root/.work/tmp/$job.zip"
$orig=[IO.Compression.ZipFile]::OpenRead($ZipPath)
$fixture=[IO.Compression.ZipFile]::Open($inputZip,'Create')
try{
    foreach($entry in $orig.Entries){
        if(!$entry.Name){continue}
        if($entry.FullName.StartsWith('RuneSchema/mods/TikoOSRS_Bandos/')){
            $name='Wrapper/'+$entry.FullName.Replace('TikoOSRS_Bandos','DemoCollection')
        }elseif($entry.FullName -match 'TikoOSRS_HelmOfNeitiznot\.(pak|utoc|ucas)$'){
            $name='Other/Armour with spaces_P.'+$Matches[1]
        }else{continue}
        $dst=$fixture.CreateEntry($name,'Fastest').Open()
        $src=$entry.Open()
        try{$src.CopyTo($dst)}finally{$src.Dispose();$dst.Dispose()}
    }
    $note=$fixture.CreateEntry('Wrapper/RuneSchema/mods/DemoCollection/LICENSE.txt').Open()
    try{$note.Write([Text.Encoding]::UTF8.GetBytes('Regression fixture only'))}finally{$note.Dispose()}
}finally{$fixture.Dispose();$orig.Dispose()}
$scan=& $reader --scan-zip $inputZip|ConvertFrom-Json
$scan.items |Select-Object name,slot,convert,reason|Format-Table
if(!$scan.automatic -or $scan.eligible -ne 4 -or $scan.trios.Count -ne 2 -or $scan.roots.PSObject.Properties.Name){throw 'Expected two items and two individual helmet meshes without a profile'}
$review=& $reader --notices $inputZip -|ConvertFrom-Json
if($review.files.name -notcontains 'Wrapper/RuneSchema/mods/DemoCollection/LICENSE.txt'){throw 'Missing original notice in review'}
$env:JAC_NOTICE_HASH=$review.fingerprint
$env:JAC_MODE='MeshOnly'
$env:JAC_BODY='Vanilla'
$env:JAC_SOURCE_HASH=$scan.sourceHash
$env:JAC_SELECTION=ConvertTo-Json -InputObject @($scan.items.id) -Compress
$env:JAC_RIGID=ConvertTo-Json -InputObject @($scan.items|Where-Object slot -eq Legs|Select-Object -ExpandProperty id) -Compress
$env:JAC_HIDE_HAIR=ConvertTo-Json -InputObject @($scan.items|Where-Object slot -eq Head|Select-Object -First 1 -ExpandProperty id) -Compress
& $reader --auto $inputZip $job
if($LASTEXITCODE){throw 'Automatic conversion failed'}
$work="$root/.work/Batch/$job"
$manifest=Get-Content -LiteralPath "$work/manifest.json" -Raw|ConvertFrom-Json
if($manifest.Meshes -ne 6 -or (Get-FileHash $inputZip).Hash -cne $scan.sourceHash){throw 'Inventory or ZIP changed'}
$pairs=Get-Content -LiteralPath "$work/comparison.json" -Raw|ConvertFrom-Json
if($pairs.Count -ne 6){throw 'Incomplete comparison'}
if(@($pairs.policy|Where-Object hideHair).Count -ne 1 -or @($pairs.policy|Where-Object {$_.hideHair -and $_.slot -ne 'Head'}).Count){throw 'Hair selection leaked across meshes'}
if(!@($pairs.policy.slots|Where-Object bridge).Count){throw 'Missing morph shader repair'}
foreach($p in $pairs){
    $b=$p.original
    $a=$p.converted
    $extra=if($a.mesh -like '*_BODY_*'){3}else{0}
    if($a.mesh -cne $b.mesh -or $a.skeleton -cne $b.skeleton -or !$a.morphs.Count -or $a.bones -ne ($b.bones+$extra) -or ($a.materials -join '|') -cne ($b.materials -join '|')){throw 'Incorrect mesh readback'}
}
function Get-ZipDigest($Entry){
    $stream=$Entry.Open()
    try{[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))}finally{$stream.Dispose()}
}
$out=Get-ChildItem "$work/*.zip"
if((Get-FileHash $out.FullName).Hash -cne $manifest.ZipSHA256){throw 'ZIP hash mismatch'}
$fixture=[IO.Compression.ZipFile]::OpenRead($inputZip)
$zip=[IO.Compression.ZipFile]::OpenRead($out.FullName)
try{
    $rules=@($zip.Entries|Where-Object Name -Like '*.jbmfit')
    if($rules.Count -ne 2){throw 'Missing material and hair rules'}
    foreach($rule in $rules){
        $r=[IO.StreamReader]::new($rule.Open())
        try{$doc=$r.ReadToEnd()|ConvertFrom-Json}finally{$r.Dispose()}
        if($doc.schema -ne 1 -or $doc.tocSha256 -cne (Get-ZipDigest $zip.GetEntry([IO.Path]::ChangeExtension($rule.FullName,'.utoc')))){throw 'Incorrect rule binding'}
    }
    foreach($entry in $fixture.Entries){
        $equal=(Get-ZipDigest $entry) -ceq (Get-ZipDigest $zip.GetEntry($entry.FullName))
        if($equal -eq ($entry.Name -match '\.(utoc|ucas)$')){throw "Unexpected change $($entry.FullName)"}
    }
    foreach($prefix in 'Wrapper/RuneSchema/mods/DemoCollection/','Other/'){
        if((Get-ZipDigest $zip.GetEntry($prefix+'license-jonesing4space.txt')) -cne (Get-FileHash "$root/license-jonesing4space.txt").Hash -or !$zip.GetEntry($prefix+'JBM-CONVERSION.txt')){throw 'Notice omission'}
    }
}finally{$fixture.Dispose();$zip.Dispose()}
$again=& $reader --scan-zip $out.FullName|ConvertFrom-Json
if($LASTEXITCODE -or $again.eligible -or $again.wearables -lt 4){throw 'Already morphed output passed re-conversion'}
"PASS $job. Six meshes, two sets, unchanged source and non-IoStore files, both notices, repeat conversion blocked."
