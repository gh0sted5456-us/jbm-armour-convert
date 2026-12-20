# Private regression input supplied locally. No source files are executed or installed.
param([Parameter(Mandatory)][string]$ZipPath,[Parameter(Mandatory)][string]$Job)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -notin 'D','F'){throw 'Run from the development workspace'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$reader="$root/Reader/bin/Release/net10.0/JbmArmour.exe"
$folder=if(Test-Path -LiteralPath "$Job/Output"){"$Job/Output"}else{$Job}
$archive=@(Get-ChildItem -LiteralPath $folder -File -Filter '*.zip')
if($archive.Count -ne 1){throw 'Expected one exported ZIP'}
$file=$archive[0].FullName
$m=Get-Content -LiteralPath "$Job/manifest.json" -Raw|ConvertFrom-Json -AsHashtable
$beforeHash=(Get-FileHash -LiteralPath $ZipPath).Hash
if($beforeHash -cne '02B80477775623F6CB5FFFC561335D9DD80B9E7F95721493BCDDCA6545F3DBCB' -or $m.SourceZipSHA256 -cne $beforeHash -or $m.ZipSHA256 -cne (Get-FileHash -LiteralPath $file).Hash){throw 'Fixture or export hash mismatch'}
$reports=Get-Content -LiteralPath "$Job/comparison.json" -Raw|ConvertFrom-Json
if($reports.Count -ne 18 -or $m.Meshes -ne 18 -or $m.SelectedIds.Count -ne 12){throw 'Incomplete item or mesh selection'}
function Get-HydraDigest($entry){
    $stream=$entry.Open()
    try{[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))}finally{$stream.Dispose()}
}
function Read-HydraText($entry){
    $stream=[IO.StreamReader]::new($entry.Open())
    try{$stream.ReadToEnd()}finally{$stream.Dispose()}
}
$original=[IO.Compression.ZipFile]::OpenRead($ZipPath)
$converted=[IO.Compression.ZipFile]::OpenRead($file)
try{
    $approved=(Get-FileHash "$root/license-jonesing4space.txt").Hash
    $hashes=@{}
    foreach($entry in $converted.Entries){
        $digest=Get-HydraDigest $entry
        if($digest -cne $m.files[$entry.FullName]){throw "Incorrect export digest $($entry.FullName)"}
        $hashes.Add($entry.FullName,$digest)
    }
    $changed=@(foreach($entry in $original.Entries){
        if(!$hashes.ContainsKey($entry.FullName)){throw "Missing $($entry.FullName)"}
        if((Get-HydraDigest $entry) -cne $hashes[$entry.FullName]){$entry.FullName}
    })
    if($changed.Count -ne 8 -or @($changed|Where-Object {$_ -notmatch '/(paks/release/\w+\.u(cas|toc)|docs/OWNED_FILES(\.sha256)?\.txt)$'}).Count){throw "Unexpected changes $changed"}
    $base='RSDragonwilds/Binaries/Win64/ue4ss/Mods/'
    foreach($set in 'Masori','Torva','Virtus'){
        $prefix=$base+"RuneSchema/mods/Hydra$set/"
        if($hashes[$prefix+'license-jonesing4space.txt'] -cne $approved -or !$hashes[$prefix+'JBM-CONVERSION.txt'] -or
            $hashes[$prefix+'Notices/Original/01-README.txt'] -cne $hashes[$base+'HydraMasoriArt/docs/README.txt']){throw "Invalid module notices $set"}
    }
    $list=(Read-HydraText $converted.GetEntry($base+'HydraMasoriArt/docs/OWNED_FILES.txt'))|ConvertFrom-Json
    $sums=(Read-HydraText $converted.GetEntry($base+'HydraMasoriArt/docs/OWNED_FILES.sha256.txt')) -split '\r?\n'|Where-Object {$_}
    $runtimeCount=@($hashes.Keys|Where-Object {$_.StartsWith($base)}).Count
    if($m.FullReplacement -and (!(Read-HydraText $converted.GetEntry('JBM-INSTALL.txt')).Contains('Remove the original installed mod') -or $runtimeCount -ne $hashes.Count-1)){throw 'Missing replacement instructions or unexpected wrapper files'}
    if($list.files.Count -ne $runtimeCount-2 -or $sums.Count -ne $runtimeCount-1){throw 'Incomplete owned-file lists'}
    foreach($row in $list.files){
        if($hashes[$row.path] -ne $row.sha256 -or $converted.GetEntry($row.path).Length -ne $row.bytes){throw "Incorrect file inventory $($row.path)"}
    }
    foreach($line in $sums){
        if($line -notmatch '^([0-9a-f]{64})  (.+)$' -or $hashes[$Matches[2]] -ne $Matches[1]){throw "Bad checksum $line"}
    }
}finally{$original.Dispose();$converted.Dispose()}
foreach($client in 'Steam','GamePass'){
    $flags=@()
    if($client -eq 'GamePass'){$flags+='--gamepass'}
    $source=& $reader --scan-zip $ZipPath @flags|ConvertFrom-Json
    if($LASTEXITCODE -or !$source.automatic -or $source.modules -ne 3 -or $source.eligible -ne 12 -or $source.wearables -ne 12 -or @($source.items|Where-Object shared).Count -ne 6){throw "Bad grouped inventory $client"}
    $result=& $reader --scan-zip $file @flags|ConvertFrom-Json
    if($LASTEXITCODE -or $result.eligible -or $result.wearables -ne 12 -or $result.modules -ne 3){throw "Output scan or double conversion guard $client"}
    foreach($item in $source.items){
        if(!$item.convert -or $item.id -cnotin $m.SelectedIds -or $m.JiggleByItem[$item.id] -ne ($item.slot -ne 'Head')){throw "Wrong motion setting $($item.name)"}
        $row=@($result.items|Where-Object id -ceq $item.id)
        if($row.Count -ne 1){throw 'Lost item link'}
        foreach($sex in 'female','male'){
            $a=$source.details.($item.$sex)
            $b=$result.details.($row[0].$sex)
            $match=@($reports|Where-Object {$_.original.mesh -ceq $a.mesh})
            $extra=@{Legs=5;Torso=3;Head=0}[$item.slot]
            if($match.Count -ne 1 -or ($match[0].motionVertices -gt 0) -ne ($extra -gt 0) -or $b.mesh -cne $a.mesh -or $b.vertices -ne $a.vertices -or
               $b.skeleton -cne $a.skeleton -or $b.bones -ne $a.bones+$extra -or !$b.morphs.Count -or
               ($a.materials -join '|') -cne ($b.materials -join '|') -or ($b.morphs -join '|') -cne ($match[0].converted.morphs -join '|')){throw "Mismatch $client $sex $($item.name)"}
        }
    }
    "PASS $client offline readback, 12 items, 18 meshes, all chests and legs moving, headgear rigid."
}
"PASS $($hashes.Count) verified archive entries, notices at all three roots, updated checksums, no other changes."
