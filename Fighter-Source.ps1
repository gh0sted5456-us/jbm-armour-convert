# Pinned private input. Never extract other modules or relative paths supplied by a ZIP.
function Confirm-FighterSource([string]$Source,[string]$TikoZip){
    $id='TikoOSRS_FighterTorso'
    $trio="paks/$id/$id"
    $expected=[ordered]@{
        'mod.json'='C3D6B79A2BCD2252A9D47326C300A8AF659588698AC9DC2D424C98B1F94C4C39'
        'assets/10-items.jsonc'='44F56B098E3C36FC60542F00AC46BBA6FABE1D2623C231506C198B84D0F329B4'
        'recipes/20-recipes.jsonc'='904486A7CD5034146F8528AB6334BF495918E2E72F66588A6C6107DADBA0376E'
        "$trio.pak"='75E7144577253917F6DA7312EF5E585B12FB728226A22B0938323751A6B555CD'
        "$trio.utoc"='B9F5000785F7712B2DCF876FA945EAB70218A59D5FE2B1AE62CFB0E1246E45E8'
        "$trio.ucas"='7B907B769FB01CC6A6130A00FE48164C98A96C48F0A2064A2E0F4500FF39B3B3'
    }
    if($TikoZip){
        if(Test-Path -LiteralPath $source){throw "Choose a fresh staging path."}
        $zip=[IO.Compression.ZipFile]::OpenRead((Resolve-Path -LiteralPath $TikoZip).Path)
        try{
            $markers=@($zip.Entries|Where-Object {('/'+$_.FullName).EndsWith("/$id/mod.json",[StringComparison]::Ordinal)})
            if($markers.Count -ne 1){throw 'Missing or ambiguous Fighter module'}
            $prefix=$markers[0].FullName.Substring(0,$markers[0].FullName.Length-'mod.json'.Length)
            $entries=@($zip.Entries|Where-Object {$_.FullName.StartsWith($prefix) -and $_.Name})
            if($entries.Count -ne $expected.Count){
                . "$PSScriptRoot/Notices.ps1"
                $review=Get-ConversionNotices -SourcePath $TikoZip
                $entries=@($entries | Where-Object {$_.FullName -cnotin $review.files.name})
            }
            if($entries.Count -ne $expected.Count){throw 'Unexpected original Fighter Torso file list'}
            foreach($rel in $expected.Keys){
                $entry=$zip.GetEntry($prefix+$rel)
                if(!$entry -or $entry.Length -gt 24MB){throw "Missing or oversized Fighter file $rel"}
                $stream=$entry.Open()
                try{$hash=[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($stream))}
                finally{$stream.Dispose()}
                if($hash -cne $expected[$rel]){throw "Unsupported version of $rel. Expected TikoMods 1.0.0."}
            }
            foreach($rel in $expected.Keys){
                $dest=Join-Path $source $rel
                [IO.Directory]::CreateDirectory((Split-Path $dest))|Out-Null
                [IO.Compression.ZipFileExtensions]::ExtractToFile($zip.GetEntry($prefix+$rel),$dest,$false)
            }
        }finally{$zip.Dispose()}
    }
    if(!(Test-Path -LiteralPath $source -PathType Container)){
        throw "Missing $id next to JACFighter. Its original materials, textures, masks and icon are required. Supply -TikoZip to stage the matching module locally."
    }
    foreach($rel in $expected.Keys){
        $file=Join-Path $source $rel
        if(!(Test-Path -LiteralPath $file -PathType Leaf) -or (Get-FileHash -LiteralPath $file).Hash -cne $expected[$rel]){
            throw "Missing or changed original module file $rel"
        }
    }
}

function Export-FighterMaterials([string]$Job,[string]$Member,[string]$Retoc,[bool]$Standalone){
    # Retoc needs the engine script object table to reconstruct legacy package headers.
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
    $inputs=New-Item -ItemType Directory -Path "$Job/retoc-input"
    foreach($ext in 'utoc','ucas'){
        if(!(Test-Path -LiteralPath "$paks/global.$ext")){throw "Missing game global.$ext under $paks"}
        Copy-Item -LiteralPath "$paks/global.$ext" -Destination $inputs
        Copy-Item -LiteralPath ([IO.Path]::ChangeExtension($Member,$ext)) -Destination "$inputs/TikoOSRS_FighterTorso.$ext"
    }
    & $Retoc to-legacy $inputs.FullName "$Job/legacy" --version UE5_6 --no-script-objects --no-shaders -f "MI_FighterTorso_" -f "M_TikoArmour" -f "/T_"
    if($LASTEXITCODE){throw 'Material extraction failed'}
    $from='Mods/TikoOSRS/'
    $to='JBM/JACFit/v1/'
    if($from.Length -ne $to.Length){throw 'Package path width changed'}
    $src=(Get-Item -LiteralPath "$Job/legacy/RSDragonwilds/Content/$from").FullName
    $files=@(Get-ChildItem -LiteralPath $src -File -Recurse)
    if($files.Count -ne 34 -or @($files|Where-Object Extension -eq '.uasset').Count -ne 13){throw 'Unexpected material and texture inventory'}
    foreach($f in $files){
        if($f.Name -cnotmatch '^(T_.+|M_TikoArmour|MI_FighterTorso_.+)\.(uasset|uexp|ubulk)$'){throw "Unexpected asset $f"}
        if($f.BaseName -eq 'M_TikoArmour' -or (!$Standalone -and !$f.Name.StartsWith('MI_'))){continue}
        $target=Join-Path "$Job/tree/RSDragonwilds/Content/$to" ([IO.Path]::GetRelativePath($src,$f.FullName))
        [IO.Directory]::CreateDirectory((Split-Path $target))|Out-Null
        if($f.Extension -eq '.uasset'){
            # Equal-width ASCII change to package names only. Retoc regenerates Zen name hashes.
            $header=[Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($f.FullName))
            if(!$header.Contains("/Game/$from")){throw "Unknown header $f"}
            $new=$header.Replace("/Game/$from","/Game/$to")
            if(!$Standalone){$new=$new.Replace("/Game/${to}Armour/FighterTorso/Textures/","/Game/${from}Armour/FighterTorso/Textures/")}
            $new=$new.Replace('M_TikoArmour','M_JACMorph01')
            if($new.Contains('UnknownPackage')){throw "Unresolved package in $f"}
            [IO.File]::WriteAllBytes($target,[Text.Encoding]::Latin1.GetBytes($new))
        }else{
            Copy-Item -LiteralPath $f.FullName -Destination $target
        }
    }
}
