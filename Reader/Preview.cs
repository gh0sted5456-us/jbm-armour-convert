using V=System.Numerics.Vector3;
using System.Buffers.Binary;
using System.IO.Compression;

// Local colour-coded orthographic fit preview, no textures or engine required.
sealed class Preview {
    const int W=1560,H=960;
    readonly float[] z=Enumerable.Repeat(float.NegativeInfinity,W*H).ToArray();
    readonly byte[] rgb=new byte[3*W*H+H];
    public Preview(){
        for(int i=0;i<H;i++)for(int j=0;j<W;j++)Pixel(j,i,0x172132,1);
    }
    void Pixel(int x,int y,int color,float k){
        int i=y*(W*3+1)+x*3+1;
        rgb[i]=(byte)((color>>16)*k);rgb[i+1]=(byte)(((color>>8)&255)*k);rgb[i+2]=(byte)((color&255)*k);
    }
    public void Draw(V[] points,Triangle[] faces,int[]? slots=null,bool hand=false){
        int[] palette={0xb1c3d7,0x8593a7,0x9f6444,0xe8b548,0xa3b2c9,0x8698b3,0x63dada};
        var q=points.Select(p=>hand?new V((60-p.X)*32+W/2,(105-p.Z)*32+H/2,p.Y):new V(-p.X*10+W/2,(132-p.Z)*10+H/2,p.Y)).ToArray();
        for(int i=0;i<faces.Length;i++){
            var t=faces[i];V a=q[t.A],b=q[t.B],c=q[t.C];
            V ab=b-a,ac=c-a,n=V.Cross(ab,ac);
            if(Math.Abs(n.Z)<1e-7)continue;
            var low=V.Min(a,V.Min(b,c));var high=V.Max(a,V.Max(b,c));
            float k=.38f+.62f*Math.Abs(V.Dot(V.Normalize(n),new V(-.36f,-.48f,.8f)));
            int color=slots==null?0xff9475:palette[slots[i]];
            for(int y=Math.Max(0,(int)low.Y);y<=Math.Min(H-1,high.Y);y++)
            for(int x=Math.Max(0,(int)low.X);x<=Math.Min(W-1,high.X);x++){
                float u=((x-a.X)*ac.Y-(y-a.Y)*ac.X)/n.Z,v=(ab.X*(y-a.Y)-ab.Y*(x-a.X))/n.Z;
                if(u<0||v<0||u+v>1)continue;
                float depth=a.Z+u*ab.Z+v*ac.Z;
                if(depth<=z[y*W+x])continue;
                z[y*W+x]=depth;Pixel(x,y,color,k);
            }
        }
    }
    public void Save(string path){
        using var f=File.Create(path);
        f.Write(new byte[]{137,80,78,71,13,10,26,10});
        void Chunk(string type,byte[] bytes){
            Span<byte> word=stackalloc byte[4];
            BinaryPrimitives.WriteInt32BigEndian(word,bytes.Length);
            f.Write(word);
            byte[] data=[..System.Text.Encoding.ASCII.GetBytes(type),..bytes];
            f.Write(data);
            BinaryPrimitives.WriteUInt32BigEndian(word,System.IO.Hashing.Crc32.HashToUInt32(data));
            f.Write(word);
        }
        byte[] header=new byte[13];
        BinaryPrimitives.WriteInt32BigEndian(header,W);
        BinaryPrimitives.WriteInt32BigEndian(header.AsSpan(4),H);
        header[8]=8;header[9]=2;
        Chunk("IHDR",header);
        using var m=new MemoryStream();
        using(var zip=new ZLibStream(m,CompressionLevel.Fastest,true))zip.Write(rgb);
        Chunk("IDAT",m.ToArray());Chunk("IEND",[]);
    }
}
