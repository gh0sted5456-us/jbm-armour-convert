using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Program;

// UE 5.6 inline Tiko mesh packages only. Reuse the existing package, export
// identity and texture/material/skeleton imports. No new package IDs.
static class MeshSwap {
    internal sealed class Zen(byte[] bytes) {
        public int At(int index)=>BitConverter.ToInt32(bytes,4*index);
        public int Count=>At(15);
        public int NamesEnd=>76+10*Count+At(16);
        public int Length(int index)=>System.Buffers.Binary.BinaryPrimitives.ReadUInt16BigEndian(
            bytes.AsSpan(76+Count*8+2*index));
        public int Tail=>NamesEnd-Length(Count-1)-Length(Count-2);
        public void Validate(){
            Require(At(0)==0 && Count is >2 and <512 && At(2)==Count-1 && At(1)<bytes.Length &&
                At(13)==At(9)&&At(14)==At(9)&&At(6)==((NamesEnd+7)&~7)+48 &&
                Enumerable.Range(0,Count).All(i=>Length(i) is >0 and <256) &&
                Enumerable.Range(0,Count).Sum(Length)==At(16),"Unsupported Zen mesh header");
        }
    }
    internal static byte[] Replace(byte[] original,byte[] converted,string name,string path){
        var a=new Zen(original);var b=new Zen(converted);
        a.Validate();b.Validate();
        Require(a.At(9)-a.At(8)==72 && b.At(9)-b.At(8)>72 && (b.At(9)-b.At(8))%72==0 &&
            b.At(8)-b.At(6)==a.At(8)-a.At(6)+16 &&
            original.AsSpan(a.Tail,a.NamesEnd-a.Tail).SequenceEqual(Encoding.ASCII.GetBytes(name+path)) &&
            original.AsSpan(76+10*a.Count,a.Tail-76-10*a.Count).SequenceEqual(
                converted.AsSpan(76+10*b.Count,a.Tail-76-10*a.Count)),"Incompatible morph donor "+path);
        // Keep all indices of the donor. Its final two names are the mesh and package.
        using var stream=new MemoryStream();
        using var w=new BinaryWriter(stream);
        int chars=b.At(16)+a.NamesEnd-a.Tail-(b.NamesEnd-b.Tail);
        w.Write(converted,0,64);w.Write(chars);w.Write(converted,68,8);
        w.Write(converted,76,(b.Count-2)*8);w.Write(original,76+(a.Count-2)*8,16);
        w.Write(converted,76+b.Count*8,(b.Count-2)*2);w.Write(original,76+a.Count*10-4,4);
        w.Write(converted,76+b.Count*10,b.Tail-76-b.Count*10);w.Write(original,a.Tail,a.NamesEnd-a.Tail);
        int pad=(int)((8-stream.Position%8)%8);
        w.Write((long)pad);w.Write(new byte[pad]);
        w.Write(converted,b.At(6)-40,40);
        int shift=(int)stream.Position-b.At(6);
        // Original import indices followed by the two MorphTarget script imports.
        w.Write(original,a.At(6),a.At(8)-a.At(6));
        w.Write(converted,b.At(8)-16,b.At(12)-b.At(8)+16);
        w.Write(original,a.At(12),a.At(1)-a.At(12));
        int header=(int)stream.Position;
        w.Write(converted,b.At(1),converted.Length-b.At(1));
        stream.Position=4;w.Write(header);
        for(int i=6;i<=14;i++){stream.Position=4*i;w.Write(b.At(i)+shift);}
        stream.Position=b.At(9)+shift-16;
        w.Write(original,a.At(9)-16,16); // public export hash, flags, filter
        var result=stream.ToArray();new Zen(result).Validate();
        Fighter.ValidateMorphOwners(result,(b.At(9)-b.At(8))/72-1,path);
        Require(result.AsSpan().IndexOf("/Game/JBM/"u8)<0,"Unexpected external JBM reference");
        return result;
    }
    public static void Run(string work,string code,DefaultFileProvider src,DefaultFileProvider donor,DefaultFileProvider? output){
        var raw=Path.Combine(work,"raw");
        using var manifest=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(raw,"manifest.json")));
        var chunks=manifest.RootElement.GetProperty("chunk_paths").EnumerateObject().ToDictionary(e=>e.Value.GetString()!,e=>e.Name);
        Dictionary<string,string> pairs=new();
        if(code=="FighterTorso"){
            foreach(var body in new[]{"Female","Male"}){
                char s=body[0];
                pairs[$"/Game/Mods/TikoOSRS/Armour/FighterTorso/{s}_MED/SK_{s}_MED_BODY_FighterTorso"]=
                    $"/Game/JBM/Providers/v1/{body}/Armor/JACFighter/v1/SK_{s}_MED_BODY_JACFighter";
            }
        }else{
            using var info=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(work,"assets.json")));
            pairs=info.RootElement.GetProperty("meshes").Deserialize<Dictionary<string,string>>()!;
        }
        Require(pairs.Count>=2 && pairs.Count%2==0 && pairs.Count<=(code=="FighterTorso"?2:code=="Ahrims"?12:code=="MetalArmour"||code=="DragonArmour"?6:4),"Incomplete replacement map");
        var comparisons=new List<object>();
        foreach(var (key,value) in pairs){
            Require(Regex.IsMatch(key,@"^/Game/Mods/TikoOSRS/Armour/\w+/[FM]_MED/SK_[FM]_MED_(BODY|LEGS|HEAD)_\w+$") &&
                value.StartsWith("/Game/JBM/Providers/v1/"),"Invalid replacement path");
            string k="RSDragonwilds/Content/"+key[6..],d="RSDragonwilds/Content/"+value[6..];
            string chunk=chunks["../../../"+k+".uasset"];
            Require(Regex.IsMatch(chunk,"^[a-f0-9]{16}00000001$"),"Invalid mesh chunk");
            var path=Path.Combine(raw,"chunks",chunk);
            var original=src.Files[k+".uasset"].Read();
            var converted=donor.Files[d+".uasset"].Read();
            var patched=Replace(original,converted,Path.GetFileName(key),key);
            if(output==null){
                Require(File.ReadAllBytes(path).SequenceEqual(original),"Unexpected source mesh bytes");
                File.WriteAllBytes(path,patched);
                continue;
            }
            Require(output.Files[k+".uasset"].Read().SequenceEqual(patched),"Incorrect replacement bytes");
            var old=src.LoadPackageObject<USkeletalMesh>(k);
            var actual=output.LoadPackageObject<USkeletalMesh>(k);
            var target=donor.LoadPackageObject<USkeletalMesh>(d);
            comparisons.Add(new {original=MeshReport.Describe(old),converted=MeshReport.Describe(actual)});
            var pkg=(IoPackage)output.LoadPackage(k);
            Require(pkg.Name==key && actual.Name==old.Name && actual.Skeleton!.ResolvedObject!.GetPathName()==old.Skeleton!.ResolvedObject!.GetPathName(),"Wrong mesh identity or skeleton");
            string[] Slots(USkeletalMesh mesh)=>mesh.SkeletalMaterials.Select(m=>m.MaterialInterface!.ResolvedObject!.GetPathName()).ToArray();
            Require(Slots(actual).SequenceEqual(Slots(old)),"Material binding changed "+key);
            var lod=actual.LODModels!.Single();
            Require(Proof.Points(lod).SequenceEqual(Proof.Points(old.LODModels!.Single()))&&
                Proof.Faces(lod).SequenceEqual(Proof.Faces(old.LODModels!.Single())),"Neutral geometry changed");
            string[] Targets(USkeletalMesh m)=>m.MorphTargets!.Select(x=>x.ResolvedObject!.Name.Text).ToArray();
            var targets=Targets(actual);
            Require(targets.Length>0&&targets.SequenceEqual(Targets(target))&&
                lod.MorphTargetVertexInfoBuffers!.BatchesPerMorph.SequenceEqual(target.LODModels!.Single().MorphTargetVertexInfoBuffers!.BatchesPerMorph),"Morph mismatch");
            var joints=target.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text).Where(n=>n.StartsWith("JBBB_")).ToArray();
            Require(actual.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text).SequenceEqual(target.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text)),"Changed bone list");
            if(joints.Length>0)Require(ArmourMotion.Weights(actual,joints).SequenceEqual(ArmourMotion.Weights(target,joints)),"Motion binding mismatch");
            foreach(var entry in pkg.ImportMap.Where(e=>e.IsPackageImport)){
                var link=entry.AsPackageImportRef;
                var dep=pkg.ImportedPackages.Value[link.ImportedPackageIndex];
                Require(dep!=null&&dep.ExportMap.Any(x=>x.PublicExportHash==pkg.ImportedPublicExportHashes![link.ImportedPublicExportHashIndex]),"Import failed "+key);
            }
        }
        if(output!=null)MeshReport.Save(work,comparisons,"replacement.json");
        Console.WriteLine($"{code} — {pairs.Count} mesh replacements "+(output==null?"prepared":"verified"));
    }
}
