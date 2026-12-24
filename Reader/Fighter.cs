using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using Newtonsoft.Json;
using V=System.Numerics.Vector3;
using static Program;

// Verified Tiko Fighter Torso 1.0.0 only. Every offset below is tied to these bytes.
static class Fighter {
    const string Core="/Script/CoreUObject", Engine="/Script/Engine";
    internal const string Original="Mods/TikoOSRS/", Local="JBM/JACFit/v1/";
    internal static string Assets(bool standalone)=>standalone?Local:Original;
    const string ItemRoot="/Game/JBM/Items/JACFighter/v1";
    public static void Pin(string stem){
        Require(Hash(stem+".pak")=="75E7144577253917F6DA7312EF5E585B12FB728226A22B0938323751A6B555CD" &&
            Hash(stem+".ucas")=="7B907B769FB01CC6A6130A00FE48164C98A96C48F0A2064A2E0F4500FF39B3B3" &&
            Hash(stem+".utoc")=="B9F5000785F7712B2DCF876FA945EAB70218A59D5FE2B1AE62CFB0E1246E45E8",
            "Unsupported Fighter Torso trio. Expected the pinned original 1.0.0.");
    }

    internal static (string[] names,byte[] body,int subExports) ReadSkelMesh(byte[] zen) {
        var z=new MeshSwap.Zen(zen);
        z.Validate();
        int header=z.At(1),map=z.At(8),end=z.At(9),n=z.Count;
        Require(end>map&&(end-map)%72==0,"Expected at least one Zen export");
        int k=(end-map)/72-1;
        long skelOff=BitConverter.ToInt64(zen,map+k*72),skelSz=BitConverter.ToInt64(zen,map+k*72+8);
        long skelName=BitConverter.ToInt64(zen,map+k*72+16),skelOuter=BitConverter.ToInt64(zen,map+k*72+24);
        Require(skelOuter==-1&&skelName==n-2&&skelOff>=0&&skelSz>0&&skelOff+skelSz==zen.Length-header-4,
            "Expected SkeletalMesh as final Zen export");
        for(int e=0;e<k;e++){
            long off=BitConverter.ToInt64(zen,map+e*72),sz=BitConverter.ToInt64(zen,map+e*72+8);
            long objName=BitConverter.ToInt64(zen,map+e*72+16),outer=BitConverter.ToInt64(zen,map+e*72+24);
            Require(off>=0&&sz>=0&&off+sz<=skelOff&&((int)(objName&0xFFFFFFFF))<n-2&&(outer==-1||(outer>=0&&outer<=k)),
                "Unsupported Zen sub-export layout");
        }
        int used=n-2;
        var names=new string[used];
        int lens=76+n*8,pos=lens+n*2;
        for(int i=0;i<used;i++){
            int len=zen[lens+2*i]*256+zen[lens+2*i+1];
            Require(len is >0 and <256,"Expected short ASCII FName");
            names[i]=System.Text.Encoding.ASCII.GetString(zen,pos,len);
            pos+=len;
        }
        return (names,zen[(header+(int)skelOff)..(header+(int)(skelOff+skelSz))],k);
    }

