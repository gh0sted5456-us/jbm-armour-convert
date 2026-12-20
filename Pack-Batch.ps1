param([Parameter(Mandatory)][string]$ZipPath,[ValidateSet('AddOn','Standalone','MeshOnly','LegacyShader')][string]$Mode='MeshOnly',[switch]$FighterOnly,
    [string[]]$SelectedIds,[string[]]$RigidIds=@(),[string[]]$HideHairIds=@(),[string]$LicenseTxt,[string]$NoticeFingerprint,[switch]$WithInstalledMods)
$ErrorActionPreference='Stop'
Set-Location -LiteralPath $PSScriptRoot
if((!$env:JAC_PORTABLE -and (Get-Item .).PSDrive.Name -notin 'F','D') -or $env:JBM_GAME_TOC){throw 'Use the F: checkout and the pinned game builds.'}
$env:TEMP=$env:TMP=$env:TMPDIR="$PWD/.work/tmp"
$env:LOCALAPPDATA=$env:APPDATA="$PWD/.work/app"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$PWD/.work/home"
. "$PSScriptRoot/Notices.ps1"
. "$PSScriptRoot/Platforms.ps1"
$exe="$PWD/Reader/bin/Release/net10.0/JbmArmour.exe"
$rt="$PWD/Tools/retoc/retoc.exe"
$ZipPath=(Resolve-Path -LiteralPath $ZipPath).Path
if($Mode -eq 'Standalone'){$Mode='MeshOnly'}
$legacyShader=$Mode -eq 'LegacyShader'
if($legacyShader){$Mode='Standalone'}
$meshOnly=$Mode -eq 'MeshOnly'
$standalone=$Mode -eq 'Standalone'
$donorMode=if($legacyShader){'LegacyShader'}else{'AddOn'}
. "$PSScriptRoot/MeshOnly.ps1"
$jobid=[guid]::NewGuid().ToString('N')
$job="$PWD/.work/Batch/$jobid"
$finalStage="$job/stage/RuneSchema/mods"
$stage=if($meshOnly){"$job/donors/RuneSchema/mods"}else{$finalStage}
$inputs="$job/inputs"
$legacy="$job/legacy"
$version=if($meshOnly){'0.8.1-private'}else{'0.6.1-private'}
$approved=(Get-FileHash ./license-jonesing4space.txt).Hash
function Send-BatchProgress([int]$Percent,[string]$Stage){
    if($env:JAC_PROGRESS -eq '1'){[Console]::WriteLine("JAC_PROGRESS=$Percent|$Stage")}
}
Send-BatchProgress 6 'Reading equipment slots and mesh links'
$fighterFolder=$null
$sourceHash=(Get-FileHash -LiteralPath $ZipPath).Hash
if($env:JAC_SOURCE_HASH -and $sourceHash -cne $env:JAC_SOURCE_HASH){throw 'Input changed after scanning. Drop the original ZIP again.'}
if($FighterOnly){
    if(!$meshOnly){throw 'The Fighter patcher requires same-path mesh replacement.'}
    . "$PSScriptRoot/Fighter-Source.ps1"
    if([IO.Path]::GetExtension($ZipPath) -eq '.zip'){
        $fighterFolder="$job/source/TikoOSRS_FighterTorso"
        Confirm-FighterSource $fighterFolder $ZipPath
    }else{
        $fighterFolder=Split-Path (Split-Path (Split-Path $ZipPath))
        Confirm-FighterSource $fighterFolder
    }
    $scan=& $exe --scan-zip $fighterFolder|ConvertFrom-Json
    if($LASTEXITCODE -or $scan.warning -or $scan.items.Count -ne 1 -or $scan.items[0].module -cne 'TikoOSRS_FighterTorso' -or $scan.items[0].slot -cne 'Torso' -or $scan.items[0].slotSource -cne 'Game item'){throw 'Unexpected Fighter equipment record.'}
    $available=@($scan.items)
}else{
    $scan=& $exe --scan-zip $ZipPath|ConvertFrom-Json
    if($scan.warning){throw $scan.warning}
    if($LASTEXITCODE -or !$scan.supported){throw 'No verified armour module with a complete PAK trio.'}
    if($sourceHash -cne $scan.sourceHash){throw 'Archive changed'}
    $available=@($scan.items |Where-Object convert)
}
if(!$PSBoundParameters.ContainsKey('SelectedIds')){$SelectedIds=$available.id}
$selection=@($available|Where-Object {$_.id -cin $SelectedIds})
if(!$selection.Count -or $selection.Count -ne $SelectedIds.Count){throw 'Select valid armour items without duplicates.'}
if($meshOnly){
    foreach($set in $available|Where-Object shared|Group-Object shared){
        $count=@($set.Group|Where-Object {$_.id -cin $SelectedIds}).Count
        if($count -and $count -ne $set.Count){throw 'These colour variants share one mesh. Select every variant of this mesh or leave them all unchanged.'}
    }
}
$hats=@($selection|Where-Object {$_.slot -ceq 'Head' -and $_.id -cin $HideHairIds})
if($hats.Count -ne $HideHairIds.Count -or ($hats.Count -and !$meshOnly)){throw 'Hide hair requires selected standalone headwear.'}
foreach($set in $selection|Where-Object shared|Group-Object shared){
    $count=@($set.Group|Where-Object {$_.id -cin $HideHairIds}).Count
    if($count -and $count -ne $set.Count){throw 'Shared headwear needs the same hair setting.'}
}
$movable=@($selection|Where-Object {$_.slot -in 'Torso','Legs'})
if(!$PSBoundParameters.ContainsKey('RigidIds') -and $env:JAC_JIGGLE -eq '0'){$RigidIds=@($movable.id)}
if(@($movable|Where-Object {$_.id -cin $RigidIds}).Count -ne $RigidIds.Count){throw 'Invalid rigid armour selection.'}
$motionByItem=[ordered]@{}
foreach($row in $movable){$motionByItem[$row.id]=($row.id -cnotin $RigidIds)}
foreach($set in $movable|Where-Object shared|Group-Object shared){
    if(@($set.Group|ForEach-Object {$motionByItem[$_.id]}|Sort-Object -Unique).Count -gt 1){throw 'Shared mesh has conflicting jiggle settings.'}
}
$groups=@($selection|Group-Object module)
$hasFighter=$groups.Name -ccontains 'TikoOSRS_FighterTorso'
if((Get-FileHash -LiteralPath $rt).Hash -ne 'A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7'){throw 'Unexpected retoc version'}
$review=Get-ConversionNotices $ZipPath $LicenseTxt
if($NoticeFingerprint -and $NoticeFingerprint -cne $review.fingerprint){throw 'Notices changed. Drop the ZIP again.'}
$NoticeFingerprint=$review.fingerprint
[IO.Directory]::CreateDirectory($stage)|Out-Null
[IO.Directory]::CreateDirectory($inputs)|Out-Null
Write-Output $job
# Preserve mixed modules as units. Only explicitly named members of this pinned release may be staged.
function Copy-ZipEntry($Zip,[string]$Name,[string]$Dest){
    if($fighterFolder){
        $prefix='RuneSchema/mods/TikoOSRS_FighterTorso/'
        if(!$Name.StartsWith($prefix) -or $Name.Contains('..')){throw 'Invalid Fighter member'}
        $sourceFile=Join-Path $fighterFolder $Name.Substring($prefix.Length)
        [IO.Directory]::CreateDirectory((Split-Path $Dest))|Out-Null
        [IO.File]::Copy($sourceFile,$Dest,$false)
        if((Get-FileHash -LiteralPath $sourceFile).Hash -cne (Get-FileHash -LiteralPath $Dest).Hash){throw 'Fighter source changed'}
        return
    }
    if($Name -cnotmatch '^RuneSchema/mods/([^/]+)/(.+)$'){throw 'Invalid runtime member'}
    $prefix=$scan.roots.($Matches[1])
    if(!$prefix){throw 'Missing verified module root'}
    $Name=$prefix+$Matches[2]
    $entry=$Zip.GetEntry($Name)
    if(!$entry -or $entry.Length -gt 128MB){throw "Invalid source file $Name"}
    [IO.Directory]::CreateDirectory((Split-Path $Dest))|Out-Null
    [IO.Compression.ZipFileExtensions]::ExtractToFile($entry,$Dest,$false)
    $s=$entry.Open()
    try{if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s)) -ne (Get-FileHash -LiteralPath $Dest).Hash){throw "Source mismatch $Name"}}finally{$s.Dispose()}
}
function Write-ArmourMaterials([string]$Work,[string]$Legacy){
    $info=Get-Content -LiteralPath "$Work/assets.json" -Raw|ConvertFrom-Json -AsHashtable
    $encoding=[Text.Encoding]::Latin1
    foreach($asset in $info.materials){
        $from=$asset.Substring(6)
        $to=$from.Replace('Mods/TikoOSRS/',$info.local)
        if($from.Length -ne $to.Length -or !$from.StartsWith('Mods/TikoOSRS/Armour/') -or $from.Contains('..')){throw 'Invalid material path'}
        $src="$Legacy/RSDragonwilds/Content/$from"
        $dest="$Work/tree/RSDragonwilds/Content/$to"
        [IO.Directory]::CreateDirectory((Split-Path $dest))|Out-Null
        $old=$encoding.GetString([IO.File]::ReadAllBytes("$src.uasset"))
        $new=$old.Replace("/Game/$from","/Game/$to").Replace('/Game/Mods/TikoOSRS/Materials/M_',"/Game/$($info.local)Materials/M_")
        foreach($key in $info.parents.Keys |Sort-Object Length -Descending){$new=$new.Replace($key,$info.parents[$key])}
        if($old.Length -ne $new.Length -or !$new.Contains("/Game/$to") -or $new.Contains('UnknownPackage') -or !$new.Contains("/Game/$($info.local)Materials/M_JAC")){throw "Material relocation failed $from"}
        [IO.File]::WriteAllBytes("$dest.uasset",$encoding.GetBytes($new))
        Copy-Item -LiteralPath "$src.uexp" -Destination "$dest.uexp"
    }
}

