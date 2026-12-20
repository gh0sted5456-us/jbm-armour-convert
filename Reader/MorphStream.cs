using System.Numerics;
using V=System.Numerics.Vector3;
using static Program;

// UE 5.6 desktop compressed morph stream. Each batch addresses up to 64 vertices.
// No engine binaries, editor process or DDC are used for mesh serialization.
sealed class MorphStream {
    public static readonly float Precision=BitConverter.Int32BitsToSingle(0x3951b717);
    public const float NormalStep=1f/2048;
    readonly List<int> words=[],starts=[],counts=[];
    readonly List<int[]> headers=[];
    readonly List<Vector4> minima=[],maxima=[];
    readonly int[][] rows=Enumerable.Range(0,64).Select(_=>new int[7]).ToArray();
    int used;
    void Emit(){
        if(used==0)return;
        Span<int> lo=stackalloc int[7], hi=stackalloc int[7], width=stackalloc int[7];
        lo.Fill(int.MaxValue);hi.Fill(int.MinValue);
        for(int i=0;i<used;i++)for(int j=0;j<7;j++){
            lo[j]=Math.Min(lo[j],rows[i][j]);hi[j]=Math.Max(hi[j],rows[i][j]);
        }
        for(int j=0;j<7;j++)width[j]=32-BitOperations.LeadingZeroCount((uint)(hi[j]-lo[j]));
        bool tangent=lo[4]!=0||lo[5]!=0||lo[6]!=0||hi[4]!=0||hi[5]!=0||hi[6]!=0;
        headers.Add([words.Count*4,width[0]|width[1]<<5|width[2]<<10|width[3]<<15|
            (tangent?1<<20:0)|used<<21,lo[0],lo[1],lo[2],lo[3],
            width[4]|width[5]<<5|width[6]<<10,lo[4],lo[5],lo[6]]);
        ulong pending=0;int bits=0;
        for(int i=0;i<used;i++)for(int j=0;j<(tangent?7:4);j++){
            pending|=(ulong)(rows[i][j]-lo[j])<<bits;bits+=width[j];
            if(bits>=32){words.Add((int)pending);pending>>=32;bits-=32;}
        }
        if(bits!=0)words.Add((int)pending);
        used=0;
    }
    public (int count,int[] sections) Add(V[] delta,V[] normalDelta,int[] section,bool allowEmpty=false) {
        var min=Vector4.Zero;var max=Vector4.Zero;
        var sections=new SortedSet<int>();int count=0;
        starts.Add(headers.Count);
        for(int i=0;i<delta.Length;i++){
            V v=delta[i],n=normalDelta[i];
            var row=rows[used];
            row[0]=i-used;
            bool changed=false;
            for(int j=0;j<3;j++){
                row[1+j]=checked((int)MathF.Round(v[j]/Precision));
                row[4+j]=checked((int)MathF.Round(n[j]/NormalStep));
                changed|=row[1+j]!=0||row[4+j]!=0;
                min[j]=Math.Min(min[j],v[j]);max[j]=Math.Max(max[j],v[j]);
                min.W=Math.Min(min.W,n[j]);max.W=Math.Max(max.W,n[j]);
            }
            if(!changed)continue;
            sections.Add(section[i]);count++;
            if(++used==64)Emit();
        }
        Emit();
        minima.Add(min);maxima.Add(max);counts.Add(headers.Count-starts[^1]);
        if(!allowEmpty)Require(count>0,"Morph lost in compression");
        return (count,sections.ToArray());
    }
    public (int count,int[] sections) AddEmpty() {
        starts.Add(headers.Count);
        minima.Add(Vector4.Zero);
        maxima.Add(Vector4.Zero);
        counts.Add(0);
        return (0,[]);
    }
    public void Write(BinaryWriter w){
        w.Write(headers.Count*10+words.Count+3);
        foreach(var header in headers){
            w.Write(header[0]+headers.Count*40);
            for(int i=1;i<10;i++)w.Write(header[i]);
        }
        foreach(int v in words)w.Write(v);
        w.Write(new byte[12]);
        foreach(var a in new[]{minima,maxima}){
            w.Write(a.Count);
            foreach(var q in a){w.Write(q.X);w.Write(q.Y);w.Write(q.Z);w.Write(q.W);}
        }
        foreach(var a in new[]{starts,counts}){w.Write(a.Count);foreach(int v in a)w.Write(v);}
        w.Write(headers.Count);w.Write(Precision);w.Write(NormalStep);
    }
}