    internal static (byte[][] morphPayloads,byte[] newSkelMesh) BuildMorphData(byte[] data,USkeletalMesh mesh,
        V[][] lodPoints,Triangle[][] lodFaces,int[][] lodSections,string[] morphNames,Dictionary<string,V[]>[] lodDeltas,int subExports,int addedBones=0) {
        int Read(int i)=>BitConverter.ToInt32(data,i);
        var layout=new InlineLayout(data,mesh,addedBones);
        int lodCount=layout.LodCount;
        Require(lodCount==lodPoints.Length&&lodCount==lodFaces.Length&&lodCount==lodSections.Length&&lodCount==lodDeltas.Length,"LOD count mismatch");
        Require(Read(layout.Materials)==mesh.SkeletalMaterials.Length,"Unexpected inline LOD fields");
        if(layout.Tolerance>=0){
            float tol=BitConverter.ToSingle(data,layout.Tolerance);
            Require(float.IsFinite(tol)&&tol>=0,"Unexpected inline LOD fields");
        }
        for(int l=0;l<lodCount;l++)Require(Read(layout.Lods[l].Compressed)==0,"Existing compressed morphs in LOD "+l);
        static V[] Normals(V[] q,Triangle[] faces){
            var result=new V[q.Length];
            foreach(var (a,b,c) in faces){
                var n=V.Cross(q[c]-q[a],q[b]-q[a]);
                result[a]+=n;result[b]+=n;result[c]+=n;
            }
            for(int i=0;i<result.Length;i++)
                if(result[i].LengthSquared()>1e-16f)result[i]=V.Normalize(result[i]);
            return result;
        }
        var baseNormals=Enumerable.Range(0,lodCount).Select(l=>Normals(lodPoints[l],lodFaces[l])).ToArray();
        var gpus=Enumerable.Range(0,lodCount).Select(_=>new MorphStream()).ToArray();
        int meshIndex=subExports+morphNames.Length+1;
        var morphPayloads=new byte[morphNames.Length][];
        for(int m=0;m<morphNames.Length;m++){
            string name=morphNames[m];
            using var meta=new MemoryStream();
            using var mw=new BinaryWriter(meta);
            mw.Write((ushort)0x0300);
            mw.Write(meshIndex);
            mw.Write(Convert.FromHexString("000000000500"));
            mw.Write(lodCount);
            for(int l=0;l<lodCount;l++){
                (int count,int[] affected) res;
                if(lodDeltas[l].TryGetValue(name,out var d)){
                    var normals=Normals(lodPoints[l].Zip(d,V.Add).ToArray(),lodFaces[l]);
                    res=gpus[l].Add(d,normals.Zip(baseNormals[l],V.Subtract).ToArray(),lodSections[l],allowEmpty:l>0);
                }else{
                    Require(l>0,"Missing LOD 0 morph "+name);
                    res=gpus[l].AddEmpty();
                }
                mw.Write(1);mw.Write(res.count);mw.Write(res.count);mw.Write(res.affected.Length);
                foreach(int s in res.affected)mw.Write(s);
                mw.Write(0);mw.Write(0);
            }
            morphPayloads[m]=meta.ToArray();
        }
        using var bytes=new MemoryStream();
        using var w=new BinaryWriter(bytes);
        w.Write(layout.WithMorphs);
        if(layout.Tolerance>=0){
            w.Write(data,layout.Header,layout.Tolerance-layout.Header);
            w.Write(1f);
            w.Write(data,layout.Tolerance+4,layout.Insert-layout.Tolerance-4);
        }else{
            w.Write(data,layout.Header,layout.Insert-layout.Header);
        }
        w.Write(morphNames.Length);
        for(int m=0;m<morphNames.Length;m++)w.Write(subExports+1+m);
        int cursor=layout.Insert;
        for(int l=0;l<lodCount;l++){
            var lod=layout.Lods[l];
            w.Write(data,cursor,lod.Size-cursor);
            long sizePos=bytes.Position;
            w.Write(data,lod.Size,lod.Compressed-lod.Size);
            w.Write(1);
            long start=bytes.Position;
            gpus[l].Write(w);
            int added=checked((int)(bytes.Position-start));
            w.Write(data,lod.Compressed+4,lod.EndOfSize-lod.Compressed-4);
            long endPos=bytes.Position;
            bytes.Position=sizePos;
            w.Write(Read(lod.Size)+added);
            bytes.Position=endPos;
            cursor=lod.EndOfSize;
        }
        w.Write(data,cursor,data.Length-cursor);
        return (morphPayloads,bytes.ToArray());
    }

    internal static void WriteNameDonor(string tree,string dest,string[] baseNames,string[] morphNames) {
        var pkg=new CookedPackage(dest,baseNames);
        pkg.Import(Core,"Package",0,Engine);
        pkg.Import(Core,"Class",-1,"MorphTarget");
        pkg.Import(Engine,"MorphTarget",-1,"Default__MorphTarget");
        var dummy=new byte[8];
        foreach(var name in morphNames)pkg.Export(-2,-3,0,name,dummy,[],[]);
        pkg.Export(-2,-3,0,Path.GetFileName(dest),dummy,[],[]);
        pkg.Save(tree);
    }