$archive=if(!$fighterFolder){[IO.Compression.ZipFile]::OpenRead($ZipPath)}
try{
    $finished=0
    Send-BatchProgress 14 'Checking sources and preparing modules'
    # Dedicated Fighter recipe remains identical for a folder or a batch.
    if($hasFighter){
    Send-BatchProgress 16 'Converting Fighter Torso'
    $previousMotion=$env:JAC_JIGGLE
    $fighterRow=$selection|Where-Object module -CEQ TikoOSRS_FighterTorso
    try{
    $env:JAC_JIGGLE=if($motionByItem[$fighterRow.id]){'1'}else{'0'}
    $fighter=& ./Pack-Fighter.ps1 -TrioMember $ZipPath -Mode $donorMode -DonorOnly:$meshOnly -LicenseTxt $LicenseTxt -NoticeFingerprint $NoticeFingerprint -WithInstalledMods:$WithInstalledMods
    }finally{$env:JAC_JIGGLE=$previousMotion}
    $fighterJob=$fighter[0]
    $finished++
    $fighterId=if($standalone){'JACFighterStandalone'}else{'JACFighter'}
    Copy-Item -LiteralPath "$fighterJob/stage/$fighterId" -Destination "$stage/$fighterId" -Recurse
    }
    $others=@($groups|Where-Object Name -ne 'TikoOSRS_FighterTorso')
    foreach($group in $others){
        $module=$group.Name
        $piece=$module.Substring(9)
        Copy-ZipEntry $archive "RuneSchema/mods/$module/assets/10-items.jsonc" "$job/$piece/items.jsonc"
        ConvertTo-Json -InputObject @($group.Group.id|Where-Object {$_ -cin $RigidIds}) -Compress | Set-Content -LiteralPath "$job/$piece/rigid.json" -Encoding utf8NoBOM
        ConvertTo-Json -InputObject @($group.Group.id) -Compress | Set-Content -LiteralPath "$job/$piece/selected.json" -Encoding utf8NoBOM
        foreach($ext in 'pak','ucas','utoc'){
            Copy-ZipEntry $archive "RuneSchema/mods/$module/paks/$module/$module.$ext" "$inputs/$module.$ext"
        }
    }
    if($others.Count){
    $paks=$env:JAC_GAME_PAKS
    if(!$paks -or !(Test-Path -LiteralPath "$paks/global.utoc")){
        foreach($cand in @(
            'D:/Program Files (x86)/Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks',
            'C:/Program Files (x86)/Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks',
            'D:/XboxGames/RuneScape- Dragonwilds/Content/RSDragonwilds/Content/Paks',
            'C:/XboxGames/RuneScape- Dragonwilds/Content/RSDragonwilds/Content/Paks'
        )){
            if(Test-Path -LiteralPath "$cand/global.utoc"){$paks=$cand;break}
        }
    }
    foreach($ext in 'utoc','ucas'){
        $global="$paks/global.$ext"
        if(!(Test-Path -LiteralPath $global)){throw "Missing game global.$ext under $paks"}
        Copy-Item -LiteralPath $global -Destination $inputs
    }
    & $rt to-legacy $inputs $legacy --version UE5_6 --no-script-objects --no-shaders -f '/MI_'|Out-Null
    if($LASTEXITCODE){throw 'Could not read material instances.'}
    }
    foreach($group in $others){
        $module=$group.Name
        $piece=$module.Substring(9)
        Send-BatchProgress (17+58*$finished/$groups.Count) "Converting $piece"
        $finished++
        $work="$job/$piece"
        $alias="JAC$piece"
        $id=if($standalone){$module}else{$alias}
        $mod="$stage/$id"
        $toc="$mod/paks/$alias/$($alias)_P.utoc"
        $member="$inputs/$module.utoc"
        [IO.Directory]::CreateDirectory((Split-Path $toc))|Out-Null
        [IO.Directory]::CreateDirectory("$mod/assets")|Out-Null
        & $exe $member --batch $jobid
        if($LASTEXITCODE){throw "Mesh conversion failed for $piece"}
        Write-ArmourMaterials $work $legacy
        $assets=Get-Content "$work/assets.json" -Raw|ConvertFrom-Json
        & $rt to-zen --version UE5_6 "$work/tree" $toc|Out-Null
        if($LASTEXITCODE){throw "IoStore packing failed for $piece"}
        Copy-Item -LiteralPath ./license-jonesing4space.txt -Destination $mod
        if(!$meshOnly){$null=Get-ConversionNotices $ZipPath $LicenseTxt $mod $Mode $NoticeFingerprint}
        & ./Tools/Test-ManagedPackageOwnership.ps1 -ModRoot $mod -Output "$work/ownership.json"
        if(!$meshOnly){
        $original=Get-Content "$work/items.jsonc" -Raw|ConvertFrom-Json -AsHashtable
        $items=[ordered]@{}
        if($standalone){
            # Keep the original textures, masks, icons, recipe paths, scripts and non-armour assets.
            # Only the separate, newly owned trio under /Game/JBM/ supplies the new meshes.
            foreach($ext in 'pak','utoc','ucas'){
                Copy-ZipEntry $archive "RuneSchema/mods/$module/paks/$module/$module.$ext" "$mod/paks/$module/$module.$ext"
                if((Get-FileHash -LiteralPath "$mod/paks/$module/$module.$ext").Hash -ne (Get-FileHash -LiteralPath "$inputs/$module.$ext").Hash){throw "Base container changed $module"}
            }
            & $rt verify "$mod/paks/$module/$module.utoc" |Out-Null
            if($LASTEXITCODE){throw 'Base container verification failed'}
            Copy-ZipEntry $archive "RuneSchema/mods/$module/recipes/20-recipes.jsonc" "$mod/recipes/20-recipes.jsonc"
            if($piece -eq 'Ahrims'){Copy-ZipEntry $archive "RuneSchema/mods/$module/ue4ss/scripts/main.lua" "$mod/ue4ss/scripts/main.lua"}
            Copy-ZipEntry $archive "RuneSchema/mods/$module/mod.json" "$work/original-mod.json"
            $metadata=Get-Content "$work/original-mod.json" -Raw|ConvertFrom-Json -AsHashtable
            $metadata['name']+=' (JBM Standalone)'
            $metadata['description']+=' Private JBM conversion by Jonesing4Space. Replaces this module only.'
            $metadata['version']=$version
            $items=$original
        }else{
            $metadata=[ordered]@{format=1;id=$id;name="$piece (JAC)";version=$version;author='Jonesing4Space, original armour by Tiko Developments';requires=@($module);description='Private JBM armour conversion. Keep the original module installed.'}
        }
        foreach($definition in $group.Group){
            $key=$definition.id
            $row=$original[$key]
            if(!$row.'$WearableBridge' -or $row.FemaleMeshData -cne $definition.female -or $row.MaleMeshData -cne $definition.male){throw "Invalid wearable $key"}
            foreach($sex in 'FemaleMeshData','MaleMeshData'){
                $row[$sex]=$row[$sex].Replace('/Game/Mods/TikoOSRS/',"/Game/$($assets.local)")
                if(!(Test-Path -LiteralPath "$work/tree/RSDragonwilds/Content/$($row[$sex].Split('.')[0].Substring(6)).uasset")){throw "Missing $sex for $key"}
            }
            if(!$standalone){
                $name=$row.InternalName.Replace('tikoosrs_','jac_')
                $row.InternalName=$name
                $row.Name+=' (JAC)'
                $bytes=[Security.Cryptography.SHA256]::HashData([Text.Encoding]::UTF8.GetBytes("JAC/v1/$key"))
                $row.PersistenceID=[Convert]::ToBase64String($bytes[0..15]).TrimEnd('=').Replace('/','_').Replace('+','-')
                $items["/Game/RuneSchema/$id/Items/$name.$name"]=$row
            }
        }
        $metadata|ConvertTo-Json -Depth 30|Set-Content "$mod/mod.json" -Encoding utf8NoBOM
        $items|ConvertTo-Json -Depth 30|Set-Content "$mod/assets/10-items.jsonc" -Encoding utf8NoBOM
        }
        Send-BatchProgress (12+58*$finished/$groups.Count) "Checking $piece on installed builds"
        foreach($platform in $platforms){
            foreach($jbm in $false,$true){
                if($jbm -and !$WithInstalledMods){continue}
                $flags=@()
                if($platform -eq 'GamePass'){$flags+='--gamepass'}
                if($jbm){$flags+='--with-jbm'}
                & $exe $member --batch $jobid $toc @flags
                if($LASTEXITCODE){throw "$piece failed $platform wearable verification with JBM=$jbm"}
            }
        }
    }
    if($meshOnly){
        $replaced=0
        foreach($group in $groups){
            Send-BatchProgress (75+12*$replaced/$groups.Count) "Replacing meshes in $($group.Name.Substring(9))"
            $replaced++
            $alias=if($group.Name -eq 'TikoOSRS_FighterTorso'){$fighterId}else{"JAC"+$group.Name.Substring(9)}
            Write-MeshReplacement $archive $group.Name "$stage/$alias/paks/$alias/$($alias)_P.utoc" $finalStage
        }
        $stage=$finalStage
    }
}finally{if($archive){$archive.Dispose()}}
if($fighterFolder){Confirm-FighterSource $fighterFolder}

