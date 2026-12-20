# Reinsert into a fresh copy of an approved source module. The managed JBM
# donor packages are build inputs only. No new package ID is permitted here.
function Get-MeshChunkTable([string]$Toc){
    $lines=& $rt list --all --hash --path $Toc
    if($LASTEXITCODE){throw 'Cannot read IoStore inventory'}
    $table=@{}
    foreach($line in $lines){
        if($line -notmatch '^\S+\s+([0-9a-f]{24})\s+([0-9a-f]{64})\s+(\S+)\s+(.+)$'){throw "Unexpected inventory row $line"}
        $table.Add($Matches[1],@{Hash=$Matches[2];Kind=$Matches[3];Path=$Matches[4]})
    }
    return $table
}
function Write-MeshReplacement($Archive,[string]$Module,[string]$DonorToc,[string]$FinalStage){
    $piece=$Module.Substring(9)
    $work="$job/$piece"
    $mod="$FinalStage/$Module"
    $prefix="RuneSchema/mods/$Module"
    $target="$mod/paks/$Module/$Module.utoc"
    $member="$inputs/$Module.utoc"
    foreach($path in 'mod.json','assets/10-items.jsonc','recipes/20-recipes.jsonc',"paks/$Module/$Module.pak"){
        Copy-ZipEntry $Archive "$prefix/$path" "$mod/$path"
    }
    if($piece -ceq 'Ahrims'){
        Copy-ZipEntry $Archive "$prefix/ue4ss/scripts/main.lua" "$mod/ue4ss/scripts/main.lua"
    }
    if($piece -ceq 'FighterTorso'){
        [IO.Directory]::CreateDirectory($work)|Out-Null
        foreach($ext in 'pak','utoc','ucas'){
            Copy-ZipEntry $Archive "$prefix/paks/$Module/$Module.$ext" "$inputs/$Module.$ext"
        }
    }
    Copy-Item -LiteralPath "$PSScriptRoot/license-jonesing4space.txt" -Destination $mod
    $null=Get-ConversionNotices $ZipPath $LicenseTxt $mod Standalone $NoticeFingerprint
    $hidePaths=@(foreach($r in $selection){
        if($r.module -ceq $Module -and $r.id -cin $HideHairIds){
            foreach($link in $r.female,$r.male){$scan.details.$link.mesh}
        }
    })
    if($hidePaths.Count){ConvertTo-Json -InputObject $hidePaths|Set-Content "$work/hide-hair.json" -Encoding utf8NoBOM}
    & $rt unpack-raw $member "$work/raw"|Out-Null
    if($LASTEXITCODE){throw "Unpacking $Module failed"}
    & $exe $member --swap $jobid $DonorToc
    if($LASTEXITCODE){throw "Cannot replace meshes for $Module"}
    & $rt pack-raw "$work/raw" $target | Out-Null
    if($LASTEXITCODE){throw "Cannot rebuild $Module"}
    & $rt verify $target |Out-Null
    if($LASTEXITCODE){throw "Repacked container verification failed for $Module"}
    $before=Get-MeshChunkTable $member
    $after=Get-MeshChunkTable $target
    if($before.Count -ne $after.Count){throw 'Container size changed unexpectedly'}
    $changed=@(foreach($key in $before.Keys){
        $prev=$before[$key]
        $next=$after[$key]
        if(!$next -or $prev.Path -cne $next.Path -or $prev.Kind -cne $next.Kind){throw "Lost or remapped chunk $key"}
        if($prev.Hash -ceq $next.Hash){continue}
        if($prev.Kind -cne 'ExportBundleData' -or $prev.Path -cnotmatch '^\.\./\.\./\.\./RSDragonwilds/Content/Mods/TikoOSRS/Armour/\w+/[FM]_MED/SK_[FM]_MED_(BODY|LEGS|HEAD)_\w+\.uasset$'){
            throw "Non-mesh change $($prev.Path)"
        }
        [ordered]@{Id=$key;Path=$prev.Path;Before=$prev.Hash;After=$next.Hash}
    })
    $expected=if($piece -eq 'FighterTorso'){2}else{(Get-Content "$work/assets.json" -Raw|ConvertFrom-Json -AsHashtable).meshes.Count}
    if($changed.Count -ne $expected){throw "Unexpected changed chunk count for $Module"}
    foreach($client in $platforms){
        foreach($jbm in $false,$true){
            if($jbm -and !$WithInstalledMods){continue}
            $flags=@()
            if($client -eq 'GamePass'){$flags+='--gamepass'}
            if($jbm){$flags+='--with-jbm'}
            & $exe $member --swap $jobid $DonorToc $target @flags
            if($LASTEXITCODE){throw "Mesh replacement failed for $Module on $client"}
        }
    }
    [ordered]@{Source=$Module;ChunkCount=$before.Count;Changed=$changed;Unchanged=$before.Count-$changed.Count}|
        ConvertTo-Json -Depth 5|Set-Content "$work/swap.json" -Encoding utf8NoBOM
}