    internal static (string[] names,byte[] body) Read(byte[] zen,int used) {
        int At(int i)=>BitConverter.ToInt32(zen,i);
        int map=At(32),header=At(4),n=At(60);
        Require(At(36)==map+72&&At(map)==0&&At(map+8)==zen.Length-header-4&&n==used+2,
            "Expected one original export with a local name batch");
        var names=new string[used];
        int lens=76+n*8,pos=lens+n*2;
        for(int i=0;i<used;i++){
            int len=zen[lens+2*i]*256+zen[lens+2*i+1];
            Require(len is >0 and <256,"Expected short ASCII FName");
            names[i]=System.Text.Encoding.ASCII.GetString(zen,pos,len);
            pos+=len;
        }
        return (names,zen[header..^4]);
    }

    internal static void Wearable(string tree,string path,string meshPath,string[] names,byte[] data,bool standalone,bool batch=false,string predicate="BP_Predicate_BodySlotOccupied") {
        if(!batch){
        Require(data.Length==97&&names[1].EndsWith("/"+names[4]),"Unexpected wearable data");
        Require(names[2].StartsWith("/Game/"+Original),"Expected Tiko body mask");
        names[2]=names[2].Replace("/Game/"+Original,"/Game/"+Assets(standalone));
        names[1]=meshPath;
        names[4]=Path.GetFileName(meshPath);
        }
        var pkg=new CookedPackage(path,names);
        Require(predicate.StartsWith("BP_Predicate_")&&predicate.EndsWith("SlotOccupied"),"Unexpected predicate "+predicate);
        const string script="/Script/Dominion",type="WearableEquipmentMeshData";
        string bp="/Game/Gameplay/Character/Player/Predicates/"+predicate;
        pkg.Import(Engine,"BlueprintGeneratedClass",-4,predicate+"_C");
        pkg.Import(bp,predicate+"_C",-4,"Default__"+predicate+"_C");
        pkg.Import(Core,"Class",-5,type);
        pkg.Import(Core,"Package",0,bp);
        pkg.Import(Core,"Package",0,script);
        pkg.Import(script,type,-5,"Default__"+type);
        pkg.Export(-3,-6,0,Path.GetFileName(path),data,[-1],[]);
        pkg.Save(tree);
    }

    const int Insert=147;
    internal static void Mesh(string tree,string path,char sex,string[] names,byte[] data,
        V[] p,Triangle[] faces,int[] sections,Dictionary<string,V[]> deltas,bool standalone,
        string[]? slots=null,string? skeletonPath=null,string[]? slotClasses=null) =>
        MeshLods(tree,path,sex,names,data,[p],[faces],[sections],deltas.Keys.ToArray(),[deltas],slots,skeletonPath,slotClasses);

