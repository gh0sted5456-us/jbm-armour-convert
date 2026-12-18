using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Readers;
using System.Security.Cryptography;
using System.Text.Json;
using static Program;

static class MeshReport {
    static string Key(string asset)=>"RSDragonwilds/Content/"+asset.Split('.')[0][6..];
    public static object Describe(USkeletalMesh mesh)=>new {
        mesh=mesh.GetPathName().Split('.')[0],
        skeleton=mesh.Skeleton?.ResolvedObject?.GetPathName().Split('.')[0],
        reference=ArmourIndex.Match(mesh),
        bones=mesh.ReferenceSkeleton.FinalRefBoneInfo.Length,
        lods=mesh.LODModels?.Length,
        vertices=mesh.LODModels?.FirstOrDefault()?.NumVertices,
        materials=mesh.SkeletalMaterials.Select(m=>m.MaterialInterface?.ResolvedObject?.GetPathName().Split('.')[0]).ToArray(),
        morphs=mesh.MorphTargets?.Select(m=>m.ResolvedObject?.Name.Text).ToArray()??[]
    };

    public static object Inspect(DefaultFileProvider p,string asset){
        var wearable=p.LoadPackage(Key(asset)).GetExports().Single();
        var path=EquipmentSlots.SoftLink(wearable,"SoftSkeletalMesh");
        return Describe(p.LoadPackageObject<USkeletalMesh>(Key(path)));
    }

