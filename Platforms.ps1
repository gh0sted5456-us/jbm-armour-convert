# Only a portable run may validate a single local game build.
$platforms=@('Steam','GamePass')
if($env:JAC_PORTABLE -eq '1'){
    if($env:JAC_PLATFORMS -cnotin 'Steam','GamePass','Steam,GamePass'){
        throw 'No supported Dragonwilds installation found. Check Steam or Game Pass.'
    }
    $platforms=@($env:JAC_PLATFORMS -split ',')
}