    internal static void MeshLods(string tree,string path,char sex,string[] names,byte[] data,
        V[][] lodPoints,Triangle[][] lodFaces,int[][] lodSections,string[] morphNames,Dictionary<string,V[]>[] lodDeltas,
        string[]? slots=null,string? skeletonPath=null,string[]? slotClasses=null) {
        const string materials="/Game/"+Local+"Armour/FighterTorso/Materials/";
        slots??=[materials+"MI_FighterTorso_Torso",materials+"MI_FighterTorso_BGloves"];
        slotClasses??=Enumerable.Repeat("MaterialInstanceConstant",slots.Length).ToArray();
        skeletonPath??=$"/Game/Art/Skeleton/Armour/{sex}_MED/IronArmour_01/SKEL_{sex}_MED_BODY_IronArmour_01";
        int Read(int i)=>BitConverter.ToInt32(data,i);
        var layout=new InlineLayout(data);
        int lodCount=layout.LodCount;
        Require(lodCount==lodPoints.Length&&lodCount==lodFaces.Length&&lodCount==lodSections.Length&&lodCount==lodDeltas.Length,"LOD count mismatch");
        Require(Read(layout.Materials)==slots.Length,"Unexpected inline LOD fields");
        if(layout.Tolerance>=0){
            float tol=BitConverter.ToSingle(data,layout.Tolerance);
            Require(float.IsFinite(tol)&&tol>=0,"Unexpected inline LOD fields");
        }
        for(int l=0;l<lodCount;l++)Require(Read(layout.Lods[l].Compressed)==0,"Existing compressed morphs in LOD "+l);
        var pkg=new CookedPackage(path,names);
        var byIndex=new Dictionary<int,(string path,string cls)>();
        for(int i=0;i<slots.Length;i++){
            int idx=Read(layout.Materials+4+44*i);
            byIndex.TryAdd(idx,(slots[i],slotClasses[i]));
        }
        var unique=byIndex.OrderByDescending(kv=>kv.Key).Select(kv=>kv.Value).ToArray();
        int engine=-(unique.Length*2+3),template=engine-1,skeleton=engine-2;
        Require(Read(layout.Header)==skeleton,"Unexpected skeletal import count");
        pkg.Import(Core,"Class",engine,"SkeletalMesh");
        for(int i=0;i<unique.Length;i++)
            pkg.Import(Engine,unique[i].cls,-(2+unique.Length+i),Path.GetFileName(unique[i].path));
        foreach(var (material,_) in unique)pkg.Import(Core,"Package",0,material);
        pkg.Import(Core,"Package",0,skeletonPath);
        pkg.Import(Core,"Package",0,Engine);
        pkg.Import(Engine,"SkeletalMesh",engine,"Default__SkeletalMesh");
        pkg.Import(Engine,"Skeleton",engine+1,Path.GetFileName(skeletonPath));
        pkg.Import(Core,"Class",engine,"MorphTarget");
        pkg.Import(Engine,"MorphTarget",engine,"Default__MorphTarget");
        var uniquePaths=unique.Select(u=>u.path).ToArray();
        var dependencies=slots.Select(s=>-2-Array.IndexOf(uniquePaths,s)).ToArray();
        for(int i=0;i<slots.Length;i++)Require(Read(layout.Materials+4+44*i)==dependencies[i],"Material index mismatch "+slots[i]);

        static V[] Normals(V[] q,Triangle[] faces){
            var result=new V[q.Length];
            foreach(var (a,b,c) in faces){
                var n=V.Cross(q[c]-q[a],q[b]-q[a]);
                result[a]+=n;result[b]+=n;result[c]+=n;
            }
            for(int i=0;i<result.Length;i++)
                if(result[i].LengthSquared()>1e-16f)result[i]=V.Normalize(result[i]);
            return result;
        }
        var baseNormals=Enumerable.Range(0,lodCount).Select(l=>Normals(lodPoints[l],lodFaces[l])).ToArray();
        var gpus=Enumerable.Range(0,lodCount).Select(_=>new MorphStream()).ToArray();
        int mesh=morphNames.Length+1,bulk=0;
        foreach(var name in morphNames){
            using var meta=new MemoryStream();
            using var mw=new BinaryWriter(meta);
            // UMorphTarget.BaseSkelMesh is a one-based local FPackageIndex.
            // The mesh follows the morph exports. Its index varies with active targets.
            mw.Write((ushort)0x0300);
            mw.Write(mesh);
            mw.Write(Convert.FromHexString("000000000500"));
            mw.Write(lodCount);
            for(int l=0;l<lodCount;l++){
                (int count,int[] affected) res;
                if(lodDeltas[l].TryGetValue(name,out var d)){
                    var normals=Normals(lodPoints[l].Zip(d,V.Add).ToArray(),lodFaces[l]);
                    res=gpus[l].Add(d,normals.Zip(baseNormals[l],V.Subtract).ToArray(),lodSections[l],allowEmpty:l>0);
                }else{
                    Require(l>0,"Missing LOD 0 morph "+name);
                    res=gpus[l].AddEmpty();
                }
                mw.Write(1);mw.Write(res.count);mw.Write(res.count);mw.Write(res.affected.Length);
                foreach(int s in res.affected)mw.Write(s);
                mw.Write(0);mw.Write(0);
            }
            pkg.Export(engine-3,engine-4,mesh,name,meta.ToArray(),[],[mesh]);
            bulk+=(int)meta.Length;
        }
        using var bytes=new MemoryStream();
        using var w=new BinaryWriter(bytes);
        // Unversioned fragments for Skeleton, LODInfo, vertex colors, MorphTargets and SamplingInfo.
        w.Write(layout.WithMorphs);
        if(layout.Tolerance>=0){
            w.Write(data,layout.Header,layout.Tolerance-layout.Header);
            w.Write(1f); // MorphTargetPositionErrorTolerance matches MorphStream precision
            w.Write(data,layout.Tolerance+4,layout.Insert-layout.Tolerance-4);
        }else{
            w.Write(data,layout.Header,layout.Insert-layout.Header);
        }
        var refs=Enumerable.Range(1,morphNames.Length).ToArray();
        w.Write(refs.Length);
        foreach(int i in refs)w.Write(i);
        int cursor=layout.Insert;
        for(int l=0;l<lodCount;l++){
            var lod=layout.Lods[l];
            w.Write(data,cursor,lod.Size-cursor);
            long sizePos=bytes.Position;
            w.Write(data,lod.Size,lod.Compressed-lod.Size);
            w.Write(1);
            long start=bytes.Position;
            gpus[l].Write(w);
            int added=checked((int)(bytes.Position-start));
            w.Write(data,lod.Compressed+4,lod.EndOfSize-lod.Compressed-4);
            long endPos=bytes.Position;
            bytes.Position=sizePos;
            w.Write(Read(lod.Size)+added);
            bytes.Position=endPos;
            cursor=lod.EndOfSize;
        }
        w.Write(data,cursor,data.Length-cursor);
        pkg.Export(-1,template,0,Path.GetFileName(path),bytes.ToArray(),[skeleton,..refs,..dependencies.Distinct()],[],true);
        pkg.Save(tree,bulk+(int)bytes.Length-86);
    }

