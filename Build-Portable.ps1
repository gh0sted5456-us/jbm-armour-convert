# Private Windows x64 author build. Never collect whole private folders or game DLLs.
param([switch]$RefreshIndex)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if((Get-Item .).PSDrive.Name -ne 'F' -or $PSVersionTable.PSVersion.Major -ne 7){throw 'Build on F: with PowerShell 7.'}
if(!$env:CARGO_HOME){$env:CARGO_HOME=Join-Path $env:USERPROFILE '.cargo'}
if(!$env:RUSTUP_HOME){$env:RUSTUP_HOME=Join-Path $env:USERPROFILE '.rustup'}
if($env:CARGO_HOME -notmatch '^[FD]:'){throw 'Set CARGO_HOME on F: or D:.'}
$env:JAC_BUILD_PWSH=Join-Path $PSHOME 'pwsh.exe'
$env:CARGO_TARGET_DIR="$PWD/.work/desktop/target"
$env:CARGO_BUILD_JOBS='6'
$port="$PWD/.work/portable"
& ./Build.ps1 -Offline
New-Item -Type Directory -Path "$port/dist" -Force|Out-Null
$reader='Reader/bin/Release/net10.0'
if($RefreshIndex -or !(Test-Path "$port/armour-index.json") -or !(Select-String -LiteralPath "$port/armour-index.json" -SimpleMatch '"joints":' -Quiet)){
    & "$reader/JbmArmour.exe" --index-armour "$port/armour-index.json"
    if($LASTEXITCODE){throw 'Could not index installed JBM armour references'}
}
$manifest=[ordered]@{}
$payload="$port/runtime.zip"
function Add-Payload([string]$File,[string]$Name){
    $Name=$Name.Replace('\','/')
    if($Name -match '(^/|:|(^|/)\.\.(/|$)|oo2core|TikoFighter)' -or $manifest.Contains($Name)){throw "Invalid runtime file $Name"}
    $filePath=(Get-Item -LiteralPath $File).FullName
    $manifest[$Name]=(Get-FileHash -LiteralPath $filePath).Hash
    [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive,$filePath,$Name,[IO.Compression.CompressionLevel]::Fastest)|Out-Null
}
function Add-Tree($Base,$Prefix){
    $directory=(Get-Item -LiteralPath $Base).FullName
    foreach($file in Get-ChildItem -LiteralPath $directory -File -Recurse){
        $path=[IO.Path]::GetRelativePath($directory,$file.FullName).Replace('\','/')
        if($path -notmatch '\.pdb$|^runtimes/(?!win-x64/)'){Add-Payload $file.FullName "$Prefix/$path"}
    }
}
$stream=[IO.File]::Create($payload)
try{
    $archive=[IO.Compression.ZipArchive]::new($stream,'Create')
    try{
        foreach($name in 'Desktop/Convert.ps1','Fighter-Source.ps1','MeshOnly.ps1','Notices.ps1','Platforms.ps1',
            'Pack-Fighter.ps1','Pack-Batch.ps1','Pack-Steel.ps1','Tools/Test-ManagedPackageOwnership.ps1',
            'Tools/retoc/retoc.exe','Tools/retoc/LICENSE','license-jonesing4space.txt','Writer/templates.json',
            'private/Female.npz','private/Male.npz','private/FemaleUV.bin','private/Motion-v1.bin','private/Luminance.usmap'){
            Add-Payload $name $name
        }
        Add-Payload "$port/armour-index.json" 'private/armour-index.json'
        foreach($entry in Get-Content Writer/templates.json -Raw|ConvertFrom-Json){
            $name="private/Steel56/$($entry.path)"
            Add-Payload $name $name
            if($manifest[$name] -cne $entry.sha256){throw "Template mismatch $name"}
        }
        Add-Tree $reader $reader
        $dotnet=Split-Path (Get-Command dotnet.exe).Source
        $version=Get-ChildItem "$dotnet/shared/Microsoft.NETCore.App" -Directory|Where-Object Name -Match '^10\.0\.\d+$'|Sort-Object {[version]$_.Name} -Descending|Select-Object -First 1 -ExpandProperty Name
        foreach($dir in "shared/Microsoft.NETCore.App/$version","host/fxr/$version"){Add-Tree "$dotnet/$dir" "dotnet/$dir"}
        foreach($file in 'LICENSE.txt','ThirdPartyNotices.txt','dotnet.exe'){Add-Payload "$dotnet/$file" "dotnet/$file"}
        foreach($file in Get-ChildItem -LiteralPath $PSHOME -File){
            if($file.Name -match '^(pwsh\.exe|.*\.(dll|json|xml|config|txt))$'){Add-Payload $file.FullName "PowerShell/$($file.Name)"}
        }
        foreach($module in 'Management','Utility','Security','Archive','Host'){
            $dir="Modules/Microsoft.PowerShell.$module"
            Add-Tree "$PSHOME/$dir" "PowerShell/$dir"
        }
        if(Test-Path "$PSHOME/en-US"){Add-Tree "$PSHOME/en-US" 'PowerShell/en-US'}
        ConvertTo-Json -InputObject $manifest -Compress|Set-Content "$port/runtime.json" -Encoding utf8NoBOM
        Add-Payload "$port/runtime.json" 'runtime.json'
    }finally{$archive.Dispose()}
}finally{$stream.Dispose()}
try{
    $env:JAC_PAYLOAD_MANIFEST=$manifest['runtime.json']
    cargo build --manifest-path Desktop/Cargo.toml --locked --offline
    if($LASTEXITCODE){throw 'Portable launcher build failed'}
    $dest="$port/dist/JBM Armour Converter.exe"
    $out=[IO.File]::Create("$dest.partial")
    try{
        foreach($path in "$env:CARGO_TARGET_DIR/debug/jbm-desktop.exe",$payload){
            $inputStream=[IO.File]::OpenRead($path)
            try{$inputStream.CopyTo($out)}finally{$inputStream.Dispose()}
        }
    }finally{$out.Dispose()}
    [IO.File]::Move("$dest.partial",$dest,$true)
    Get-Item -LiteralPath $dest|Select-Object FullName,Length
}finally{$env:JAC_PAYLOAD_MANIFEST=$null}
