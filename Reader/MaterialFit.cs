using CUE4Parse.UE4.Assets.Exports;
using CUE4Parse.UE4.Objects.UObject;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using Newtonsoft.Json.Linq;
using static Program;

// A cooked usage bit can identify a missing permutation, but cannot prove the
// renderer loaded it. Only bridge opaque global BaseColor/Normal/ORM instances.
static class MaterialFit {
    public record Slot(string material,string parent,string status,bool bridge);
    public record Policy(string mesh,string slot,bool hideHair,Slot[] slots);
    static Slot Inspect(FPackageIndex? reference){
        string name="",path="";
        Slot Keep(string reason)=>new(name,path,reason,false);
        try {
            var mi=reference?.ResolvedObject?.Object?.Value;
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
                    return new(name,path,"JBM shader when active",true);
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
    public static Policy Analyze(USkeletalMesh mesh,bool hide,string? slotOverride=null){
        string slot=slotOverride is "Head" or "Torso" or "Legs"?slotOverride:AutoFit.Rig(mesh).slot;
        Require(slot is "Head" or "Torso" or "Legs","Unsupported JBM policy slot: "+slot);
        Require(!hide||slot=="Head","Hair suppression requires a head mesh");
        return new(mesh.GetPathName().Split('.')[0],slot,hide,mesh.SkeletalMaterials.Select(s=>Inspect(s.MaterialInterface)).ToArray());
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