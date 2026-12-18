param([Parameter(Mandatory)][string]$ZipPath)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$exe="$root/Reader/bin/Release/net10.0/JbmArmour.exe"
$work="$root/.work/trios/"+[guid]::NewGuid().ToString('N')
[void][IO.Directory]::CreateDirectory($work)
$source=[IO.Compression.ZipFile]::OpenRead($ZipPath)
try{
    foreach($variant in 'wrapped','bare','broken','edited'){
        $path="$work/$variant.zip"
        $zip=[IO.Compression.ZipFile]::Open($path,'Create')
        try{
            if($variant -eq 'broken'){
                foreach($name in 'x/a.pak','x/a.utoc','y/a.ucas','z/a.pak','z/a.PAK','z/a.ucas','z/a.utoc','../bad/f.pak'){
                    $s=$zip.CreateEntry($name).Open()
                    try{$s.WriteByte(1)}finally{$s.Dispose()}
                }
            }else{
                if($variant -eq 'wrapped'){
                    $s=$zip.CreateEntry('Outer/Inner/TikoOSRS_Bandos/License.txt').Open()
                    try{$s.Write([Text.Encoding]::UTF8.GetBytes('Test terms'))}finally{$s.Dispose()}
                }
                foreach($member in $source.Entries){
                    if(!$member.Name -or !$member.FullName.StartsWith('RuneSchema/mods/TikoOSRS_Bandos/')){continue}
                    $name='Outer/Inner/'+$member.FullName.Substring('RuneSchema/mods/'.Length)
                    if($variant -eq 'bare'){
                        if($name -notmatch '\.(pak|utoc|ucas)$'){continue}
                        $name='Outer/Any PAKs/My awesome armour_P.'+$Matches[1].ToUpperInvariant()
                    }
                    $s=$zip.CreateEntry($name,'Fastest').Open()
                    $inputStream=$member.Open()
                    try{
                        $inputStream.CopyTo($s)
                        if($variant -eq 'edited' -and $name.EndsWith('/mod.json')){$s.WriteByte(32)}
                    }finally{$inputStream.Dispose();$s.Dispose()}
                }
            }
        }finally{$zip.Dispose()}
        $scan=& $exe --scan-zip $path|ConvertFrom-Json
        if($LASTEXITCODE){throw "Scan failed $variant"}
        "Test $variant, $($scan.wearables) wearables, $($scan.eligible) eligible. $($scan.trios.status -join ', ')"
        if($variant -eq 'wrapped'){
            if(!$scan.supported -or $scan.eligible -ne 2 -or $scan.roots.TikoOSRS_Bandos -cne 'Outer/Inner/TikoOSRS_Bandos/' -or $scan.trios.Count -ne 1){throw 'Wrapper detection failed'}
        }elseif($variant -eq 'bare'){
            if(!$scan.supported -or !$scan.automatic -or $scan.eligible -ne 4){throw 'Missing automatic fit'}
            if($scan.trios[0].status -ne 'Complete' -or $scan.wearables -ne 4){throw 'Bare mesh scan failed'}
        }elseif($variant -eq 'edited'){
            if(!$scan.automatic -or $scan.eligible -ne 2 -or $scan.roots.TikoOSRS_Bandos){throw 'Expected rig matching only'}
        }elseif($variant -eq 'broken'){
            if($scan.supported -or $scan.eligible){throw 'Unexpected conversion eligibility'}
            if($scan.trios.Count -ne 3 -or ($scan.trios.status -join '|') -cne 'Missing .ucas|Missing .pak, .utoc|Duplicate companion'){throw 'Companion isolation failed'}
        }
    }
}finally{$source.Dispose()}
