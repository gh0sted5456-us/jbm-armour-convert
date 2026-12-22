using CUE4Parse.UE4.Assets.Exports;
using CUE4Parse.UE4.Objects.UObject;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using Newtonsoft.Json.Linq;
using static Program;

// A cooked usage bit can identify a missing permutation, but cannot prove the
// renderer loaded it. Only bridge opaque global BaseColor/Normal/ORM instances.
static class MaterialFit {
    public record Slot(string material,string parent,string status,bool bridge,int? dyeChannel=null,string? colorParam=null);
    public record Policy(string mesh,string slot,bool hideHair,Slot[] slots);
    static string? DetectColorParam(CUE4Parse.UE4.Assets.Exports.UObject? mi){
        for(int i=0;i<6&&mi!=null;i++){
            if(mi.ExportType=="MaterialInstanceConstant"){
                foreach(var prop in mi.Properties.Where(t=>t.Name.Text=="VectorParameterValues")){
                    foreach(var p in JArray.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(prop.Tag))){
                        string pn=(string?)p["ParameterInfo"]?["Name"]??"";
                        if(System.Text.RegularExpressions.Regex.IsMatch(pn,@"(Primary|Secondary|Trim|Accent|Dye|Pigment|Tint|BaseColor|ArmorTint)",System.Text.RegularExpressions.RegexOptions.IgnoreCase))
                            return pn;
                    }
                }
                mi=mi.GetOrDefault<FPackageIndex>("Parent")?.ResolvedObject?.Object?.Value;
            }else break;
        }
        return null;
    }
    static Slot Inspect(FPackageIndex? reference,int slotIdx,FitOverrides.DyeSlot? dyeOverride){
        string name="",path="";
        var miRoot=reference?.ResolvedObject?.Object?.Value;
        string? detectedParam=dyeOverride?.colorParam is {Length:>0} cp ? cp : DetectColorParam(miRoot);
        int? dyeCh=dyeOverride?.channel is >0 ? dyeOverride.channel : (detectedParam!=null ? ((slotIdx%4)+1) : null);
        Slot Keep(string reason)=>new(name,path,reason,false,dyeCh,detectedParam);
        try {
            var mi=miRoot;
            if(mi==null)return Keep("Unresolved material");
            name=mi.GetPathName().Split('.')[0];
            var textures=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            bool safe=true;
            for(int i=0;i<12&&mi!=null;i++){
                path=mi.GetPathName().Split('.')[0];
                if(mi.ExportType=="Material"){
                    if(mi.GetOrDefault<bool>("bUsedWithMorphTargets"))return Keep("Morph usage enabled");
                    if(i==0)return Keep("Review shader · raw material lacks morph usage");
                    if(!safe||!mi.GetOrDefault<bool>("bUsedWithSkeletalMesh")||
                        mi.Properties.Any(t=>t.Name.Text is "BlendMode" or "ShadingModel" or "MaterialDomain" or "bUseMaterialAttributes")||
                        !textures.Contains("BaseColor")||textures.Except(["BaseColor","Normal","ORM"],StringComparer.OrdinalIgnoreCase).Any())
                        return Keep("Review shader · no safe match");
                    return new(name,path,"JBM shader when active",true,dyeCh,detectedParam);
                }
                if(mi.ExportType!="MaterialInstanceConstant")break;
                if(mi.GetOrDefault<bool>("bHasStaticPermutationResource"))safe=false;
                foreach(var prop in mi.Properties.Where(t=>t.Name.Text=="TextureParameterValues")){
                    foreach(var p in JArray.Parse(Newtonsoft.Json.JsonConvert.SerializeObject(prop.Tag))){
                        if((string?)p["ParameterInfo"]?["Association"]!="EMaterialParameterAssociation::GlobalParameter"||
                            (string?)p["ParameterValue"]?["ObjectPath"]==null)safe=false;
                        textures.Add((string?)p["ParameterInfo"]?["Name"]??"");
                    }
                }
                mi=mi.GetOrDefault<FPackageIndex>("Parent")?.ResolvedObject?.Object?.Value;
            }
        }catch(Exception){return Keep("Review shader · unreadable parent");}
        return Keep("Review shader · unresolved parent");
    }
    public static Policy Analyze(USkeletalMesh mesh,bool hide,string? slotOverride=null,FitOverrides.DyeSlot[]? dyeOverrides=null){
        string slot=slotOverride is "Head" or "Torso" or "Legs"?slotOverride:AutoFit.Rig(mesh).slot;
        Require(slot is "Head" or "Torso" or "Legs","Unsupported JBM policy slot: "+slot);
        Require(!hide||slot=="Head","Hair suppression requires a head mesh");
        var bySlot=dyeOverrides?.ToDictionary(d=>d.slot)??new Dictionary<int,FitOverrides.DyeSlot>();
        return new(mesh.GetPathName().Split('.')[0],slot,hide,mesh.SkeletalMaterials.Select((s,i)=>Inspect(s.MaterialInterface,i,bySlot.GetValueOrDefault(i))).ToArray());
    }
    public static bool Write(string file,string toc,List<Policy> meshes){
        Require(meshes.Count is >0 and <=128,"Invalid policy mesh count");
        Require(new FileInfo(toc).Length<=16L*1024*1024,"Container .utoc exceeds JBM 16 MiB .jbmfit verification limit");
        var bytes=System.Text.Json.JsonSerializer.SerializeToUtf8Bytes(new{schema=1,tocSha256=Hash(toc),meshes});
        Require(bytes.Length<=1024*1024,"Too many material slots for JBM policy");
        if(File.Exists(file))Require(bytes.SequenceEqual(File.ReadAllBytes(file)),"Inconsistent armour policy across mounts");
        else File.WriteAllBytes(file,bytes);
        return true;
    }
}