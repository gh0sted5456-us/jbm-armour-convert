# Compare two full Tiko mesh-only jobs and independently inspect source IoStore bytes.
param([Parameter(Mandatory)]$Motion,[Parameter(Mandatory)]$Rigid)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if($root -notmatch '^[FD]:'){throw 'Use the local build workspace'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$rt="$root/Tools/retoc/retoc.exe"
if((Get-FileHash $rt).Hash -cne 'A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7'){throw 'Unexpected retoc'}
$on=Get-Content "$Motion/manifest.json" -Raw|ConvertFrom-Json
$off=Get-Content "$Rigid/manifest.json" -Raw|ConvertFrom-Json
if(!$on.Jiggle -or $off.Jiggle -or $on.SourceZipSHA256 -cne $off.SourceZipSHA256){throw 'Expected matching motion and rigid jobs'}
$a=Get-Content "$Motion/comparison.json" -Raw|ConvertFrom-Json
$b=Get-Content "$Rigid/comparison.json" -Raw|ConvertFrom-Json
if($a.Count -ne 34 -or $b.Count -ne 34){throw 'Expected full jobs'}
foreach($pair in $b){
    $mesh=$pair.converted
    $match=@($a|Where-Object {$_.converted.mesh -ceq $mesh.mesh})
    if($match.Count -ne 1 -or $pair.original.bones -ne $mesh.bones -or
        ($match[0].converted.morphs -join '|') -cne ($mesh.morphs -join '|')){throw "Morphs changed for $($mesh.mesh)"}
}
$sha=[Security.Cryptography.SHA256]::Create()
function Compare-Bytes($a,$startA,$b,$startB,$length){
    if($length -le 0 -or [Convert]::ToHexString($sha.ComputeHash($a,$startA,$length)) -cne [Convert]::ToHexString($sha.ComputeHash($b,$startB,$length))){throw "Changed rigid skin or render data in $($row.Path)"}
}
$file="$env:TEMP/$([guid]::NewGuid().ToString('N')).bin"
$count=0
try{
    foreach($report in Get-ChildItem "$Rigid/*/swap.json"){
        $swap=Get-Content $report -Raw|ConvertFrom-Json
        foreach($row in $swap.Changed){
            if($row.Id -cnotmatch '^[0-9a-f]{16}00000001$' -or $swap.Source -cnotin $off.RuntimeUnits.Id){throw 'Unexpected chunk'}
            & $rt get "$Rigid/inputs/$($swap.Source).utoc" $row.Id $file | Out-Null
            if($LASTEXITCODE){throw 'Cannot read original chunk'}
            $src=[IO.File]::ReadAllBytes($file)
            [IO.File]::Delete($file)
            $dst=[IO.File]::ReadAllBytes("$($report.DirectoryName)/raw/chunks/$($row.Id)")
            $from=[BitConverter]::ToInt32($src,4)
            $length=$src.Length-$from-4
            $last=[BitConverter]::ToInt32($dst,36)-72
            $num=($last-[BitConverter]::ToInt32($dst,32))/72
            $to=[BitConverter]::ToInt32($dst,4)+[BitConverter]::ToInt64($dst,$last)+6+4*$num
            $size=850
            while($size -lt 9350 -and [BitConverter]::ToInt32($src,($from+$size)) -ne $length-100-$size){$size++}
            if($size -ge 9350){throw 'Unknown inline buffer layout'}
            # Only the LOD byte count and appended compressed morph stream may differ in this region.
            Compare-Bytes $src ($from+147) $dst ($to+147) ($size-147)
            Compare-Bytes $src ($from+$size+4) $dst ($to+$size+4) ($length-114-$size-4)
            $count++
        }
    }
    if($count -ne 34){throw 'Incomplete rigid chunk check'}
    "PASS $count mesh pairs have matching morph lists and byte-identical original rigid skinning."
}finally{$sha.Dispose();if([IO.File]::Exists($file)){[IO.File]::Delete($file)}}
