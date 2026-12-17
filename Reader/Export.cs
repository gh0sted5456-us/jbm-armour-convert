using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.IO.Compression;
using System.Text.Json;
using System.Numerics;
using static Program;

static class Export {
    // Experimental interchange file. Positions and deltas are UE centimetres.
    public static object Save(string output,USkeletalMesh mesh,USkeletalMesh stock,Vector3[] neutral,
        Triangle[] triangles,Dictionary<string,Vector3[]> morphs,byte[] mask) {
        var src=mesh.ReferenceSkeleton.FinalRefBoneInfo;
        var dst=stock.ReferenceSkeleton.FinalRefBoneInfo;
        int[] map=src.Select(b=>Array.FindIndex(dst,d=>d.Name.Text==b.Name.Text)).ToArray();
        var missing=new Dictionary<string,string>();
        for(int j=0;j<map.Length;j++) {
            if(map[j]>=0) {
                Require(src[j].ParentIndex<0 ? dst[map[j]].ParentIndex<0 :
                    map[src[j].ParentIndex]==dst[map[j]].ParentIndex,"Skeleton parent mismatch: "+src[j].Name.Text);
                continue;
            }
            int k=src[j].ParentIndex;
            Require(k>=0 && map[k]>=0,"Unmapped donor hierarchy.");
            map[j]=map[k];
            missing.Add(src[j].Name.Text,dst[map[j]].Name.Text);
        }
        var lod=mesh.LODModels![0];
        var v=lod.VertexBufferGPUSkin.VertsFloat!;
        var records=new List<(int bone,int weight)>[neutral.Length];
        int changed=0;
        foreach(var s in lod.Sections) {
            for(int i=(int)s.BaseVertexIndex;i<s.BaseVertexIndex+s.NumVertices;i++) {
                var weights=v[i].Infs!;
                var merged=new Dictionary<int,int>();
                bool remapped=false;
                for(int j=0;j<weights.BoneWeight!.Length;j++){
                    int w=weights.BoneWeight[j];
                    if(w==0)continue;
                    int source=s.BoneMap[weights.BoneIndex[j]];
                    int target=map[source];
                    if(missing.ContainsKey(src[source].Name.Text))remapped=true;
                    merged[target]=merged.GetValueOrDefault(target)+w;
                }
                if(remapped)changed++;
                Require(merged.Values.Sum()==255 && merged.Count<=4,"Unsupported or invalid weights.");
                records[i]=merged.Select(x=>(x.Key,x.Value)).ToList();
            }
        }
        string file=Path.Combine(output,"Steel.jbmproof");
        using(var archive=ZipFile.Open(file,ZipArchiveMode.Create)){
            using(var raw=archive.CreateEntry("OpacityMask.r8").Open())raw.Write(mask);
            using(var desc=archive.CreateEntry("mesh.json").Open()){
                JsonSerializer.Serialize(desc,new {
                    version=1,units="cm",vertexCount=neutral.Length,triangleCount=triangles.Length,
                    bones=dst.Select(x=>new {name=x.Name.Text,parent=x.ParentIndex}),
                    sections=lod.Sections.Select(s=>new {s.MaterialIndex,s.BaseIndex,s.NumTriangles}),
                    slots=mesh.SkeletalMaterials.Select(s=>new {name=s.MaterialSlotName.Text,path=s.MaterialInterface!.ResolvedObject!.GetPathName()}),
                    targets=morphs.Keys
                });
            }
            using(var bin=new BinaryWriter(archive.CreateEntry("mesh.bin").Open())){
                for(int i=0;i<neutral.Length;i++) {
                    Write(bin,neutral[i]);bin.Write(v[i].UVs[0].U);bin.Write(v[i].UVs[0].V);
                    for(int j=0;j<4;j++){
                        var pair=j<records[i].Count?records[i][j]:default;
                        bin.Write((byte)pair.bone);bin.Write((byte)pair.weight);
                    }
                }
                foreach(var t in triangles){bin.Write(t.A);bin.Write(t.B);bin.Write(t.C);}
            }
            foreach(var (name,delta) in morphs) {
                using var bin=new BinaryWriter(archive.CreateEntry(name+".bin").Open());
                for(int i=0;i<delta.Length;i++){
                    if(delta[i]==Vector3.Zero)continue;
                    bin.Write(i);Write(bin,delta[i]);
                }
            }
        }
        using var check=ZipFile.OpenRead(file);
        Require(check.Entries.Count==morphs.Count+3,"Incomplete export.");
        using(var raw=check.GetEntry("OpacityMask.r8")!.Open()){
            byte[] decoded=new byte[mask.Length];
            raw.ReadExactly(decoded);
            Require(decoded.SequenceEqual(mask),"Mask readback mismatch.");
        }
        using(var desc=check.GetEntry("mesh.json")!.Open()){
            using var metadata=JsonDocument.Parse(desc);
            var root=metadata.RootElement;
            Require(root.GetProperty("targets").EnumerateArray().Select(x=>x.GetString()).SequenceEqual(morphs.Keys) &&
                root.GetProperty("slots").EnumerateArray().Select(x=>x.GetProperty("name").GetString())
                    .SequenceEqual(mesh.SkeletalMaterials.Select(s=>s.MaterialSlotName.Text)),"Descriptor mismatch.");
        }
        using(var br=new BinaryReader(check.GetEntry("mesh.bin")!.Open())){
            for(int i=0;i<neutral.Length;i++){
                Require(Read(br)==neutral[i] && br.ReadSingle()==v[i].UVs[0].U && br.ReadSingle()==v[i].UVs[0].V,"Neutral readback mismatch.");
                for(int j=0;j<4;j++){
                    var pair=j<records[i].Count?records[i][j]:default;
                    Require(br.ReadByte()==pair.bone && br.ReadByte()==pair.weight,"Weight mismatch.");
                }
            }
            foreach(var t in triangles) Require(br.ReadInt32()==t.A&&br.ReadInt32()==t.B&&br.ReadInt32()==t.C,"Index mismatch.");
        }
        foreach(var (name,delta) in morphs){
            var entry=check.GetEntry(name+".bin")!;
            using var br=new BinaryReader(entry.Open());
            var loaded=new Vector3[neutral.Length];
            for(long i=0;i<entry.Length;i+=16)loaded[br.ReadInt32()]=Read(br);
            Require(loaded.SequenceEqual(delta),"Morph readback mismatch.");
        }
        return new {sha256=Hash(file),remappedBones=missing,verticesWithRemappedWeights=changed};
    }
    static void Write(BinaryWriter w,Vector3 v){w.Write(v.X);w.Write(v.Y);w.Write(v.Z);}
    static Vector3 Read(BinaryReader b)=>new(b.ReadSingle(),b.ReadSingle(),b.ReadSingle());
}