    // Verified UTOC/UCAS pairs can be inspected even outside the original ZIP.
    // This does not confer write support on a repack or on a loose folder.
    static readonly Dictionary<string,string> Fingerprints=new(){
        ["TikoOSRS_Ahrims"]="7281D8B0E00986724C99742E4F23AC12839A61461928964FB8F58BB4A7FA4D27",
        ["TikoOSRS_AttackCape"]="C416258ABBB25AEA5E1149724A8426358E677D1FCB8B72775C169CC28B1B6406",
        ["TikoOSRS_Bandos"]="CA95E350C7E62F5BD4E75F1E86D3465618C0B84CF43ECC56CF1B5C485B0A517A",
        ["TikoOSRS_DragonArmour"]="488656D4EE1DF6C5BD9157D0A52DE0E4F9DDD875F8F6B344C9598A1258783A2B",
        ["TikoOSRS_FighterTorso"]="8A0B94CD25F5A6117B4B2543E0639BD566E6CC4F6D53CCA3BD7402FE74675A19",
        ["TikoOSRS_FireCape"]="AA5CB8569B9F7392FDAD3D4FD212F5B5475404D4B086A63CBA341612021B7341",
        ["TikoOSRS_HelmOfNeitiznot"]="3566C771F9A7758B503F597FF8DE754634A405B9C339F725136BD8545D58621D",
        ["TikoOSRS_MetalArmour"]="FFCF401A61EA46F1C14A1E4EA906D57E74021AC5E57A87F73BA1F47F528F3898",
        ["TikoOSRS_Partyhats"]="CA3F44A8A8715C539876DA00697D060F3A6FBDC1E21058876C78E2D6924FD157",
        ["TikoOSRS_SlayerHelmet"]="270BF6A417591C68112DBF97F336E7F51D40AC6153DF19683671AB0C82CB21AA",
    };
    // Unknown modules are mounted separately, only to inspect their own wearable
    // and mesh exports. They never enter a verified conversion provider.
    internal sealed class Containers {
        readonly HashSet<string> ambiguous=new(StringComparer.Ordinal);
        readonly Dictionary<string,long> lengths=new(StringComparer.Ordinal);
        int remaining=256*1024*1024;
        readonly Dictionary<string,Func<byte[]>> parts=new(StringComparer.Ordinal);
        public void Visit(string name,long length,Func<Stream> open){
            if(length is <=0 or >125829120)return;
            string file=Path.GetFileName(name), module=Path.GetFileNameWithoutExtension(file);
            if(!System.Text.RegularExpressions.Regex.IsMatch(module,@"^[a-zA-Z0-9_-]{1,100}$")||
               Path.GetExtension(file) is not (".pak" or ".utoc" or ".ucas")||
               !name.EndsWith($"/{module}/paks/{module}/{file}",StringComparison.Ordinal))return;
            if(!lengths.TryAdd(file,length)){ambiguous.Add(module);return;}
            if(file.EndsWith(".pak"))return;
            parts.TryAdd(file,()=>{
                using var stream=open();
                var bytes=new byte[length];
                stream.ReadExactly(bytes);
                Require(stream.ReadByte()==-1,"Unexpected size for "+module);
                return bytes;
            });
        }
        bool Pair(string module)=>!ambiguous.Contains(module)&&parts.ContainsKey(module+".utoc")&&parts.ContainsKey(module+".ucas");
        public bool Has(string module)=>Fingerprints.ContainsKey(module)&&Pair(module);
        public bool CanPreview(string module)=>!Fingerprints.ContainsKey(module)&&Pair(module)&&lengths.ContainsKey(module+".pak");
        public void Preview(string game,string mapping,string module,IEnumerable<string> links,Dictionary<string,object> details){
            int size=checked((int)(lengths[module+".utoc"]+lengths[module+".ucas"]));
            if(size>remaining)return;
            remaining-=size;
            var assets=links.Where(a=>System.Text.RegularExpressions.Regex.IsMatch(a,@"^/Game/Mods/[a-zA-Z0-9_/]{1,384}\.[a-zA-Z0-9_]{1,128}$")).Distinct().Take(64).ToArray();
            if(assets.Length==0)return;
            try{
                using var p=Open(game,mapping,register:provider=>provider.RegisterVfs(
                    new FByteArchive(module+".utoc",parts[module+".utoc"](),provider.Versions),
                    new MemoryStream(parts[module+".ucas"]()),null));
                var mounted=p.MountedVfs.Single(v=>Path.GetFileName(v.Name)==module+".utoc");
                bool Owned(string asset){
                    string key=Key(asset)+".uasset";
                    return mounted.Files.TryGetValue(key,out var file)&&p.Files[key]==file;
                }
                foreach(var asset in assets){
                    if(details.ContainsKey(asset)||!Owned(asset))continue;
                    try{
                        var wearable=p.LoadPackage(Key(asset)).GetExports().Single();
                        string mesh=EquipmentSlots.SoftLink(wearable,"SoftSkeletalMesh");
                        if(!mesh.StartsWith("/Game/Mods/",StringComparison.Ordinal)||!Owned(mesh))continue;
                        var source=p.LoadPackageObject<USkeletalMesh>(Key(mesh));
                        details.Add(asset,Describe(source));
                    }catch(Exception){details[asset]=new{error="Unable to read this module's wearable or skeletal mesh."};}
                }
            }catch(Exception){foreach(var asset in assets)details.TryAdd(asset,new{error="Cannot mount this module's IoStore pair."});}
        }
        public bool Register(DefaultFileProvider p,string module){
            if(!Has(module))return false;
            byte[] toc=parts[module+".utoc"](),cas=parts[module+".ucas"]();
            var hash=SHA256.HashData(SHA256.HashData(toc).Concat(SHA256.HashData(cas)).ToArray());
            if(Convert.ToHexString(hash)!=Fingerprints[module])return false;
            p.RegisterVfs(new FByteArchive(module+".utoc",toc,p.Versions),new MemoryStream(cas),null);
            return true;
        }
    }

    public static void Single(DefaultFileProvider p,string path,bool steel){
        if(steel){
            var name=Path.GetFileNameWithoutExtension(path);
            var files=p.MountedVfs.Single(v=>Path.GetFileName(v.Name)==name+".utoc").Files;
            var file=files.Keys.Single(k=>k.EndsWith("/Armour/F_RB3/SteelArmour_01/SK_F_MED_BODY_SteelArmour_01.uasset",StringComparison.OrdinalIgnoreCase));
            Require(p.Files[file]==files[file],"Steel chest shadowed");
            Console.WriteLine(JsonSerializer.Serialize(new {Female=Describe(p.LoadPackageObject<USkeletalMesh>(file[..^7]))}));
        }else{
            const string asset="/Game/Mods/TikoOSRS/Items/MeshData/WEMD_FighterTorso_";
            Console.WriteLine(JsonSerializer.Serialize(new {Female=Inspect(p,asset+"Female"),Male=Inspect(p,asset+"Male")}));
        }
    }

    public static void Save(string work,List<object> pairs,string file="comparison.json")=>
        File.WriteAllText(Path.Combine(work,file),JsonSerializer.Serialize(pairs));
}
