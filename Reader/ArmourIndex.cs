using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Security.Cryptography;
using System.Runtime.InteropServices;
using System.Text.Json;
using static Program;

// Reference metadata, never a donor mesh. Only a single matching topology is conclusive.
static class ArmourIndex {
    record Entry(string path,string rig,string topology,int morphs,string[]? joints);
    static string[] Joints(USkeletalMesh mesh){
        var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo;
        return bones.Select(b=>b.Name.Text+"="+(b.ParentIndex<0?"":bones[b.ParentIndex].Name.Text)).ToArray();
    }
    static readonly (string bone,string parent)[] CoreHumanoid=[
        ("root",""),("pelvis","root"),("spine_01","pelvis"),("spine_02","spine_01"),
        ("spine_03","spine_02"),("neck_01","spine_03"),("head","neck_01")
    ];
    static bool HasCoreHumanoid(USkeletalMesh mesh){
        var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo;
        var map=new Dictionary<string,string>(StringComparer.OrdinalIgnoreCase);
        foreach(var b in bones){
            string parent=b.ParentIndex<0?"":bones[b.ParentIndex].Name.Text;
            map[b.Name.Text]=parent;
        }
        return CoreHumanoid.All(req=>map.TryGetValue(req.bone,out var p)&&p.Equals(req.parent,StringComparison.OrdinalIgnoreCase));
    }
    static Entry[] Compatible(USkeletalMesh mesh){
        var rig=Rig(mesh);
        if(rig=="")return [];
        var source=Joints(mesh);
        return entries.Value.Where(x=>x.rig==rig&&x.joints!=null&&x.morphs>0&&!source.Except(x.joints).Any()).ToArray();
    }
    public static bool Supports(USkeletalMesh mesh)=>Compatible(mesh).Length>0||HasCoreHumanoid(mesh);
    static string Rig(USkeletalMesh mesh)=>mesh.Skeleton?.ResolvedObject?.GetPathName().Split('.')[0]??"";
    static string Topology(USkeletalMesh mesh){
        var lod=mesh.LODModels![0];
        return lod.NumVertices+"-"+Convert.ToHexString(SHA256.HashData(MemoryMarshal.AsBytes(Proof.Faces(lod).AsSpan())));
    }
    static readonly Lazy<Entry[]> entries=new(()=>{
        var synced=Environment.GetEnvironmentVariable("JBM_MORPHS_DIR");
        if(!string.IsNullOrWhiteSpace(synced)){
            var sf=Path.Combine(synced,"armour-index.json");
            if(File.Exists(sf))return JsonSerializer.Deserialize<Entry[]>(File.ReadAllBytes(sf))!;
        }
        var file=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private/armour-index.json"));
        if(!File.Exists(file)&&Environment.GetEnvironmentVariable("JAC_PORTABLE")!="1")
            file=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../.work/portable/armour-index.json"));
        return File.Exists(file)?JsonSerializer.Deserialize<Entry[]>(File.ReadAllBytes(file))!:[];
    });
    public static object? Match(USkeletalMesh mesh){
        if(mesh.LODModels is not {Length:>0})return null;
        string rig=Rig(mesh);
        var pool=Compatible(mesh);
        if(pool.Length==0){
            if(HasCoreHumanoid(mesh)){
                bool knownRig=entries.Value.Any(x=>x.rig==rig);
                return new {evidence=knownRig?"JBM rig with extra mod bones":"Compatible humanoid rig · body fit",
                    candidates=1,path=(string?)null,morphs=(int?)null,matches=Array.Empty<string>()};
            }
            if(entries.Value.Any(x=>x.rig==rig))return new {evidence="Bone hierarchy mismatch",candidates=0};
            return null;
        }
        var shape=Topology(mesh);
        var samePath=pool.Where(x=>x.path==mesh.GetPathName().Split('.')[0]).ToArray();
        var exact=pool.Where(x=>x.topology==shape).ToArray();
        bool unique=exact.Length==1;
        var candidate=samePath.Length==1?samePath[0]:unique?exact[0]:pool.Length==1?pool[0]:null;
        return new {evidence=samePath.Length==1?"Original override path and rig":unique?"Skeleton and triangle layout":pool.Length==1?"Shared skeleton":"Shared rig · body fit",
            candidates=pool.Length,path=candidate?.path,morphs=candidate?.morphs,
            matches=pool.Take(5).Select(x=>x.path).ToArray()};
    }
    public static void Build(DefaultFileProvider provider,string output){
        var refs=new List<Entry>();
        foreach(var vfs in provider.MountedVfs.Where(v=>Path.GetFileName(v.Name).StartsWith("JBMArmor")&&v.Name.EndsWith(".utoc"))){
            foreach(var key in vfs.Files.Keys.Where(k=>k.EndsWith(".uasset")&&Path.GetFileName(k).StartsWith("SK_"))){
                if(provider.Files[key]!=vfs.Files[key])continue;
                var mesh=provider.LoadPackage(key[..^7]).GetExports().OfType<USkeletalMesh>().SingleOrDefault();
                if(mesh?.LODModels is not {Length:>0}||mesh.MorphTargets is not {Length:>0}||Rig(mesh)=="")continue;
                refs.Add(new(mesh.GetPathName().Split('.')[0],Rig(mesh),Topology(mesh),mesh.MorphTargets.Length,Joints(mesh)));
            }
        }
        Require(refs.Any(x=>x.path.EndsWith("/SK_F_MED_BODY_IronArmour_01")),"No JBM Iron Armour reference was found.");
        File.WriteAllText(output,JsonSerializer.Serialize(refs.OrderBy(x=>x.path,StringComparer.Ordinal)));
        Console.WriteLine($"Indexed {refs.Count} JBM armour meshes.");
    }
}