    // For our UE 5.6 packages, the Zen export outer is zero-based while the
    // serialized UObject reference is one-based. Checking only morph names and
    // GPU buffers misses both invalid indices and references to sibling morphs.
    internal static void ValidateMorphOwners(byte[] zen,int morphs,string path,int subExports=0){
        int header=BitConverter.ToInt32(zen,4),map=BitConverter.ToInt32(zen,32);
        int end=BitConverter.ToInt32(zen,36);
        Require(morphs>0&&subExports>=0&&map>0&&end<=header&&header<zen.Length&&
            end-map==checked((subExports+morphs+1)*72),"Unexpected morph export layout "+path);
        int meshExport=subExports+morphs;
        for(int i=0;i<morphs;i++){
            int entry=map+(subExports+i)*72;
            long offset=BitConverter.ToInt64(zen,entry),size=BitConverter.ToInt64(zen,entry+8);
            Require(offset>=0&&size>=16&&offset<=zen.Length-header-size,"Invalid morph payload "+path);
            int pos=header+(int)offset;
            int owner=BitConverter.ToInt32(zen,pos+2);
            Require(BitConverter.ToInt64(zen,entry+24)==meshExport&&
                BitConverter.ToUInt16(zen,pos)==0x0300&&owner==meshExport+1,
                $"Incorrect morph owner for {path} export {subExports+i}: BaseSkelMesh {owner}, expected {meshExport+1}");
        }
    }

    // The two body exports share UV islands, but differ in indexing and split seams.
    // Resolve mirrored UVs by position. JBM sets this fixed target only while active.
    internal static int SizeOffset(byte[] data) => new InlineLayout(data).Size;

