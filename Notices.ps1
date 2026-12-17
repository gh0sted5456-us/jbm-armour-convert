# One scanner for preview, both packers and both output layouts.
function Get-ConversionNotices([string]$SourcePath,[string]$LicenseTxt,[string]$Stage,[string]$Edition,[string]$Expected) {
    $reader="$PSScriptRoot/Reader/bin/Release/net10.0/JbmArmour.exe"
    $source=if($SourcePath){(Resolve-Path -LiteralPath $SourcePath).Path}else{'-'}
    $license=if($LicenseTxt){(Resolve-Path -LiteralPath $LicenseTxt).Path}else{'-'}
    $flags=@('--notices',$source,$license)
    if($Stage){
        if(!$Expected){$Expected='-'}
        $flags+=@($Stage,$Edition,$Expected)
    }
    $result=& $reader @flags 2>&1
    if($LASTEXITCODE){throw "Notice check failed. $result"}
    return ($result|ConvertFrom-Json)
}
