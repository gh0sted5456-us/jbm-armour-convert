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
    static string InferSlot(string text){
        if(Regex.IsMatch(text,@"(?:^|[_/])(CAPE|CLOAK)(?:[_0-9]|$)",RegexOptions.IgnoreCase))return "Other";
        if(Regex.IsMatch(text,@"(?:^|[_/]|FULL|GREAT|WAR|ROYAL|IRON|STEEL|DRAGON|RUNE|TORVA)(HEAD|HELM|HELMET|HOOD|MASK|HAT|COIF|CROWN|CIRCLET|TIARA|FEATHERBAND)(?:[_0-9]|$)",RegexOptions.IgnoreCase))return "Head";
        if(Regex.IsMatch(text,@"(?:^|[_/]|PLATE|CHAIN|LEATHER|ROBE|BATTLE)(LEGS|LEG|LEGGINGS|PANTS|CHAPS|GREAVES|SKIRT|BOTTOMS|TROUSERS|LOWERHALF|LOWER|TASSETS)(?:[_0-9]|$)",RegexOptions.IgnoreCase))return "Legs";
        if(Regex.IsMatch(text,@"(?:^|[_/]|PLATE|CHAIN|LEATHER|ROBE|BATTLE)(BODY|TORSO|CHEST|CHESTPLATE|CUIRASS|TUNIC|TOP|ROBETOP|UPPERHALF|UPPER|HAUBERK|CORSET|DRESS)(?:[_0-9]|$)",RegexOptions.IgnoreCase))return "Torso";
        return "Other";
    }
    static char InferSex(string text){
        bool f=Regex.IsMatch(text,@"(?:^|[_/])(F|Female|Femme)(?:[_0-9]|$)",RegexOptions.IgnoreCase);
        bool m=Regex.IsMatch(text,@"(?:^|[_/])(M|Male)(?:[_0-9]|$)",RegexOptions.IgnoreCase);
        return f&&!m?'F':m&&!f?'M':'?';
    }
    public static (char sex,string slot) Rig(USkeletalMesh mesh){
        var name=mesh.Skeleton?.ResolvedObject?.Name.Text??"";
        string meshName=mesh.Name,meshPath=mesh.GetPathName().Split('.')[0];
        // Check universal player body skeleton FIRST (SKEL_F_MED_Body_A_01 / SKEL_M_MED_Body_A_01) before generic _BODY_ regex,
        // because Legs & Head armors frequently rig directly to the full player body skeleton!
        var bodySkel=Regex.Match(name,@"^SKEL_([FM])_MED_Body_A_01$",RegexOptions.IgnoreCase);
        if(!bodySkel.Success){
            var m=Regex.Match(name,@"^SKEL_([FM])_MED_(BODY|LEGS|HEAD|UPPERHALF|LOWERHALF)_",RegexOptions.IgnoreCase);
            if(m.Success)return (char.ToUpperInvariant(m.Groups[1].Value[0]),m.Groups[2].Value.ToUpperInvariant() switch{"BODY" or "UPPERHALF"=>"Torso","LEGS" or "LOWERHALF"=>"Legs",_=>"Head"});
        }
        char sex=bodySkel.Success?char.ToUpperInvariant(bodySkel.Groups[1].Value[0]):InferSex(meshName);
        if(sex=='?')sex=InferSex(name);
        if(sex=='?')sex=InferSex(meshPath);
        string slot=InferSlot(meshName);
        if(slot=="Other")slot=InferSlot(name);
        if(slot=="Other")slot=InferSlot(meshPath);
        return sex!='?'&&slot!="Other"?(sex,slot):('?',"Other");
    }
    public static void Check(USkeletalMesh mesh,byte[] raw,bool hasUbulk=false){
        string path=mesh.GetPathName().Split('.')[0];
        Require(Regex.IsMatch(path,@"^/Game/[A-Za-z0-9_/]{1,220}$")&&Path.GetFileName(path)==mesh.Name,"Unsupported package path");
        Require(Rig(mesh).sex!='?'&&ArmourIndex.Supports(mesh),"No compatible JBM override rig");
        Require(!hasUbulk&&mesh.LODModels is {Length:>=1 and <=8},"Streamed or unsupported LOD count");
        Require(mesh.MorphTargets is not {Length:>0},"Existing morphs require a merge");
        foreach(var lod in mesh.LODModels!)
            Require(lod.NumVertices is >0 and <=250000&&lod.Sections is {Length:>0},"Unsupported geometry");
        var slots=Slots(mesh);
        Require(slots.Length is >0 and <=32&&slots.All(s=>Regex.IsMatch(s,@"^/[A-Za-z0-9_]+/[A-Za-z0-9_/]+/[A-Za-z0-9_]+$")&&!Regex.IsMatch(s,@"(Nude|Naked|BareSkin|MI_Skin|MI_Body_|MI_Face)",RegexOptions.IgnoreCase)),"Unsupported or embedded body materials");
        var zen=new MeshSwap.Zen(raw);
        zen.Validate();
        var (_,data,_)=Fighter.ReadSkelMesh(raw);
        var layout=new InlineLayout(data,mesh);
        Require(layout.LodCount==mesh.LODModels!.Length&&BitConverter.ToInt32(data,layout.Materials)==slots.Length
            &&BitConverter.ToInt32(data,layout.Header)<0,"Different inline mesh layout");
        if(layout.Tolerance>=0){
            float tol=BitConverter.ToSingle(data,layout.Tolerance);
            Require(float.IsFinite(tol)&&tol>=0,"Different inline mesh layout");
        }
        Require(layout.Count==mesh.ReferenceSkeleton.FinalRefBoneInfo.Length,"Skeleton bone count mismatch");
        for(int l=0;l<layout.LodCount;l++){
            Require(layout.Lods[l].Palettes.Length==mesh.LODModels[l].Sections!.Length&&BitConverter.ToInt32(data,layout.Lods[l].Compressed)==0,"LOD section or morph layout mismatch");
        }
        for(int i=0;i<slots.Length;i++){
            int idx=BitConverter.ToInt32(data,layout.Materials+4+44*i);
            Require(idx<0,"Unsupported material imports");
        }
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
        readonly FitOverrides overrides=FitOverrides.Load();
        public record Result(string Donor,byte[][] MorphPayloads,byte[] NewSkelMesh,string[] Morphs,byte[][][] Positions,ArmourMotion.Binding? Motion,bool HasNeutralEdit,V[][] ExpectedPoints);
        public Result Write(string tree,DefaultFileProvider src,Piece piece,bool moving,int number){
            var key=Key(piece.Path);
            var original=src.LoadPackageObject<USkeletalMesh>(key);
            var raw=src.Files[key+".uasset"].Read();
            Check(original,raw,src.Files.ContainsKey(key+".ubulk"));
            Require(Rig(original)==(piece.Sex,piece.Slot),"Rig changed after scan");
            var lods=original.LODModels!;
            int lodCount=lods.Length;
            var sex=piece.Sex;
            if(!bodies.TryGetValue(sex,out var basis)){
                var reference=new Reference(input,sex=='M');
                bodies[sex]=basis=(reference,new Surface(reference.Points,reference.Faces));
            }
            var (names,data,subExports)=Fighter.ReadSkelMesh(raw);
            var lodPoints=new V[lodCount][];
            var lodFaces=new Triangle[lodCount][];
            var lodSections=new int[lodCount][];
            var lodHits=new Hit[lodCount][];
            var lodDeltas=new Dictionary<string,V[]>[lodCount];
            for(int l=0;l<lodCount;l++){
                var lod=lods[l];
                var xyz=Proof.Points(lod);
                var faces=Proof.Faces(lod);
                var sections=Enumerable.Repeat(-1,xyz.Length).ToArray();
                for(int i=0;i<lod.Sections!.Length;i++){
                    var section=lod.Sections[i];
                    Array.Fill(sections,i,(int)section.BaseVertexIndex,(int)section.NumVertices);
                }
                Require(!sections.Contains(-1)&&xyz.All(p=>float.IsFinite(p.LengthSquared())&&p.Length()<600),"Invalid skeletal mesh bounds or sections");
                lodPoints[l]=xyz;lodFaces[l]=faces;lodSections[l]=sections;
            }
            bool neutralEdited=overrides.ApplyNeutral(piece.Path,data,original,lodPoints,lodFaces);
            for(int l=0;l<lodCount;l++){
                var lod=lods[l];
                var xyz=lodPoints[l];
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
                var regions=MorphRules.Sample(original,lod);
                foreach(var (name,field) in basis.body.Morphs){
                    if(MorphRules.IsM465Morph(name,sex)){
                        if(MorphRules.TryTransferM465(name,sex,basis.body.Points,field,fitted,regions,out var m465,basis.body.Morphs))
                            deltas.Add(name,m465);
                        continue;
                    }
                    var movement=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
                    MorphRules.Apply(name,sex,regions,movement);
                    if(movement.Any(x=>x.LengthSquared()>1e-6f))deltas.Add(name,movement);
                }
                lodHits[l]=hits;lodDeltas[l]=deltas;
            }
            overrides.ApplyMorphs(piece.Path,lodPoints,lodFaces,lodDeltas);
            var morphNames=lodDeltas[0].Keys.ToArray();
            Require(morphNames.Length>0,"No morph influence on "+piece.Path);
            ArmourMotion.Binding? motion=null;
            if(moving&&lods[0].Sections!.Any(s=>s.CorrespondClothAssetIndex<0)){
                try{(names,data,motion)=ArmourMotion.ExtendMulti(input,sex,piece.Slot=="Legs",names,data,lodHits,lods,mesh:original);}
                catch(Exception ex){throw new InvalidDataException("Jiggle unavailable for "+original.Name+". "+ex.Message,ex);}
            }
            var (morphPayloads,newSkelMesh)=Fighter.BuildMorphData(data,original,lodPoints,lodFaces,lodSections,morphNames,lodDeltas,subExports,motion?.Names.Length??0);
            string dest=$"/Game/JBM/AutoFit/Part{number:D4}/__JBM_DONOR_{number:D4}";
            Fighter.WriteNameDonor(tree,dest,names,morphNames);
            var positions=new byte[lodCount][][];
            for(int l=0;l<lodCount;l++){
                int nv=lodPoints[l].Length;
                positions[l]=morphNames.Select(m=>lodDeltas[l].TryGetValue(m,out var v)?Quantized(v):PositionHash(new int[nv*3])).ToArray();
            }
            return new(dest,morphPayloads,newSkelMesh,morphNames,positions,motion,neutralEdited,lodPoints);
        }
    }
    public static object Verify(DefaultFileProvider src,DefaultFileProvider output,Piece piece,Fit.Result fit,MaterialFit.Policy policy,byte[] expected){
        var k=Key(piece.Path);
        Require(output.Files[k+".uasset"].Read().SequenceEqual(expected),"Mesh chunk readback failed");
        var old=src.LoadPackageObject<USkeletalMesh>(k);
        var actual=output.LoadPackageObject<USkeletalMesh>(k);
        var pkg=(IoPackage)output.LoadPackage(k);
        var oldPkg=(IoPackage)src.LoadPackage(k);
        Require(pkg.Name==piece.Path&&actual.Name==old.Name&&Slots(actual).SequenceEqual(Slots(old))&&
            actual.Skeleton!.ResolvedObject!.GetPathName()==old.Skeleton!.ResolvedObject!.GetPathName()&&
            actual.PhysicsAsset?.ResolvedObject?.GetPathName()==old.PhysicsAsset?.ResolvedObject?.GetPathName()&&
            pkg.ExportMap.Length==oldPkg.ExportMap.Length+fit.Morphs.Length,"Mesh identity, materials, or sub-exports changed");
        Require(actual.LODModels!.Length==old.LODModels!.Length,"LOD count changed");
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
        Require(actual.MorphTargets!.Select(m=>m.ResolvedObject!.Name.Text).SequenceEqual(fit.Morphs),"Invalid morph target list");
        for(int l=0;l<actual.LODModels.Length;l++){
            var lod=actual.LODModels[l];
            var oldLod=old.LODModels[l];
            var actualPts=Proof.Points(lod);
            bool ptsOk=fit.HasNeutralEdit
                ? actualPts.Length==fit.ExpectedPoints[l].Length&&actualPts.Zip(fit.ExpectedPoints[l],V.Distance).Max()<1e-4f
                : actualPts.SequenceEqual(Proof.Points(oldLod));
            Require(ptsOk&&Proof.Faces(lod).SequenceEqual(Proof.Faces(oldLod))&&
                lod.Sections!.Select(s=>s.CorrespondClothAssetIndex).SequenceEqual(oldLod.Sections!.Select(s=>s.CorrespondClothAssetIndex)),"Neutral mesh or cloth binding changed in LOD "+l);
            var gpu=lod.MorphTargetVertexInfoBuffers!;
            Require(gpu.BatchesPerMorph.Length==fit.Morphs.Length&&(l>0||gpu.BatchesPerMorph.All(n=>n>0)),"Invalid morph batches in LOD "+l);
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
                Require(PositionHash(positions).SequenceEqual(fit.Positions[l][i]),$"Incorrect morph offsets for {fit.Morphs[i]} in LOD {l}");
            }
        }
        foreach(var entry in pkg.ImportMap.Where(e=>e.IsPackageImport)){
            var link=entry.AsPackageImportRef;
            var dep=pkg.ImportedPackages.Value[link.ImportedPackageIndex];
            Require(dep!=null&&dep.ExportMap.Any(x=>x.PublicExportHash==pkg.ImportedPublicExportHashes![link.ImportedPublicExportHashIndex]),"Missing dependency for "+actual.Name);
        }
        return new {policy,original=MeshReport.Describe(old),converted=MeshReport.Describe(actual),motionVertices=fit.Motion?.Vertices??0};
    }
}