    internal static V[] Standard(V[] p,FStaticLODModel stock,string input,Reference reference,int count=3343){
        var (body,coords,_)=Gloves.ReadUv(input,reference);
        var xyz=Proof.Points(stock);
        var vb=stock.VertexBufferGPUSkin;
        var uv=vb.VertsFloat?.Select(x=>new System.Numerics.Vector2(x.UVs[0].U,x.UVs[0].V)).ToArray()
            ??vb.VertsHalf!.Select(x=>new System.Numerics.Vector2((float)x.UVs[0].U,(float)x.UVs[0].V)).ToArray();
        static (Half,Half) Key(System.Numerics.Vector2 v)=>((Half)v.X,(Half)v.Y);
        var lookup=Enumerable.Range(0,body.Length).ToLookup(i=>Key(coords[i]));
        var offsets=new V[xyz.Length];
        int mapped=0;
        for(int i=0;i<xyz.Length;i++){
            var best=lookup[Key(uv[i])].DefaultIfEmpty(-1).MinBy(j=>j<0?float.MaxValue:V.DistanceSquared(xyz[i],body[j]));
            if(best<0||V.Distance(xyz[i],body[best])>10)continue;
            offsets[i]=body[best]-xyz[i];
            mapped++;
        }
        Require(mapped==xyz.Length&&offsets.Max(v=>v.Length())<5.32f,"Female UV correspondence changed");
        var surface=new Surface(xyz,Proof.Faces(stock));
        var change=new V[p.Length];
        for(int i=0;i<count;i++){
            var h=surface.Near(p[i]);
            change[i]=h.Face.Blend(offsets,h.Weights);
        }
        return change;
    }

