param([switch]$Offline)
$ErrorActionPreference='Stop'
Set-Location $PSScriptRoot
if ((Get-Item .).PSDrive.Name -ne 'F') {throw 'Build under F: in a real working directory.'}
foreach($dir in 'tmp','home','packages','app','feed'){
    New-Item -ItemType Directory -Path ".work/$dir" -Force | Out-Null
}
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$PWD/.work/home"
$env:NUGET_PACKAGES="$PWD/.work/packages"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$env:DOTNET_NOLOGO='1'
$env:DOTNET_CLI_TELEMETRY_OPTOUT='1'
$env:MSBUILDDISABLENODEREUSE='1'
$env:DOTNET_CLI_USE_MSBUILD_SERVER='0'
$feed = if ($Offline) { "$PWD/.work/feed" } else { 'https://api.nuget.org/v3/index.json' }
dotnet restore Reader --source $feed
if ($LASTEXITCODE) { throw 'Restore failed' }
dotnet build Reader -c Release --no-restore --disable-build-servers
if ($LASTEXITCODE) { throw 'Build failed' }
