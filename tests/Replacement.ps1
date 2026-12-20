param([Parameter(Mandatory)][string]$ZipPath)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$fixture=Join-Path $env:TEMP ("Wrapped-"+[guid]::NewGuid().ToString('N')+'.zip')
$module='TikoOSRS_FighterTorso'
$prefix="Wrapped/ue4ss/Mods/RuneSchema/mods/$module/"
$orig=[IO.Compression.ZipFile]::OpenRead($ZipPath)
$test=[IO.Compression.ZipFile]::Open($fixture,'Create')
try{
    foreach($entry in $orig.Entries){
        if(!$entry.FullName.StartsWith("RuneSchema/mods/$module/") -and !$entry.FullName.StartsWith('RuneSchema/mods/TikoOSRS_HelmOfNeitiznot/')){continue}
        $dest=$test.CreateEntry('Wrapped/ue4ss/Mods/'+$entry.FullName,'Fastest').Open()
        $src=$entry.Open()
        try{$src.CopyTo($dest)}finally{$dest.Dispose();$src.Dispose()}
    }
    $null=$test.CreateEntry('Wrapped/Extras/')
    $hint=$test.CreateEntry('Wrapped/Extras/README.txt').Open()
    try{$hint.Write([Text.Encoding]::UTF8.GetBytes('Keep all original files.'))}finally{$hint.Dispose()}
}finally{$test.Dispose();$orig.Dispose()}
$originalHash=(Get-FileHash $fixture).Hash
$lines=& "$root/Pack-Fighter.ps1" -TrioMember $fixture -Mode Standalone
if((Get-FileHash $fixture).Hash -cne $originalHash){throw 'Source ZIP modified'}
$file=$lines[-1]
if($file -notlike '*-JBM-*.zip'){throw "Replacement ZIP missing $file"}
function Get-ReplacementDigest($entry){
    $s=$entry.Open()
    try{[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s))}finally{$s.Dispose()}
}
$before=[IO.Compression.ZipFile]::OpenRead($fixture)
$after=[IO.Compression.ZipFile]::OpenRead($file)
try{
    $changes=@(foreach($entry in $before.Entries){
        $other=$after.GetEntry($entry.FullName)
        if(!$other){throw "Missing $($entry.FullName)"}
        if((Get-ReplacementDigest $entry) -cne (Get-ReplacementDigest $other)){$entry.FullName}
    })
    if($changes.Count -ne 2 -or $changes -cnotcontains ($prefix+"paks/$module/$module.utoc") -or $changes -cnotcontains ($prefix+"paks/$module/$module.ucas")){throw "Unexpected replacements $changes"}
    if(!$after.GetEntry('JBM-INSTALL.txt') -or !$after.GetEntry($prefix+'license-jonesing4space.txt') -or @($after.Entries|Where-Object Name -eq 'mod.json').Count -ne 2){throw 'Unexpected replacement layout'}
    if($after.Entries.FullName -match 'JACFighterStandalone'){throw 'Legacy module identity'}
    "PASS wrapped two-module input. Only Fighter Torso containers changed. Recipe, metadata, sibling helmet, wrapper and empty directory preserved."
}finally{$before.Dispose();$after.Dispose()}