    public static void Run(USkeletalMesh vanilla,DefaultFileProvider baseline,DefaultFileProvider? runtime,string input,string job,bool standalone,string label){
        bool check=runtime!=null;
        var provider=runtime??baseline;
        string Remap(string value)=>value.Replace("/Game/"+Original,"/Game/"+Assets(standalone));
        if(!check)Require(!Directory.Exists(job),"Choose a fresh Fighter job");
        var tree=Path.Combine(job,"tree");
        if(!check)FighterMaterials.WriteParent(input,tree);
        var reports=new List<object>();
        var comparisons=new List<object>();
        if(check){
            foreach(var asset in new[]{
                "RSDragonwilds/Content/"+Assets(standalone)+"Icons/T_Icon_TikoOSRS_FighterTorso",
                "RSDragonwilds/Content/Gameplay/Character/Player/Equipment/DT_WearableEquipment",
                "RSDragonwilds/Plugins/GameFeatures/ScornedWilderness/Content/Gameplay/Character/Player/Equipment/Body/ITEM_Armour_T8_Body_Rune"})
                Require(provider.Files.ContainsKey(asset+".uasset"),"Missing item dependency "+asset);
            var files=provider.MountedVfs.Single(v=>v.Name.EndsWith(standalone?"JACFighterStandalone_P.utoc":"JACFighter_P.utoc")).Files;
            Require(files.Keys.Count(k=>k.EndsWith(".uasset"))==(standalone?17:7),"Unexpected Fighter package count");
            foreach(var v in provider.MountedVfs.Where(v=>v.Files!=files))
                Require(!files.Keys.Any(k=>v.Files.ContainsKey(k)),"Package collision "+v.Name);
            if(label.EndsWith("-JBM"))Require(provider.MountedVfs.Any(v=>Path.GetFileName(v.Name).StartsWith("JBM")&&v.Name.EndsWith(".utoc")),"Missing JBM");
        }
        foreach(string body in new[]{"Female","Male"}){
            char sex=body[0];
            string key="RSDragonwilds/Content/Mods/TikoOSRS/";
            string src=key+$"Armour/FighterTorso/{sex}_MED/SK_{sex}_MED_BODY_FighterTorso";
            string wearable=key+"Items/MeshData/WEMD_FighterTorso_"+body;
            string path=$"/Game/JBM/Providers/v1/{body}/Armor/JACFighter/v1/SK_{sex}_MED_BODY_JACFighter";
            string da=ItemRoot+"/WEMD_JACFighter_"+body;
            var meshData=baseline.LoadPackage(wearable).GetExports().Single();
            Require(Key(EquipmentSlots.SoftLink(meshData,"SoftSkeletalMesh"))==src,"Unexpected Fighter mesh reference");
            var source=baseline.LoadPackageObject<USkeletalMesh>(src);
            var lod=source.LODModels!.Single();
            var p=Proof.Points(lod);
            var faces=Proof.Faces(lod);
            Require(p.Length==6641&&faces.Length==10516&&lod.Sections!.Length==2&&lod.Sections[0].NumTriangles==5088,"Unexpected Fighter topology");
            var sections=new int[p.Length];
            for(int i=0;i<2;i++){
                var section=lod.Sections![i];
                Array.Fill(sections,i,(int)section.BaseVertexIndex,(int)section.NumVertices);
            }
            var (names,data)=Read(baseline.Files[src+".uasset"].Read(),65);
            var (links,fields)=Read(baseline.Files[wearable+".uasset"].Read(),6);
            var overrides=FitOverrides.Load();
            V[][] lodPts=[p];
            Triangle[][] lodFcs=[faces];
            bool neutralEdited=overrides.ApplyNeutral("/Game/"+src["RSDragonwilds/Content/".Length..],data,source,lodPts,lodFcs);
            var reference=new Reference(input,sex=='M');
            var surface=new Surface(reference.Points,reference.Faces);
            var deltas=new Dictionary<string,V[]>();
            var fitted=p;
            if(sex=='F'){
                var stock=vanilla.LODModels![0];
                var correction=Standard(p,stock,input,reference);
                Require(correction.Any(v=>v.Length()>.1f),"No JBM standard shape");
                deltas.Add("JBM_F_StandardShape",correction);
                fitted=p.Zip(correction,V.Add).ToArray();
            }
            var hits=fitted.Select(surface.Near).ToArray();
            var regions=MorphRules.Sample(source,lod);
            foreach(var (name,field) in reference.Morphs){
                if(MorphRules.IsM465Morph(name,sex)){
                    if(MorphRules.TryTransferM465(name,sex,reference.Points,field,fitted,regions,out var m465,reference.Morphs))
                        deltas.Add(name,m465);
                    continue;
                }
                var movement=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
                MorphRules.Apply(name,sex,regions,movement);
                if(movement.Any(x=>x.LengthSquared()>1e-6f))deltas.Add(name,movement);
            }
            overrides.ApplyMorphs("/Game/"+src["RSDragonwilds/Content/".Length..],lodPts,lodFcs,[deltas]);
            Console.WriteLine($"{body} {p.Length} vertices, {deltas.Count} morphs");
            V[]? chest=null;
            ArmourMotion.Binding? motion=null;
            if(ArmourMotion.Enabled){
                (names,data,motion)=ArmourMotion.Extend(input,sex,false,names,data,hits,lod,true);
                if(sex=='F')chest=motion.Chest();
            }
            int sizeField=7425+data.Length-309878;
            if(!check){
                Mesh(tree,path,sex,names,data,p,faces,sections,deltas,standalone);
                Wearable(tree,da,path,links,fields,standalone);
                continue;
            }

            string Key(string game)=>"RSDragonwilds/Content/"+game[6..];
            foreach(string target in new[]{da,path}){
                var package=(IoPackage)provider.LoadPackage(Key(target));
                Require(package.Name==target,"Incorrect package path");
                foreach(var link in package.ImportMap.Where(x=>x.IsPackageImport)){
                    var pair=link.AsPackageImportRef;
                    var imported=package.ImportedPackages.Value[pair.ImportedPackageIndex];
                    ulong hash=package.ImportedPublicExportHashes![pair.ImportedPublicExportHashIndex];
                    Require(imported!=null&&imported.ExportMap.Any(x=>x.PublicExportHash==hash),"Missing dependency in "+target);
                }
            }
            string Props(DefaultFileProvider files,string k)=>JsonConvert.SerializeObject(files.LoadPackage(k).GetExports().Single().Properties.ToDictionary(x=>x.Name.Text,x=>x.Tag));
            Require(provider.Files.ContainsKey(Key(links[0])+".uasset"),"Missing animation blueprint "+links[0]);
            Require(Props(provider,Key(da))==Remap(Props(baseline,wearable).Replace(links[1]+"."+links[4],path+"."+Path.GetFileName(path))),"Wearable link mismatch");
            var sk=provider.LoadPackageObject<USkeletalMesh>(Key(path));
            Require(sk.Properties.Select(t=>t.Name.Text).SequenceEqual(new[]{"Skeleton","LODInfo","bHasVertexColors","MorphTargets","SamplingInfo"}),"Mesh properties");
            Require(sk.Skeleton?.ResolvedObject?.Name.Text==source.Skeleton!.ResolvedObject!.Name.Text,"Skeleton changed");
            string[] Slots(USkeletalMesh s)=>s.SkeletalMaterials.Select(m=>m.MaterialInterface!.ResolvedObject!.GetPathName()).ToArray();
            Require(Slots(sk).SequenceEqual(Slots(source).Select(s=>s.Replace("/Game/"+Original,"/Game/"+Local))),"Slot change");
            var result=sk.LODModels!.Single();
            var actualPts=Proof.Points(result);
            bool ptsOk=neutralEdited?actualPts.Length==p.Length&&actualPts.Zip(p,V.Distance).Max()<1e-4f:actualPts.SequenceEqual(p);
            Require(ptsOk&&Proof.Faces(result).SequenceEqual(faces),"Neutral geometry changed");
            var zen=provider.Files[Key(path)+".uasset"].Read();
            ValidateMorphOwners(zen,deltas.Count,path);
            Require(zen.AsSpan().IndexOf(data.AsSpan(Insert,sizeField-Insert))>=0 &&
                zen.AsSpan().IndexOf(data.AsSpan(sizeField+4,309764-7425-4))>=0,"Source rig or render buffers changed");
            motion?.Check(sk);
            Require(sk.ReferenceSkeleton.FinalRefBoneInfo.Length==(motion==null?63:66),"Unexpected motion rig");
            if(chest!=null){
                var actualWeights=FighterRig.Weights(sk);
                Require(actualWeights.SequenceEqual(chest),"Chest weight readback failed");

            }
            var ordered=sk.MorphTargets!.Select(x=>x.ResolvedObject!.Name.Text).ToArray();
            Require(ordered.Length>0,"No active morph targets");
            Require(ordered.SequenceEqual(deltas.Keys),"Morph export order");
            var gpu=result.MorphTargetVertexInfoBuffers!;
            Require(gpu.BatchesPerMorph.Length==ordered.Length&&gpu.BatchesPerMorph.All(n=>n>0),"Missing morph batches");
            float worst=0;
            var decoded=new Dictionary<string,V[]>();
            for(int m=0;m<ordered.Length;m++){
                var actual=new V[p.Length];
                int last=-1;
                for(int j=0;j<gpu.BatchesPerMorph[m];j++){
                    var batch=gpu.MorphData[gpu.BatchStartOffsetPerMorph[m]+j];
                    foreach(var d in batch.QuantizedDelta){
                        Require(d.Index>last&&d.Index<p.Length,"Out-of-order GPU vertex");
                        last=(int)d.Index;
                        actual[last]=new V(d.Position.X+batch.PositionMin.X,d.Position.Y+batch.PositionMin.Y,d.Position.Z+batch.PositionMin.Z)*gpu.PositionPrecision;
                    }
                }
                decoded.Add(ordered[m],actual);
                worst=Math.Max(worst,actual.Zip(deltas[ordered[m]],V.Distance).Max());
            }
            Require(worst<.00018f,"Compressed morph error "+worst);
            Console.WriteLine($"Identical neutral geometry, max compression error {worst} cm");
            var fit=FighterFit.Measure(provider,sex,p,faces,decoded,label.EndsWith("-JBM"),standalone,chest);
            comparisons.Add(new {original=MeshReport.Describe(source),converted=MeshReport.Describe(sk)});
            reports.Add(new {body,fit,path,da,neutralGeometryIdentical=true,motionVertices=motion?.Vertices??0,chestVertices=chest?.Count(v=>v!=V.Zero)??0,slots=Slots(sk),vertices=p.Length,triangles=faces.Length,
                maxErrorCm=worst,morphs=deltas.ToDictionary(x=>x.Key,x=>x.Value.Max(v=>v.Length()))});
        }
        if(check){
            if((label=="Steam"||label=="GamePass"&&Environment.GetEnvironmentVariable("JAC_PLATFORMS")=="GamePass"))MeshReport.Save(job,comparisons);
            bool morphUsageField=FighterMaterials.Check(provider,standalone,baseline);
            File.WriteAllText(Path.Combine(job,label+".json"),JsonConvert.SerializeObject(new {label,standalone,reports,morphUsageField,inGameTested=false},Formatting.Indented));
        }
    }
}
