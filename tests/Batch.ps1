param([Parameter(Mandatory)][string]$ZipPath,[Parameter(Mandatory)][string]$Job)
$ErrorActionPreference='Stop'
$root=Split-Path $PSScriptRoot
if((Get-Item $root).PSDrive.Name -ne 'F'){throw 'Use the F: checkout'}
$env:TEMP=$env:TMP=$env:TMPDIR="$root/.work/tmp"
$env:DOTNET_CLI_HOME=$env:USERPROFILE=$env:HOME="$root/.work/home"
$env:LOCALAPPDATA=$env:APPDATA="$root/.work/app"
$manifest=Get-Content -LiteralPath "$Job/manifest.json" -Raw|ConvertFrom-Json
$scan=$manifest.Inventory
$mode=$manifest.RuntimeUnits[0].Mode
$meshOnly=$mode -ceq 'MeshOnly'
$standalone=$meshOnly -or $mode -ceq 'Standalone'
$changed=0
$selection=@($scan.items|Where-Object {$_.convert -and (!$manifest.SelectedIds -or $_.id -cin $manifest.SelectedIds)})
$modules=@($selection.module|Sort-Object -Unique)
$meshTotal=2*@($selection |ForEach-Object {if($_.module -eq 'TikoOSRS_MetalArmour'){$_.slot}else{$_.id}}|Sort-Object -Unique).Count
if(!$selection.Count -or ($manifest.SelectedIds -and $selection.Count -ne $manifest.SelectedIds.Count)){throw 'Invalid selection'}
if($scan.modules -ne 18 -or $scan.wearables -ne 52 -or $manifest.Converted -ne $selection.Count -or $manifest.Meshes -ne $meshTotal -or $manifest.RuntimeUnits.Count -ne $modules.Count -or $manifest.InGameTested){throw 'Incomplete inventory'}
foreach($slot in @{Torso=14;Legs=13;Head=23;Cape=2}.GetEnumerator()){
    $rows=@($scan.items|Where-Object slot -eq $slot.Key)
    if($rows.Count -ne $slot.Value -or @($rows|Where-Object {$_.convert -ne ($_.slot -in 'Torso','Legs' -or ($_.slot -eq 'Head' -and $_.module -ne 'TikoOSRS_Partyhats'))}).Count){throw 'Slot filtering failed'}
}
if($null -ne $scan.details){
    if(@($scan.items|Where-Object slotSource -ne 'Game item').Count){throw 'Unexpected slot evidence'}
    $pairs=@(Get-Content "$Job/comparison.json" -Raw|ConvertFrom-Json)
    if($pairs.Count -ne $meshTotal){throw 'Incorrect number of comparisons'}
    foreach($row in $scan.items){
        foreach($link in $row.female,$row.male){
            $before=$scan.details.$link
            if(!$before.mesh -or !$before.skeleton){throw "Missing original link $link"}
            if($row.id -cnotin $selection.id){continue}
            $matchesForLink=@($pairs|Where-Object {$_.original.mesh -ceq $before.mesh})
            $after=$matchesForLink[0].converted
            if($matchesForLink.Count -ne 1 -or $before.skeleton -cne $after.skeleton -or !$after.morphs.Count -or
               $before.vertices -ne $after.vertices -or $before.lods -ne $after.lods -or $before.materials.Count -ne $after.materials.Count){
                throw "Unexpected mesh comparison $link"
            }
            $moves=if($manifest.JiggleByItem){$manifest.JiggleByItem.($row.id)}else{$manifest.Jiggle}
            $added=if(!$moves -or $row.slot -eq 'Head'){0}elseif($row.slot -eq 'Torso'){3}else{5}
            if($before.bones+$added -ne $after.bones){throw "Motion rig mismatch $link"}
            if($row.slot -eq 'Head' -and !($after.morphs -match 'Neck|Chin|Trap|Hunchback')){throw "Missing headwear controls $link"}
            if($meshOnly -and ($before.mesh -cne $after.mesh -or (Compare-Object $before.materials $after.materials -SyncWindow 0))){
                throw "Original mesh or materials changed $link"
            }
        }
    }
}
function Get-EntryHash($Entry){
    $s=$Entry.Open()
    try{[Convert]::ToHexString([Security.Cryptography.SHA256]::HashData($s))}finally{$s.Dispose()}
}
function Read-BatchJson($Entry){
    $r=[IO.StreamReader]::new($Entry.Open())
    try{$r.ReadToEnd() |ConvertFrom-Json -AsHashtable}finally{$r.Dispose()}
}
$folder=if(Test-Path -LiteralPath "$Job/Output"){"$Job/Output"}else{$Job}
$out=(Get-ChildItem -LiteralPath $folder -Filter '*.zip' -File).FullName
if($manifest.ZipSHA256 -ne (Get-FileHash -LiteralPath $out).Hash -or $manifest.SourceZipSHA256 -ne (Get-FileHash -LiteralPath $ZipPath).Hash){throw 'Unexpected archive'}
$source=[IO.Compression.ZipFile]::OpenRead($ZipPath)
$target=[IO.Compression.ZipFile]::OpenRead($out)
try{
    if($manifest.FullReplacement){
        $allowed=@{}
        foreach($unit in $manifest.RuntimeUnits){
            foreach($ext in 'utoc','ucas'){
                $allowed["RuneSchema/mods/$($unit.Id)/paks/$($unit.Id)/$($unit.Id).$ext"]=$true
            }
        }
        foreach($member in $source.Entries){
            $outMember=$target.GetEntry($member.FullName)
            if(!$outMember){throw "Dropped original path $($member.FullName)"}
            if(!$allowed.ContainsKey($member.FullName) -and (Get-EntryHash $member) -cne (Get-EntryHash $outMember)){throw "Altered protected member $($member.FullName)"}
        }
        if(@($target.Entries|Where-Object Name -ceq 'mod.json').Count -ne 18){throw 'Wrong number of modules'}
        if(@($target.Entries|Where-Object FullName -like '*/JACFighterStandalone/*').Count){throw 'Changed recipe owner'}
        $read=[IO.StreamReader]::new($target.GetEntry('JBM-INSTALL.txt').Open())
        try{if(!$read.ReadToEnd().Contains('Remove the original installed mod')){throw 'Missing installation instructions'}}finally{$read.Dispose()}
        "PASS complete archive, $($source.Entries.Count) original paths and all 18 modules including unchanged siblings."
    }
    $notice=Get-EntryHash $source.GetEntry('RuneSchema/mods/TikoMods_README.txt')
    $approved=(Get-FileHash "$root/license-jonesing4space.txt").Hash
    $ids=@{}
    $itemCount=0
    $originals=@{}
    foreach($entry in $source.Entries|Where-Object Name -eq '10-items.jsonc'){
        foreach($row in (Read-BatchJson $entry).Values){$originals[$row.InternalName]=$row.PersistenceID}
    }
    foreach($unit in $manifest.RuntimeUnits){
        $prefix="RuneSchema/mods/$($unit.Id)/"
        $meta=Read-BatchJson $target.GetEntry($prefix+'mod.json')
        if($meta.id -cne $unit.Id -or $meta.version -cne $unit.Version -or $meta.requires.Count -ne [int](!$standalone)){throw 'Wrong runtime metadata'}
        if((Get-EntryHash $target.GetEntry($prefix+'license-jonesing4space.txt')) -ne $approved -or
           (Get-EntryHash $target.GetEntry($prefix+'Notices/Original/01-TikoMods_README.txt')) -ne $notice -or
           !$target.GetEntry($prefix+'JBM-CONVERSION.txt')){throw 'Notice mismatch'}
        foreach($row in $unit.Files){
            if((Get-EntryHash $target.GetEntry($prefix+$row.Path)) -ne $row.SHA256){throw "Bad runtime file $($row.Path)"}
        }
        if($manifest.SelectedIds){
            $textReader=[IO.StreamReader]::new($target.GetEntry($prefix+'JBM-CONVERSION.txt').Open())
            try{if(!$textReader.ReadToEnd().Contains('https://www.nexusmods.com/games/runescapedragonwilds/mods/993')){throw 'Missing JBM link'}}finally{$textReader.Dispose()}
        }
        $items=Read-BatchJson $target.GetEntry($prefix+'assets/10-items.jsonc')
        foreach($row in $items.Values){
            if($ids.ContainsKey($row.PersistenceID)){throw 'Duplicate item'}
            $ids[$row.PersistenceID]=$true
            if($standalone){
                if($originals[$row.InternalName] -cne $row.PersistenceID){throw 'Standalone identity changed'}
            }elseif($originals.ContainsKey($row.InternalName) -or $row.PersistenceID -cin $originals.Values){throw 'Add-on identity collision'}
            $originalId=$row.InternalName -replace '^jac_','tikoosrs_'
            $selected=@($selection|Where-Object {$_.id.EndsWith(".$originalId")}).Count -gt 0
            if(!$meshOnly -and (($row.FemaleMeshData -like '/Game/JBM/*') -ne $selected -or ($row.MaleMeshData -like '/Game/JBM/*') -ne $selected)){throw "Unexpected converted item $originalId"}
            if($meshOnly){
                if($row.FemaleMeshData -cin $selection.female -and $row.MaleMeshData -cin $selection.male){$itemCount++}
            }elseif($row.FemaleMeshData -like '/Game/JBM/*' -and $row.MaleMeshData -like '/Game/JBM/*'){$itemCount++}
        }
        if($meshOnly){
            $piece=$unit.Id.Substring(9)
            $swap=Get-Content -LiteralPath "$Job/$piece/swap.json" -Raw|ConvertFrom-Json
            if($swap.Source -cne $unit.Id -or $swap.ChunkCount -ne $swap.Unchanged+$swap.Changed.Count){throw 'Wrong swap inventory'}
            # Inspect the actual Zen payload. An in-range index can still point to a
            # sibling morph (the old fixed 63 also crashed every Rune leg package).
            foreach($chunk in $swap.Changed){
                if($chunk.Id -cnotmatch '^[a-f0-9]{16}00000001$'){throw 'Invalid mesh chunk ID'}
                $bytes=[IO.File]::ReadAllBytes("$Job/$piece/raw/chunks/$($chunk.Id)")
                $header=[BitConverter]::ToInt32($bytes,4)
                $map=[BitConverter]::ToInt32($bytes,32)
                $count=([BitConverter]::ToInt32($bytes,36)-$map)/72
                if($count -lt 2 -or $count -gt 128 -or $count%1){throw "Unexpected export count for $($chunk.Path)"}
                for($i=0;$i -lt $count-1;$i++){
                    $entry=$map+72*$i
                    $pos=$header+[BitConverter]::ToInt64($bytes,$entry)
                    $outer=[BitConverter]::ToInt64($bytes,($entry+24))
                    $base=[BitConverter]::ToInt32($bytes,($pos+2))
                    if($outer -ne $count-1 -or $base -ne $outer+1){
                        throw "Morph $i in $($chunk.Path) has BaseSkelMesh $base, expected $count"
                    }
                }
            }
            $changed+=$swap.Changed.Count
            foreach($entry in $source.Entries|Where-Object {$_.FullName.StartsWith($prefix) -and $_.Name -notmatch '\.(ucas|utoc)$'}){
                if((Get-EntryHash $entry) -ne (Get-EntryHash $target.GetEntry($entry.FullName))){throw "Changed original file $($entry.FullName)"}
            }
            $rule="paks/$($unit.Id)/$($unit.Id).jbmfit"
            if($manifest.PSObject.Properties.Name -contains 'HideHairIds'){
                $r=[IO.StreamReader]::new($target.GetEntry($prefix+$rule).Open())
                try{$doc=$r.ReadToEnd()|ConvertFrom-Json}finally{$r.Dispose()}
                if($doc.schema -ne 1 -or $doc.meshes.Count -ne $swap.Changed.Count -or $doc.tocSha256 -cne (Get-EntryHash $target.GetEntry($prefix+[IO.Path]::ChangeExtension($rule,'.utoc')))){throw "Mismatched rules for $piece"}
                foreach($row in $selection|Where-Object module -eq $unit.Id){
                    foreach($link in $row.female,$row.male){
                        $p=@($doc.meshes|Where-Object mesh -ceq $scan.details.$link.mesh)
                        if($p.Count -ne 1 -or $p[0].hideHair -ne ($row.id -cin $manifest.HideHairIds) -or $p[0].slot -ne $row.slot){throw "Hair rule mismatch $link"}
                        if($p[0].mesh -like '*/Ahrims/*/SK_*_LEGS_AhrimsBottoms' -and @($p[0].slots|Where-Object bridge).Count -ne 2){throw 'Both Ahrim leg materials require repair'}
                    }
                }
            }
            foreach($file in $unit.Files){
                if($file.Path -ceq $rule -and $manifest.PSObject.Properties.Name -contains 'HideHairIds'){continue}
                if($file.Path -notmatch '^(?:JBM-CONVERSION.txt|license-jonesing4space.txt|Notices/)' -and !$source.GetEntry($prefix+$file.Path)){throw 'New runtime asset in mesh-only output'}
            }
        }elseif($standalone -and $unit.Id -ne 'JACFighterStandalone'){
            $old=Read-BatchJson $source.GetEntry($prefix+'assets/10-items.jsonc')
            if($old.Count -ne $items.Count){throw 'Mixed module lost items'}
            foreach($key in $old.Keys){
                $a=$old[$key];$b=$items[$key]
                if($b.FemaleMeshData -like '/Game/JBM/*'){
                    $a.FemaleMeshData=$b.FemaleMeshData
                    $a.MaleMeshData=$b.MaleMeshData
                }
                if(($a|ConvertTo-Json -Depth 30 -Compress) -cne ($b|ConvertTo-Json -Depth 30 -Compress)){throw "Unrelated property changed $key"}
            }
            foreach($entry in $source.Entries|Where-Object {$_.FullName.StartsWith($prefix) -and $_.Name -notin 'mod.json','10-items.jsonc'}){
                if((Get-EntryHash $entry) -ne (Get-EntryHash $target.GetEntry($entry.FullName))){throw 'Original recipe, script or dependency changed'}
            }
        }
    }
    if($itemCount -ne $selection.Count -or !$target.GetEntry('INSTALL-AND-REPORT.txt')){throw 'Missing converted items or report'}
    foreach($piece in 'Ahrims','MetalArmour','DragonArmour','Bandos','HelmOfNeitiznot','SlayerHelmet'){
        if("TikoOSRS_$piece" -notin $modules){continue}
        foreach($client in 'Steam','GamePass'){
            foreach($suffix in '','-JBM'){
                if($suffix -and !$manifest.CheckedWithJBM){continue}
                $report=Get-Content -LiteralPath "$Job/$piece/$client$suffix.json" -Raw|ConvertFrom-Json
                foreach($mesh in $report.results){
                    $match=@($pairs|Where-Object {[IO.Path]::GetFileName($_.converted.mesh) -ceq [IO.Path]::GetFileName($mesh.dest)})
                    if($match.Count -ne 1 -or $mesh.error -ge .00018 -or $mesh.morphs -le 0 -or (($mesh.motionVertices -gt 0) -ne ($match[0].converted.bones -gt $match[0].original.bones))){throw "Mesh readback failed $piece"}
                }
            }
        }
    }
    "PASS $mode - $itemCount armour items, $($ids.Count) total item IDs, $($modules.Count) verified runtime roots."
}finally{$target.Dispose();$source.Dispose()}
