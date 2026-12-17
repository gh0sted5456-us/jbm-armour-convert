using System.IO.Compression;
using System.Numerics;
using System.Text.Json;
using V=System.Numerics.Vector3;
using static Program;

sealed class SteelProof : IDisposable {
    public const int N=83215;
    public readonly V[] points=new V[N];
    public readonly Vector2[] uv=new Vector2[N];
    public readonly byte[][] skin=new byte[N][];
    public readonly int[] indices=new int[151625*3],section=new int[N];
    public readonly List<(int start,int size,int first,int vertices)> segments=[];
    public readonly string[] bones,names;
    public readonly byte[] mask;
    readonly ZipArchive zip;
    public SteelProof(string path) {
        using var report=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(Path.GetDirectoryName(path)!,"proof.json")));
        Require(report.RootElement.GetProperty("geometryPassed").GetBoolean() &&
            report.RootElement.GetProperty("artifact").GetProperty("sha256").GetString()==Hash(path),"Proof failed or stale");
        zip=ZipFile.OpenRead(path);
        using var meta=JsonDocument.Parse(zip.GetEntry("mesh.json")!.Open());
        var m=meta.RootElement;
        names=m.GetProperty("targets").EnumerateArray().Select(x=>x.GetString()!).ToArray();
        bones=m.GetProperty("bones").EnumerateArray().Select(x=>x.GetProperty("name").GetString()!).ToArray();
        Require(names.Length==59 && bones.Length==69 && m.GetProperty("vertexCount").GetInt32()==N,"Wrong Steel proof");
        using var r=new BinaryReader(zip.GetEntry("mesh.bin")!.Open());
        for(int i=0;i<N;i++){
            points[i]=new(r.ReadSingle(),r.ReadSingle(),r.ReadSingle());
            uv[i]=new(r.ReadSingle(),r.ReadSingle());skin[i]=r.ReadBytes(8);
            Require(skin[i].Length==8 && skin[i].Where((_,k)=>k%2==1).Sum(b=>(int)b)==255,"Invalid weights");
        }
        for(int i=0;i<indices.Length;i++)indices[i]=r.ReadInt32();
        int start=0,first=0;
        foreach(var s in m.GetProperty("sections").EnumerateArray()){
            int size=s.GetProperty("NumTriangles").GetInt32();
            var slice=indices[start..(start+3*size)];
            Require(s.GetProperty("BaseIndex").GetInt32()==start && slice.Min()==first &&
                s.GetProperty("MaterialIndex").GetInt32()==segments.Count,"Unsupported section layout");
            int end=slice.Max()+1;
            Array.Fill(section,segments.Count,first,end-first);
            segments.Add((start,size,first,end-first));first=end;start+=size*3;
        }
        Require(start==indices.Length && first==N && segments.Count==7,"Incomplete sections");
        mask=new byte[1024*1024];
        using var stream=zip.GetEntry("OpacityMask.r8")!.Open();
        stream.ReadExactly(mask);
    }
    public V[] Delta(string name){
        var entry=zip.GetEntry(name+".bin")!;
        using var r=new BinaryReader(entry.Open());
        var v=new V[N];
        for(long offset=0;offset<entry.Length;offset+=16)v[r.ReadInt32()]=new(r.ReadSingle(),r.ReadSingle(),r.ReadSingle());
        return v;
    }
    static V Unit(V x,V fallback)=>x.LengthSquared()>1e-14f?V.Normalize(x):fallback;
    public V[] Normals(V[] p,BinaryWriter? w=null) {
        var n=new V[N];var tan=new V[N];var bitan=new V[N];
        for(int i=0;i<indices.Length;i+=3){
            int a=indices[i],b=indices[i+1],c=indices[i+2];
            V x=p[b]-p[a],y=p[c]-p[a],z=V.Cross(y,x);
            n[a]+=z;n[b]+=z;n[c]+=z;
            if(w==null)continue;
            Vector2 u=uv[b]-uv[a],v=uv[c]-uv[a];
            float sign=Math.Sign(u.X*v.Y-u.Y*v.X);
            V t=(x*v.Y-y*u.Y)*sign,s=(y*u.X-x*v.X)*sign;
            tan[a]+=t;tan[b]+=t;tan[c]+=t;bitan[a]+=s;bitan[b]+=s;bitan[c]+=s;
        }
        for(int i=0;i<N;i++){
            V z=n[i]=Unit(n[i],V.UnitZ);
            if(w==null)continue;
            V t=Unit(tan[i]-z*V.Dot(z,tan[i]),V.Normalize(V.Cross(z,Math.Abs(z.X)<.9f?V.UnitX:V.UnitY)));
            void Packed(V a,int sign){
                for(int j=0;j<3;j++)w.Write((sbyte)Math.Clamp(MathF.Round(a[j]*127),-127,127));
                w.Write((sbyte)sign);
            }
            Packed(t,127);Packed(z,V.Dot(V.Cross(z,t),bitan[i])<0?-127:127);
        }
        return n;
    }
    public void Dispose()=>zip.Dispose();
}
