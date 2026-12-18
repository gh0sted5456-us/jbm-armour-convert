using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports;
using CUE4Parse.UE4.Objects.UObject;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Program;

// A slot belongs to an equipment item. A mesh can be referenced by multiple items.
// Only index the stock mount, never a replacement supplied by the archive.
sealed class EquipmentSlots {
    internal record Match(string Slot,string Source,bool Verified=false);
    readonly Dictionary<string,string> items=new(StringComparer.OrdinalIgnoreCase);
    readonly Dictionary<string,string> wearables=new(StringComparer.OrdinalIgnoreCase);
    readonly Dictionary<string,string> meshes=new(StringComparer.OrdinalIgnoreCase);

    const string EnumPrefix="ELoadoutSlotStrategy::";
    static string? Decode(string? value)=>(value?.StartsWith(EnumPrefix,StringComparison.Ordinal)==true?value[EnumPrefix.Length..]:value) switch {
        "Body"=>"Torso","Legs"=>"Legs","Head"=>"Head","Cape"=>"Cape",
        "Trinket" or "Necklace" or "Ammo" or "MagicAmmo" or "CrossbowBolts"=>"Other",
        _=>null
    };

    static void Add(Dictionary<string,string> map,string key,string slot){
        if(map.TryGetValue(key,out var old)&&old!=slot)map[key]="Conflict";
        else map[key]=slot;
    }

    public EquipmentSlots(DefaultFileProvider stock){
        // The pinned game omits the zero-valued enum on headgear.
        Require(stock.MappingsContainer!.MappingsForGame!.Enums["ELoadoutSlotStrategy"][0]=="Head",
            "Unexpected equipment slot mapping.");
        foreach(var file in stock.Files.Keys.Where(k=>k.Contains("/Gameplay/Character/Player/Equipment/") &&
            k.EndsWith(".uasset") && Path.GetFileName(k).StartsWith("ITEM_") && !k.Contains("MeshData"))){
            var pkg=stock.LoadPackage(file);
            foreach(var item in pkg.GetExports().Where(x=>x.ExportType=="WearableEquipmentData")){
                var tag=item.Properties.SingleOrDefault(p=>p.Name.Text=="Slot");
                var slot=tag==null?"Head":Decode(tag.Tag?.GenericValue?.ToString());
                if(slot==null)continue;
                Add(items,item.GetPathName(),slot);
                foreach(var field in new[]{"FemaleMeshData","MaleMeshData"}){
                    var data=item.GetOrDefault<FPackageIndex>(field)?.ResolvedObject?.Object?.Value;
                    if(data?.ExportType!="WearableEquipmentMeshData")continue;
                    Add(wearables,data.GetPathName(),slot);
                    var mesh=data.GetOrDefault<FSoftObjectPath>("SoftSkeletalMesh").AssetPathName.Text;
                    if(!string.IsNullOrEmpty(mesh)&&mesh.StartsWith('/'))Add(meshes,mesh.Split('.')[0],slot);
                }
            }
        }
        Require(items.Count>0,"No stock equipment records found.");
    }

    public bool HasWearable(string asset)=>wearables.ContainsKey(asset)&&asset.StartsWith("/Game/");
    public string? Mesh(string key){
        const string prefix="RSDragonwilds/Content/";
        if(!key.EndsWith(".uasset",StringComparison.OrdinalIgnoreCase))return null;
        if(key.StartsWith(prefix,StringComparison.OrdinalIgnoreCase))return meshes.GetValueOrDefault("/Game/"+key[prefix.Length..^7]);
        const string plugin="RSDragonwilds/Plugins/GameFeatures/";
        if(!key.StartsWith(plugin,StringComparison.OrdinalIgnoreCase))return null;
        return meshes.GetValueOrDefault("/"+key[plugin.Length..^7].Replace("/Content/","/"));
    }

    internal static Match Resolve(EquipmentSlots? index, JsonElement row,string clone,string female,string male,string handle){
        var evidence=new List<(string slot,string source)>();
        if(row.TryGetProperty("Slot",out var explicitSlot)){
            var slot=explicitSlot.ValueKind==JsonValueKind.String?Decode(explicitSlot.GetString()):null;
            if(slot==null)return new("Other","Unknown item slot");
            evidence.Add((slot,"Item slot"));
        }
        if(index!=null){
            if(index.items.TryGetValue(clone,out var inherited))evidence.Add((inherited,"Game item"));
            if(index.wearables.TryGetValue(female,out var f))evidence.Add((f,"Female mesh data"));
            if(index.wearables.TryGetValue(male,out var m))evidence.Add((m,"Male mesh data"));
        }
        if(evidence.Count>0){
            if(evidence.Any(x=>x.slot=="Conflict"||x.slot!=evidence[0].slot))
                return new("Other","Slot conflict");
            return new(evidence[0].slot,evidence[0].source,true);
        }
        // A stat row is not an equipment assignment. Hints are display only.
        var hint=Regex.Match(handle,@"^(?:T[0-9]+_)?(?:Armour_(Body|Legs|Head)|(Cape))_",RegexOptions.NonBacktracking);
        return hint.Success?new(Decode(hint.Groups[1].Value+hint.Groups[2].Value)!,"Row hint"):new("Other","Unknown slot");
    }

    internal static string SoftLink(UObject wearable,string field){
        Require(wearable.ExportType=="WearableEquipmentMeshData","Expected wearable mesh data.");
        var path=wearable.GetOrDefault<FSoftObjectPath>(field).AssetPathName.Text;
        Require(!string.IsNullOrEmpty(path)&&path.StartsWith("/Game/") && path.Contains('.'),"Missing wearable "+field);
        return path.Split('.')[0];
    }
}
