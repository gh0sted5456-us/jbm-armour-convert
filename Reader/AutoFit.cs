using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Text.RegularExpressions;
using V=System.Numerics.Vector3;
using static Program;

// The index validates the rig. Always sample morphs at the mod's own vertices.
// A shared skeleton never licenses copying a different garment's delta indices.
static class AutoFit {
    public record Piece(string Stem,string Path,char Sex,string Slot);
    public static string Key(string path)=>"RSDragonwilds/Content/"+path[6..];
    static string[] Slots(USkeletalMesh mesh)=>mesh.SkeletalMaterials.Select(s=>s.MaterialInterface!.ResolvedObject!.GetPathName().Split('.')[0]).ToArray();
    public static (char sex,string slot) Rig(USkeletalMesh mesh){
        var name=mesh.Skeleton?.ResolvedObject?.Name.Text??"";
        var m=Regex.Match(name,@"^SKEL_([FM])_MED_(BODY|LEGS|HEAD)_");
        return m.Success?(m.Groups[1].Value[0],m.Groups[2].Value switch{"BODY"=>"Torso","LEGS"=>"Legs",_=>"Head"}):('?',"Other");
    }
    public static void Check(USkeletalMesh mesh,byte[] raw){
        string path=mesh.GetPathName().Split('.')[0];
        Require(Regex.IsMatch(path,@"^/Game/[A-Za-z0-9_/]{1,220}$")&&Path.GetFileName(path)==mesh.Name,"Unsupported package path");
        Require(Rig(mesh).sex!='?'&&ArmourIndex.Supports(mesh),"No compatible JBM override rig");
        Require(mesh.LODModels is {Length:1},"Multiple or streamed LODs");
        Require(mesh.MorphTargets is not {Length:>0},"Existing morphs require a merge");
        var lod=mesh.LODModels![0];
        Require(lod.NumVertices is >0 and <=100000&&lod.Sections is {Length:>0}&&lod.Sections.All(s=>s.CorrespondClothAssetIndex<0),"Cloth or unsupported geometry");
        var slots=Slots(mesh);
        Require(slots.Length is >0 and <=32&&slots.All(s=>Regex.IsMatch(s,@"^/Game/[A-Za-z0-9_/]+/MI_[A-Za-z0-9_]+$")&&!Regex.IsMatch(s,@"(Nude|Naked|BareSkin|MI_Skin|MI_Body_|MI_Face)",RegexOptions.IgnoreCase)),"Unsupported or embedded body materials");
        new MeshSwap.Zen(raw).Validate();
        var (_,data)=Fighter.Read(raw,BitConverter.ToInt32(raw,60)-2);
        var unique=slots.Distinct().Order(StringComparer.Ordinal).ToArray();
        var layout=new InlineLayout(data);
        Require(BitConverter.ToSingle(data,layout.Tolerance)==20&&BitConverter.ToInt32(data,layout.Materials)==slots.Length
            &&BitConverter.ToInt32(data,layout.Header)==-(2*unique.Length+5)&&BitConverter.ToInt32(data,data.Length-114)==0,"Different inline mesh layout");
        Require(layout.Count==mesh.ReferenceSkeleton.FinalRefBoneInfo.Length&&layout.Palettes.Length==lod.Sections!.Length,"Skeleton or section count mismatch");
        for(int i=0;i<slots.Length;i++)Require(BitConverter.ToInt32(data,layout.Materials+4+44*i)==-2-Array.IndexOf(unique,slots[i]),"Unsupported material imports");
    }
    static byte[] PositionHash(int[] values)=>System.Security.Cryptography.SHA256.HashData(System.Runtime.InteropServices.MemoryMarshal.AsBytes(values.AsSpan()));
    static byte[] Quantized(V[] offsets){
        int[] data=new int[offsets.Length*3];
        for(int i=0;i<offsets.Length;i++)for(int j=0;j<3;j++)
            data[i*3+j]=checked((int)MathF.Round(offsets[i][j]/MorphStream.Precision));
        return PositionHash(data);
    }
    public sealed class Fit(string input,USkeletalMesh vanilla) {
        readonly Dictionary<char,(Reference body,Surface surface)> bodies=new();
        public record Result(string Donor,string[] Morphs,byte[][] Positions,ArmourMotion.Binding? Motion);
        public Result Write(string tree,DefaultFileProvider src,Piece piece,bool moving,int number){
            var key=Key(piece.Path);
            var original=src.LoadPackageObject<USkeletalMesh>(key);
            var raw=src.Files[key+".uasset"].Read();
            Check(original,raw);
            Require(Rig(original)==(piece.Sex,piece.Slot),"Rig changed after scan");
            var lod=original.LODModels!.Single();
            var xyz=Proof.Points(lod);
            var faces=Proof.Faces(lod);
            var sections=Enumerable.Repeat(-1,xyz.Length).ToArray();
            for(int i=0;i<lod.Sections!.Length;i++){
                var section=lod.Sections[i];
                Array.Fill(sections,i,(int)section.BaseVertexIndex,(int)section.NumVertices);
            }
            Require(!sections.Contains(-1)&&xyz.All(p=>float.IsFinite(p.LengthSquared())&&p.Length()<600),"Invalid skeletal mesh bounds or sections");
            var sex=piece.Sex;
            if(!bodies.TryGetValue(sex,out var basis)){
                var reference=new Reference(input,sex=='M');
                bodies[sex]=basis=(reference,new Surface(reference.Points,reference.Faces));
            }
            var deltas=new Dictionary<string,V[]>();
            var fitted=xyz;
            if(sex=='F'){
                var correction=Fighter.Standard(xyz,vanilla.LODModels![0],input,basis.body,xyz.Length);
                if(correction.Any(v=>v.LengthSquared()>1e-6f)){
                    deltas["JBM_F_StandardShape"]=correction;
                    fitted=xyz.Zip(correction,V.Add).ToArray();
                }
            }
            var hits=fitted.Select(basis.surface.Near).ToArray();
            foreach(var (name,field) in basis.body.Morphs){
                var movement=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
                if(movement.Any(x=>x.LengthSquared()>1e-6f))deltas.Add(name,movement);
            }
            Require(deltas.Count>0,"No morph influence on "+piece.Path);
            var (names,data)=Fighter.Read(raw,BitConverter.ToInt32(raw,60)-2);
            ArmourMotion.Binding? motion=null;
            if(moving){
                try{(names,data,motion)=ArmourMotion.Extend(input,sex,piece.Slot=="Legs",names,data,hits,lod);}
                catch(Exception ex){throw new InvalidDataException("Jiggle unavailable for "+original.Name+". "+ex.Message,ex);}
            }
            string dest=$"/Game/JBM/AutoFit/Part{number:D4}/"+original.Name;
            Fighter.Mesh(tree,dest,sex,names,data,xyz,faces,sections,deltas,false,Slots(original),original.Skeleton!.ResolvedObject!.GetPathName().Split('.')[0]);
            return new(dest,deltas.Keys.ToArray(),deltas.Values.Select(Quantized).ToArray(),motion);
        }
    }
    public static object Verify(DefaultFileProvider src,DefaultFileProvider output,Piece piece,Fit.Result fit,byte[] expected){
        var k=Key(piece.Path);
        Require(output.Files[k+".uasset"].Read().SequenceEqual(expected),"Mesh chunk readback failed");
        var old=src.LoadPackageObject<USkeletalMesh>(k);
        var actual=output.LoadPackageObject<USkeletalMesh>(k);
        var pkg=(IoPackage)output.LoadPackage(k);
        Require(pkg.Name==piece.Path&&actual.Name==old.Name&&Slots(actual).SequenceEqual(Slots(old))&&
            actual.Skeleton!.ResolvedObject!.GetPathName()==old.Skeleton!.ResolvedObject!.GetPathName(),"Mesh identity or materials changed");
        var lod=actual.LODModels!.Single();
        Require(Proof.Points(lod).SequenceEqual(Proof.Points(old.LODModels!.Single()))&&Proof.Faces(lod).SequenceEqual(Proof.Faces(old.LODModels!.Single())),"Neutral mesh changed");
        Require(actual.ReferenceSkeleton.FinalRefBoneInfo.Length==old.ReferenceSkeleton.FinalRefBoneInfo.Length+(fit.Motion?.Names.Length??0),"Motion bone count changed");
        var originalBones=old.ReferenceSkeleton.FinalRefBoneInfo;
        var bones=actual.ReferenceSkeleton.FinalRefBoneInfo;
        Require(originalBones.Select(b=>(b.Name.Text,b.ParentIndex)).SequenceEqual(
            bones.Take(originalBones.Length).Select(b=>(b.Name.Text,b.ParentIndex))),"Source bone hierarchy changed");
        if(fit.Motion is {} motion){
            Require(bones.Skip(originalBones.Length).Select(b=>b.Name.Text).SequenceEqual(motion.Names)&&
                bones.Skip(originalBones.Length).All(b=>b.ParentIndex>=0&&b.ParentIndex<originalBones.Length),"Motion hierarchy changed");
            motion.Check(actual);
        }
        var gpu=lod.MorphTargetVertexInfoBuffers!;
        Require(actual.MorphTargets!.Select(m=>m.ResolvedObject!.Name.Text).SequenceEqual(fit.Morphs)&&gpu.BatchesPerMorph.Length==fit.Morphs.Length&&gpu.BatchesPerMorph.All(n=>n>0),"Invalid morph batches");
        Require(gpu.PositionPrecision==MorphStream.Precision,"Unexpected morph precision");
        for(int i=0;i<fit.Morphs.Length;i++){
            int[] positions=new int[3*lod.NumVertices];
            int last=-1;
            for(int j=0;j<gpu.BatchesPerMorph[i];j++){
                var batch=gpu.MorphData[gpu.BatchStartOffsetPerMorph[i]+j];
                foreach(var d in batch.QuantizedDelta){
                    int v=checked((int)d.Index);
                    Require(v>last&&v<lod.NumVertices,"Invalid GPU morph index");
                    last=v;
                    positions[3*v]=(int)(d.Position.X+batch.PositionMin.X);
                    positions[3*v+1]=(int)(d.Position.Y+batch.PositionMin.Y);
                    positions[3*v+2]=(int)(d.Position.Z+batch.PositionMin.Z);
                }
            }
            Require(PositionHash(positions).SequenceEqual(fit.Positions[i]),"Incorrect morph offsets for "+fit.Morphs[i]);
        }
        foreach(var entry in pkg.ImportMap.Where(e=>e.IsPackageImport)){
            var link=entry.AsPackageImportRef;
            var dep=pkg.ImportedPackages.Value[link.ImportedPackageIndex];
            Require(dep!=null&&dep.ExportMap.Any(x=>x.PublicExportHash==pkg.ImportedPublicExportHashes![link.ImportedPublicExportHashIndex]),"Missing dependency for "+actual.Name);
        }
        return new {original=MeshReport.Describe(old),converted=MeshReport.Describe(actual),motionVertices=fit.Motion?.Vertices??0};
    }
}
