# Offline fixtures only. Run with PowerShell 7 after Build.ps1.
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
. "$root/Notices.ps1"
$fixture="$root/.work/tmp/notices-$([guid]::NewGuid().ToString('N'))"
$source="$fixture/source"
$custom="$fixture/Modder terms.txt"
$stage="$root/.work/Fighter/$([guid]::NewGuid().ToString('N'))/stage/JACFighter"
[IO.Directory]::CreateDirectory("$source/legal")|Out-Null
[IO.Directory]::CreateDirectory($stage)|Out-Null
Set-Content "$source/mod.json" '{}'
Set-Content "$source/legal/LICENSE" 'terms 1'
Set-Content "$source/notes.md" 'Copyright 2026. All rights reserved.'
Set-Content "$source/ordinary.txt" 'a neutral note'
Set-Content $custom 'Test fixture only. Additional terms.' -Encoding utf8BOM
function Confirm-Rejected([scriptblock]$Action,[string]$Expected){
    try{& $Action|Out-Null}catch{if("$($_.Exception.Message)" -match $Expected){return};throw}
    throw "Expected rejection $Expected"
}
$review=Get-ConversionNotices $source $custom
if($review.files.Count -ne 3){throw 'Folder or text scan mismatch'}
Set-Content "$source/notes.md" 'Copyright changed.'
Confirm-Rejected {Get-ConversionNotices $source $custom $stage AddOn $review.fingerprint} 'Notices changed'
if(Test-Path "$stage/JBM-CONVERSION.txt"){throw 'Stale scan reached staging'}
function New-TestZip([string]$File,[string[]]$Names){
    $archive=[IO.Compression.ZipFile]::Open($File,'Create')
    try{
        $i=0
        foreach($name in $Names){
            $stream=$archive.CreateEntry($name).Open()
            try{$stream.Write([Text.Encoding]::UTF8.GetBytes("Document $i"))}finally{$stream.Dispose()}
            $i++
        }
    }finally{$archive.Dispose()}
}
$zip="$fixture/input.zip"
$prefix='RuneSchema/mods/TikoOSRS_FighterTorso'
New-TestZip $zip @('RuneSchema/mods/TikoMods_README.txt','RuneSchema/mods/Other/LICENSE',"$prefix/LICENSE.txt","$prefix/legal/LICENSE.txt","$prefix/license-jonesing4space.txt","$prefix/LICENSE.txt","$prefix/credits.md",'NOTICES/MIT')
$review=Get-ConversionNotices $zip $custom
$final=Get-ConversionNotices $zip $custom $stage AddOn $review.fingerprint
if($final.files.Count -ne 8 -or ($final.files.path|Select-Object -Unique).Count -ne 8 -or $final.files.name -contains 'RuneSchema/mods/Other/LICENSE'){throw 'ZIP scope mismatch'}
foreach($row in $final.files){
    if((Get-FileHash -LiteralPath "$stage/$($row.path)").Hash -ne $row.sha256){throw 'Copied bytes differ'}
}
if((Get-FileHash $custom).Hash -ne (Get-FileHash "$stage/Notices/Modder/license.txt").Hash){throw 'Custom BOM changed'}
New-TestZip "$fixture/bad.zip" @("$prefix/../NOTICE")
Confirm-Rejected {Get-ConversionNotices "$fixture/bad.zip"} 'Invalid notice path'
Set-Content $custom '  '
Confirm-Rejected {Get-ConversionNotices $source $custom} 'non-empty'
Set-Content $custom ('x' * (2MB+1))
Confirm-Rejected {Get-ConversionNotices $source $custom} 'limit exceeded'
Confirm-Rejected {Get-ConversionNotices $source "$source/mod.json"} 'Choose a .txt'
'PASS - scope, duplicate names, changed notices, exact bytes, unsafe paths and invalid custom files.'