if((Get-FileHash -LiteralPath $ZipPath).Hash -ne $sourceHash){throw 'Original ZIP changed'}
$converted=0
$persist=@{}
$units=@(foreach($mod in Get-ChildItem -LiteralPath $stage -Directory){
    $id=$mod.Name
    $path=$mod.FullName
    $meta=Get-Content "$path/mod.json" -Raw|ConvertFrom-Json
    if($meta.id -cne $id -or (Get-FileHash -LiteralPath "$path/license-jonesing4space.txt").Hash -ne $approved){throw 'Module identity or notice mismatch'}
    foreach($doc in $review.files){
        if((Get-FileHash -LiteralPath "$path/$($doc.path)").Hash -ne $doc.sha256){throw 'Source notice mismatch'}
    }
    $items=Get-Content "$path/assets/10-items.jsonc" -Raw|ConvertFrom-Json -AsHashtable
    foreach($item in $items.Values){
        if(!$item.PersistenceID -or $persist.ContainsKey($item.PersistenceID)){throw 'Item identity collision'}
        $persist[$item.PersistenceID]=$true
        if($meshOnly){
            if($item.FemaleMeshData -cin $selection.female -and $item.MaleMeshData -cin $selection.male){$converted++}
        }elseif($item.FemaleMeshData -like '/Game/JBM/*' -and $item.MaleMeshData -like '/Game/JBM/*'){$converted++}
    }
    $rows=@(foreach($file in Get-ChildItem -LiteralPath $path -File -Recurse |Sort-Object FullName){
        [ordered]@{Path=[IO.Path]::GetRelativePath($path,$file.FullName).Replace('\','/');Bytes=$file.Length;SHA256=(Get-FileHash -LiteralPath $file.FullName).Hash}
    })
    [ordered]@{Id=$id;Version=$meta.version;Mode=$Mode;Preview=$true;Files=$rows;Paths=@{Steam="Steam/Binaries/Win64/ue4ss/Mods/RuneSchema/mods/$id";GamePass="Game Pass/Binaries/WinGDK/ue4ss/Mods/RuneSchema/mods/$id"}}
})
if($units.Count -ne $groups.Count -or $converted -ne $selection.Count){throw 'Incomplete batch'}
$allPaths=@{}
$meshCount=if($hasFighter){2}else{0}
foreach($group in $others){
    $work="$job/$($group.Name.Substring(9))"
    $report=if(Test-Path "$work/GamePass.json"){'GamePass'}else{'Steam'}
    $meshCount+=(Get-Content "$work/$report.json" -Raw|ConvertFrom-Json).results.Count
    foreach($p in (Get-Content "$work/ownership.json" -Raw|ConvertFrom-Json).packages){
        if($allPaths.ContainsKey($p.id)){throw "Duplicate package $($p.path)"}
        $allPaths[$p.id]=$p.path
    }
}
Send-BatchProgress 88 'Comparing original and cooked meshes'
$pairs=@(foreach($group in $groups){
    $code=$group.Name.Substring(9)
    $report=if($meshOnly){"$job/$code/replacement.json"}elseif($code -eq 'FighterTorso'){"$fighterJob/comparison.json"}else{"$job/$code/comparison.json"}
    Get-Content -LiteralPath $report -Raw|ConvertFrom-Json
})
if($pairs.Count -ne $meshCount){throw 'Incomplete comparison scan.'}
foreach($row in $selection){
    foreach($asset in $row.female,$row.male){
        $original=$scan.details.$asset
        $match=@($pairs|Where-Object {$_.original.mesh -ceq $original.mesh})
        if($meshOnly -and ($match.Count -ne 1 -or $match[0].converted.mesh -cne $original.mesh -or $match[0].converted.skeleton -cne $original.skeleton)){
            throw "Replacement changed a mesh or skeleton path for $asset"
        }
        if(!$original.mesh -or $match.Count -ne 1 -or $match[0].original.skeleton -cne $original.skeleton -or !$match[0].converted.morphs.Count){
            throw "Mesh comparison failed for $asset"
        }
    }
}
ConvertTo-Json -InputObject $pairs -Depth 12 |Set-Content "$job/comparison.json" -Encoding utf8NoBOM
Send-BatchProgress 92 'Verifying notices and packing ZIP'
$guide=@(
    "TikoMods 1.0.0 — JBM $Mode | Private test only. Do not redistribute."
    $(if($meshOnly){'Close Dragonwilds. Remove the original installed mod before installing this 1:1 replacement. Never load both versions together.'}else{'Close Dragonwilds first. Extract the RuneSchema folder into ue4ss/Mods.'})
    $(if($meshOnly){'Keep dependencies and saves. The following modules contain converted meshes.'}elseif($standalone){'Remove only the original modules listed below and their previous JAC variants. Do not merge folders.'}else{'Keep the modules listed below installed. Additional items use separate save IDs.'})
    foreach($g in $groups){"  "+$g.Name}
    $(if($meshOnly -and !$fighterFolder){'All unselected modules are included unchanged.'}else{'Other modules are not part of this conversion.'})
    "Jiggle enabled for $($movable.Count-$RigidIds.Count) of $($movable.Count) selected chest and leg pieces. Shape morphs remain active on rigid pieces."
    'JBM is optional. Check the fit on a disposable character with and without JBM.'
    'Partyhats, capes and non-armour items have no new morphs. Mixed modules retain original content in Standalone.'
    $(if($meshOnly){'Keep .jbmfit files beside their containers. JBM M419+ handles compatible shader repairs and selected hair overrides; morphs follow M429/M438 bleed isolation and boost rules.'}else{'Test metal tints and the ghostly robes. The morph shader may change highlights, tint and transparency.'})
    'All original armour by Tiko Developments. See each module for its notices.'
    ''
    'Wearable inventory'
    foreach($i in $scan.items){$status=if($motionByItem.Contains($i.id)){if($motionByItem[$i.id]){'Converted (jiggle)'}else{'Converted (rigid)'}}elseif($i.id -cin $SelectedIds){'Converted'}else{'Unchanged'};"$status | $($i.slot) | $($i.name) | $($i.module)"}
)
$guide|Set-Content "$job/INSTALL-AND-REPORT.txt" -Encoding utf8NoBOM
$wholeZip=$meshOnly -and [IO.Path]::GetExtension($ZipPath) -eq '.zip'
if($wholeZip){
    & $exe --replacement-zip $ZipPath $jobid $sourceHash
    if($LASTEXITCODE){throw 'Original ZIP verification failed. No replacement was published.'}
    $outputs=@(Get-ChildItem -LiteralPath $job -File -Filter '*.zip')
    if($outputs.Count -ne 1){throw 'Expected one verified ZIP'}
    $zipOut=$outputs[0].FullName
}else{
$zipOut=if($FighterOnly){"$job/TikoOSRS_FighterTorso-JBM-$version.zip"}else{"$job/JAC-TikoMods-$Mode-$version.zip"}
$pending="$zipOut.partial"
$z=[IO.Compression.ZipFile]::Open($pending,'Create')
try{
    foreach($unit in $units){foreach($r in $unit.Files){
        $entry="RuneSchema/mods/$($unit.Id)/$($r.Path)"
        [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z,"$job/stage/$entry",$entry,[IO.Compression.CompressionLevel]::Fastest)|Out-Null
    }}
    [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($z,"$job/INSTALL-AND-REPORT.txt",'INSTALL-AND-REPORT.txt')|Out-Null
}finally{$z.Dispose()}
$z=[IO.Compression.ZipFile]::OpenRead($pending)
try{

    $count=1
    foreach($unit in $units){foreach($r in $unit.Files){
        $e=$z.GetEntry("RuneSchema/mods/$($unit.Id)/$($r.Path)")
        if(!$e -or $e.Length -ne $r.Bytes){throw 'Archive incomplete'}
        $s=$e.Open()
        try{if([Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s)) -ne $r.SHA256){throw 'Archive readback failed'}}finally{$s.Dispose()}
        $count++
    }}
    if($z.Entries.Count -ne $count -or !$z.GetEntry('INSTALL-AND-REPORT.txt')){throw 'Unexpected archive layout'}
}finally{$z.Dispose()}
[IO.File]::Move($pending,$zipOut)
}
[ordered]@{SchemaVersion=2;FullReplacement=$wholeZip;RuntimeUnits=$units;SourceZipSHA256=$(if([IO.Path]::GetExtension($ZipPath) -eq '.zip'){$sourceHash});SourceMemberSHA256=$sourceHash;Inventory=$scan;SelectedIds=$SelectedIds;Converted=$converted;Meshes=$meshCount;HideHairIds=$HideHairIds;JiggleByItem=$motionByItem;Jiggle=$(if(!$RigidIds.Count){$true}elseif($RigidIds.Count -eq $movable.Count){$false}else{$null});CheckedPlatforms=$platforms;CheckedWithJBM=[bool]$WithInstalledMods;InGameTested=$false;ZipSHA256=(Get-FileHash -LiteralPath $zipOut).Hash}|ConvertTo-Json -Depth 12|Set-Content "$job/manifest.json" -Encoding utf8NoBOM
Write-Output "Verified $converted armour definitions, $meshCount unique meshes in $($units.Count) modules."
Write-Output $zipOut
