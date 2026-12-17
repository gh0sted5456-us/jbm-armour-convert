using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Numerics;
using static Program;

// The pinned Steel piece includes full leather gloves. Only occlude the hands
// beyond the forearm guard. Test both UV layouts and keep edge faces in QA.
sealed class Gloves {
    const int Size=1024;
    public readonly byte[] Mask=Enumerable.Repeat((byte)255,Size*Size).ToArray();
    public readonly Triangle[] Stock,Jbm;
    public Gloves(FStaticLODModel stock,Vector3[] points,Triangle[] faces,Reference reference,string input) {
        var v=stock.VertexBufferGPUSkin;
        var uv=v.VertsFloat?.Select(x=>new Vector2(x.UVs[0].U,x.UVs[0].V)).ToArray()
            ??v.VertsHalf!.Select(x=>new Vector2((float)x.UVs[0].U,(float)x.UVs[0].V)).ToArray();
        var (render,coords,tri)=ReadUv(input,reference);
        static bool Hand(Vector3 p)=>Math.Abs(p.X)>48;
        static bool Hidden(Vector3[] p,Triangle t)=>Hand(p[t.A])&&Hand(p[t.B])&&Hand(p[t.C]);
        void Bake(Vector3[] p,Triangle[] ts,Vector2[] tex) {
            foreach(var t in ts.Where(t=>Hidden(p,t))) {
                var a=tex[t.A]*Size;var b=tex[t.B]*Size;var c=tex[t.C]*Size;
                var lo=Vector2.Min(a,Vector2.Min(b,c));var hi=Vector2.Max(a,Vector2.Max(b,c));
                for(int y=(int)MathF.Floor(lo.Y)-2;y<=hi.Y+2;y++)
                for(int x=(int)MathF.Floor(lo.X)-2;x<=hi.X+2;x++) {
                    var point=new Vector2(x+.5f,y+.5f);
                    static float Edge(Vector2 a,Vector2 b,Vector2 q)=>(b.X-a.X)*(q.Y-a.Y)-(b.Y-a.Y)*(q.X-a.X);
                    float sign=Edge(a,b,c)<0?-1:1;
                    if(sign*Edge(a,b,point)>=-2*(b-a).Length() && sign*Edge(b,c,point)>=-2*(c-b).Length() &&
                       sign*Edge(c,a,point)>=-2*(a-c).Length())Mask[(y&1023)*Size+(x&1023)]=0;
                }
            }
        }
        Bake(points,faces,uv);
        Bake(render,tri,coords);
        void Validate(Vector3[] p,Vector2[] tex) {
            for(int i=0;i<p.Length;i++){
                var t=tex[i]*Size;
                bool masked=Mask[((int)MathF.Floor(t.Y)&1023)*Size+((int)MathF.Floor(t.X)&1023)]==0;
                Require(!masked||Math.Abs(p[i].X)>42,"Mask spills onto exposed skin.");
                Require(masked||Math.Abs(p[i].X)<54,"Hand coverage gap.");
            }
        }
        Validate(points,uv);Validate(render,coords);
        Stock=faces.Where(t=>!Hidden(points,t)).ToArray();
        Jbm=reference.Faces.Where(t=>!Hidden(reference.Points,t)).ToArray();
    }
    internal static (Vector3[],Vector2[],Triangle[]) ReadUv(string input,Reference reference){
        var file=Path.Combine(input,"FemaleUV.bin");
        Require(Hash(file)=="6AC1011EEBEE3D2F88A7ED08DA0BA78A9EBF34D0F3D72CEE2EE22E1A161D0FC3","Unknown JBM UV reference.");
        using var r=new BinaryReader(File.OpenRead(file));
        int count=r.ReadInt32(),indices=r.ReadInt32(),sections=r.ReadInt32();
        r.BaseStream.Position+=12*sections;
        var order=Enumerable.Range(0,indices).Select(_=>r.ReadInt32()).ToArray();
        var render=new Vector3[count];var coords=new Vector2[count];
        for(int i=0;i<count;i++) {
            render[i]=new(r.ReadSingle(),r.ReadSingle(),r.ReadSingle());
            coords[i]=new(r.ReadSingle(),r.ReadSingle());
            r.BaseStream.Position+=12;
        }
        // Correspond by positions, not by vertex number (UV seams split render vertices).
        var tri=Enumerable.Range(0,indices/3).Select(i=>new Triangle(order[3*i],order[3*i+1],order[3*i+2])).ToArray();
        var ids=new HashSet<(int,int,int)>();
        static (int,int,int) Key(Vector3 a)=>((int)MathF.Round(a.X*100),(int)MathF.Round(a.Y*100),(int)MathF.Round(a.Z*100));
        foreach(var a in render)ids.Add(Key(a));
        Require(reference.Points.All(a=>ids.Contains(Key(a))||render.Any(b=>Vector3.DistanceSquared(a,b)<.0001f)),"Mismatched reference vertices.");
        return (render,coords,tri);
    }
}
