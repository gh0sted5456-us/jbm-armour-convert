using System.Numerics;
using System.Text;
using static Program;
using static SteelProof;

// Pinned UE 5.6 cooked envelope. Offsets are valid ONLY for the verified template pair.
// Rebuild export sizes, render sections, buffer sizes and morph metadata together.
static class SteelWriter {
    public static void Write(string target,byte[] h,byte[] b,SteelProof proof) {
        Require(h.Length==12791 && b.Length==7991463,"Bad Steel envelope");
        int Pos(int i)=>5434+96*i;
        int Int(byte[] data,int off)=>BitConverter.ToInt32(data,off);
        int Offset(int i)=>checked((int)BitConverter.ToInt64(h,Pos(i)+8))-h.Length;
        string[] names=new string[171];
        int pos=315;
        for(int i=0;i<names.Length;i++){
            int length=Int(h,pos);
            names[i]=Encoding.ASCII.GetString(h,pos+4,length-1);pos+=length+8;
        }
        string Name(int exp)=>names[Int(h,Pos(exp)-12)];
        var bones=Enumerable.Range(0,76).Select(i=>names[Int(b,11837+12*i)]).ToArray();
        var remap=proof.bones.Select(s=>checked((byte)Array.IndexOf(bones,s))).ToArray();
        int[] active=Enumerable.Range(0,59).Select(i=>Int(b,11155+i*4)-1).ToArray();
        Require(active.Select(Name).Order().SequenceEqual(proof.names.Order()),"Morph contract mismatch");
        using var stream=new MemoryStream();
        using var w=new BinaryWriter(stream);
        void I(params int[] values){foreach(int x in values)w.Write(x);}
        w.Write(b,20888,2);w.Write((byte)4);I(4,proof.indices.Length);
        foreach(int i in proof.indices)w.Write(i);
        I(12,N,12,N);
        foreach(var p in proof.points){w.Write(p.X);w.Write(p.Y);w.Write(p.Z);}
        w.Write(b,680507,2);I(1,N,0,0,8,N);
        var normal=proof.Normals(proof.points,w);
        I(4,N);
        foreach(var uv in proof.uv){w.Write((Half)uv.X);w.Write((Half)uv.Y);}
        w.Write(b,1040145,2);I(0,4,N*4,N,0,1,1,N*12);
        foreach(var x in proof.skin){
            for(int k=0;k<8;k+=2)w.Write(remap[x[k]]);
            for(int k=1;k<8;k+=2)w.Write((ushort)(257*x[k]));
        }
        w.Write(b,1399783,16);I(4,N,4,N);
        for(int i=0;i<N;i++)w.Write(-1);
        w.Write(b,1519683,40);
        var gpu=new MorphStream();
        var metadata=new Dictionary<int,(int count,int[] sections)>();
        foreach(int exp in active){
            var delta=proof.Delta(Name(exp));
            var dz=proof.Normals(proof.points.Zip(delta,(x,y)=>x+y).ToArray());
            for(int i=0;i<dz.Length;i++)dz[i]-=normal[i];
            metadata.Add(exp,gpu.Add(delta,dz,proof.section));
        }
        gpu.Write(w);
        w.Write(b,3899119,14);
        using var lod=new MemoryStream();
        using(var writer=new BinaryWriter(lod,Encoding.UTF8,true)){
            writer.Write(b,19757,170); // strip flags, inline, required bones, section count
            foreach(var (start,size,first,vertices) in proof.segments){
                writer.Write(b,19927,2);writer.Write((short)proof.section[first]);
                writer.Write(start);writer.Write(size);writer.Write(b,19939,13);
                writer.Write(first);writer.Write(0);
                writer.Write(76);for(short i=0;i<76;i++)writer.Write(i);
                writer.Write(vertices);writer.Write(4);writer.Write(b,20086,26);
            }
            writer.Write(b,20728,156);
            writer.Write(checked((int)stream.Length));stream.WriteTo(lod);
        }
        using var output=File.Create(Path.ChangeExtension(target,".uexp"));
        using var dst=new BinaryWriter(output);
        for(int e=0;e<63;e++){
            long start=output.Position;
            int offset=Offset(e);
            if(e==62){
                dst.Write(b,offset,19757-offset);
                for(int i=0;i<4;i++)lod.WriteTo(output);
                dst.Write(b,7991363,b.Length-7991363-4);
            }else if(metadata.TryGetValue(e,out var m)){
                dst.Write(b,offset,16);
                for(int i=0;i<4;i++){
                    dst.Write(1);dst.Write(m.count);dst.Write(m.count);dst.Write(m.sections.Length);
                    foreach(int s in m.sections)dst.Write(s);
                    dst.Write(0);dst.Write(0);
                }
            }else dst.Write(b,offset,checked((int)BitConverter.ToInt64(h,Pos(e))));
            BitConverter.GetBytes(output.Position-start).CopyTo(h,Pos(e));
            BitConverter.GetBytes(start+h.Length).CopyTo(h,Pos(e)+8);
        }
        BitConverter.GetBytes(output.Position+h.Length).CopyTo(h,275);
        dst.Write(b,b.Length-4,4);
        File.WriteAllBytes(target,h);
    }
}
