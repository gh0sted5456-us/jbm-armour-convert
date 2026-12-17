param([switch]$Offline)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if((Get-Item .).PSDrive.Name -ne 'F'){throw 'Build from the F: workspace'}
$cargo=(Get-Command cargo.exe).Source
if(!$env:CARGO_HOME){$env:CARGO_HOME=Join-Path $env:USERPROFILE '.cargo'}
if(!$env:RUSTUP_HOME){$env:RUSTUP_HOME=Join-Path $env:USERPROFILE '.rustup'}
if((Get-Item -LiteralPath $env:CARGO_HOME).PSDrive.Name -notin 'F','D'){
    $target=(Get-Item -LiteralPath $env:CARGO_HOME).Target
    if(!$target -or $target -notmatch '^[FD]:'){throw 'Use a Cargo cache on D: or F:'}
    $env:CARGO_HOME=$target
}
$env:JAC_BUILD_PWSH=Join-Path $PSHOME 'pwsh.exe'
$env:CARGO_TARGET_DIR="$PWD/.work/desktop/target"
$env:CARGO_BUILD_JOBS='6'
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$flags=@('--locked','--manifest-path','Desktop/Cargo.toml')
if($Offline){$flags+='--offline'}
& ./Build.ps1 -Offline:$Offline
& $cargo test @flags
if($LASTEXITCODE){throw 'Desktop tests failed'}
& $cargo build @flags
if($LASTEXITCODE){throw 'Desktop build failed'}
$dest="$PWD/JBM Armour Converter.exe"
if(Get-Process -Name 'JBM Armour Converter' -ErrorAction SilentlyContinue | Where-Object {$_.Path -eq [IO.Path]::GetFullPath($dest)}){
    Write-Warning 'Converter is open. Saving the update as JBM Armour Converter Preview.exe.'
    $dest="$PWD/JBM Armour Converter Preview.exe"
}
Copy-Item -LiteralPath "$env:CARGO_TARGET_DIR/debug/jbm-desktop.exe" -Destination $dest
$check=Start-Process -FilePath $dest -ArgumentList '--ui-check' -WindowStyle Hidden -Wait -PassThru
if($check.ExitCode){throw "Window check failed ($($check.ExitCode))"}
"Desktop interface verified. $dest"
