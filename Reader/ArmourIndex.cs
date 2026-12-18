using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Security.Cryptography;
using System.Runtime.InteropServices;
using System.Text.Json;
using static Program;

// Reference metadata, never a donor mesh. Only a single matching topology is conclusive.
static class ArmourIndex {
    record Entry(string path,string rig,string topology,int morphs);
    static string Rig(USkeletalMesh mesh)=>mesh.Skeleton?.ResolvedObject?.GetPathName().Split('.')[0]??"";
    static string Topology(USkeletalMesh mesh){
        var lod=mesh.LODModels![0];
        return lod.NumVertices+"-"+Convert.ToHexString(SHA256.HashData(MemoryMarshal.AsBytes(Proof.Faces(lod).AsSpan())));
    }
    static readonly Lazy<Entry[]> entries=new(()=>{
        var file=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private/armour-index.json"));
        return File.Exists(file)?JsonSerializer.Deserialize<Entry[]>(File.ReadAllBytes(file))!:[];
    });
    public static object? Match(USkeletalMesh mesh){
        if(mesh.LODModels is not {Length:>0})return null;
        string rig=Rig(mesh);
        var pool=entries.Value.Where(x=>x.rig==rig).ToArray();
        if(pool.Length==0)return null;
        var shape=Topology(mesh);
        var exact=pool.Where(x=>x.topology==shape).ToArray();
        bool unique=exact.Length==1;
        var candidate=unique?exact[0]:pool.Length==1?pool[0]:null;
        return new {evidence=unique?"Skeleton and triangle layout":"Shared skeleton",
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
                refs.Add(new(mesh.GetPathName().Split('.')[0],Rig(mesh),Topology(mesh),mesh.MorphTargets.Length));
            }
        }
        Require(refs.Any(x=>x.path.EndsWith("/SK_F_MED_BODY_IronArmour_01")),"No JBM Iron Armour reference was found.");
        File.WriteAllText(output,JsonSerializer.Serialize(refs.OrderBy(x=>x.path,StringComparer.Ordinal)));
        Console.WriteLine($"Indexed {refs.Count} JBM armour meshes.");
    }
}
