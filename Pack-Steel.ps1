param([Parameter(Mandatory)][string]$Proof,[string]$LicenseTxt,[string]$NoticeFingerprint,[string]$NoticeSource,[switch]$WithInstalledMods)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/Notices.ps1"
. "$PSScriptRoot/Platforms.ps1"
Set-Location $PSScriptRoot
if((!$env:JAC_PORTABLE -and (Get-Item .).PSDrive.Name -notin 'F','D')){throw 'Run under F:'}
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$PWD/.work/home"
$exe="$PWD/Reader/bin/Release/net10.0/JbmArmour.exe"
$rt="$PWD/Tools/retoc/retoc.exe"
if((Get-FileHash -LiteralPath $rt).Hash -ne 'A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7'){throw 'Unexpected retoc version'}
$Proof=(Resolve-Path -LiteralPath $Proof).Path
$savedSource=Join-Path (Split-Path $Proof) 'notice-source.txt'
if(!$NoticeSource -and (Test-Path -LiteralPath $savedSource)){$NoticeSource=Get-Content -LiteralPath $savedSource -Raw}
if(!$NoticeSource){Write-Warning 'Legacy proof has no source path. Use -NoticeSource with the original mod to include its notices.'}
$id=[guid]::NewGuid().ToString('N')
$job="$PWD/.work/Steel/$id"
$mod="$job/stage/JACSteel"
$toc="$mod/paks/JACSteel/JACSteel_P.utoc"
Write-Output $job
if($env:JAC_PROGRESS -eq '1' -and $env:JAC_BATCH -ne '1'){[Console]::WriteLine('JAC_PROGRESS=32|Writing morph targets')}
& $exe --write-steel $Proof $id
if($LASTEXITCODE){throw 'Writer failed'}
& $rt to-zen --version UE5_6 "$job/tree" $toc
if($LASTEXITCODE){throw 'IoStore conversion failed'}
& $rt verify $toc
if($LASTEXITCODE){throw 'IoStore integrity failed'}
& ./Tools/Test-ManagedPackageOwnership.ps1 -ModRoot $mod -Output "$job/ownership.json"
if($env:JAC_PROGRESS -eq '1' -and $env:JAC_BATCH -ne '1'){[Console]::WriteLine('JAC_PROGRESS=68|Scanning converted meshes on installed builds')}
foreach($platform in $platforms){
 foreach($jbm in $false,$true){
  if($jbm -and !$WithInstalledMods){continue}
  $flags=@()
  if($platform -eq 'GamePass'){$flags+='--gamepass'}
  if($jbm){$flags+='--with-jbm'}
  Write-Output "Checking $platform JBM=$jbm"
  & $exe $toc --audit-steel $Proof @flags
  if($LASTEXITCODE){throw 'Failed packed Steel readback'}
 }
}
$mod="$job/stage/JACSteel"
$notice=(Get-FileHash -LiteralPath ./license-jonesing4space.txt).Hash
if((Get-FileHash -LiteralPath "$mod/license-jonesing4space.txt").Hash -ne $notice){throw 'License mismatch'}
$settings=Get-Content "$mod/mod.json" -Raw | ConvertFrom-Json
$registry=Get-Content "$mod/registry/10-items.jsonc" -Raw | ConvertFrom-Json
if($settings.id -ne 'JACSteel' -or $settings.requires.Count -ne 0 -or $registry.NativeRegistries.Items.Count -ne 1 -or
   $registry.NativeRegistries.Items[0] -cne '/Game/JBM/Items/JACS/v1/Items/ITEM_JBM_JACS_SteelArmour_Body.ITEM_JBM_JACS_SteelArmour_Body'){throw 'Registry mismatch'}
$shader=Get-ChildItem "$job/tree" -Recurse -Filter M_JBM_JACS.uexp
$bytes=[Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($shader.FullName))
foreach($symbol in 'PCD3D_SM5','PCD3D_SM6','DXIL','DXBC'){if(!$bytes.Contains($symbol)){throw "Missing $symbol"}}
$review=Get-ConversionNotices -SourcePath $NoticeSource -LicenseTxt $LicenseTxt -Stage $mod -Edition 'Standalone' -Expected $NoticeFingerprint
$rows=@(foreach($file in Get-ChildItem -LiteralPath $mod -File -Recurse |Sort-Object FullName){
    [ordered]@{Path=[IO.Path]::GetRelativePath($mod,$file.FullName).Replace('\','/');Bytes=$file.Length;SHA256=(Get-FileHash -LiteralPath $file.FullName).Hash}
})
if($rows.Count -ne (7 + 1 + $review.files.Count)){throw 'Unexpected runtime files'}
$zipPath="$job/JACSteel-0.1.0-private.zip"
$zip=[IO.Compression.ZipFile]::Open($zipPath,'Create')
try{
    foreach($r in $rows){
        $entry="RuneSchema/mods/JACSteel/"+$r.Path
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,"$mod/$($r.Path)",$entry,[IO.Compression.CompressionLevel]::Fastest)|Out-Null
    }
}finally{$zip.Dispose()}
$zip=[IO.Compression.ZipFile]::OpenRead($zipPath)
try{
    if($zip.Entries.Count -ne $rows.Count){throw 'Unexpected archive entries'}
    foreach($r in $rows){
        $e=$zip.GetEntry("RuneSchema/mods/JACSteel/"+$r.Path)
        if(!$e -or $e.Length -ne $r.Bytes){throw 'Archive incomplete'}
        $s=$e.Open()
        try{if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s)) -ne $r.SHA256){throw 'Archive readback failed'}}finally{$s.Dispose()}
    }
}finally{$zip.Dispose()}
$unit=[ordered]@{
    Id=$settings.id;Version=$settings.version;Preview=$true
    Paths=[ordered]@{Steam='Steam/Binaries/Win64/ue4ss/Mods/RuneSchema/mods/JACSteel';GamePass='Game Pass/Binaries/WinGDK/ue4ss/Mods/RuneSchema/mods/JACSteel'}
    Files=$rows;CheckedPlatforms=$platforms;NoticeFingerprint=$review.fingerprint;Verification='Offline only. 29 packages. Tool readback on detected storefronts and optional JBM if selected. No in-game acceptance.'
}
[ordered]@{SchemaVersion=1;RuntimeUnits=@($unit);ZipSHA256=(Get-FileHash -LiteralPath $zipPath).Hash;ProofSHA256=(Get-FileHash -LiteralPath $Proof).Hash} | ConvertTo-Json -Depth 10 | Set-Content "$job/manifest.json" -Encoding utf8NoBOM
Get-FileHash -LiteralPath $zipPath |Format-List
