using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Text.Json;
using V=System.Numerics.Vector3;
using static Program;

// Optional manual armor adjustments authored in the 3D Fit Studio.
// Neutral edits patch PositionVertexBuffer in-place across all inline LODs;
// morph edits add deltas onto JBM_F_StandardShape or any specific JBM morph target.
sealed class FitOverrides {
    public sealed class Layer {
        public float[]? translate {get;set;}
        public float[]? scale {get;set;}
        public float inflate {get;set;}
        public float[][]? sculpt {get;set;}
        public bool HasEffect =>
            (translate is {Length:3} && (MathF.Abs(translate[0])>1e-5f||MathF.Abs(translate[1])>1e-5f||MathF.Abs(translate[2])>1e-5f)) ||
            (scale is {Length:3} && (MathF.Abs(scale[0]-1f)>1e-5f||MathF.Abs(scale[1]-1f)>1e-5f||MathF.Abs(scale[2]-1f)>1e-5f)) ||
            MathF.Abs(inflate)>1e-5f ||
            (sculpt is {Length:>0} && sculpt.Any(s=>s is {Length:>=4}&&(MathF.Abs(s[1])>1e-5f||MathF.Abs(s[2])>1e-5f||MathF.Abs(s[3])>1e-5f)));
    }
    public sealed class DyeSlot {
        public int slot {get;set;}
        public int channel {get;set;}
        public string? colorParam {get;set;}
    }
    public sealed class MeshEdit {
        public Layer? neutral {get;set;}
        public Dictionary<string,Layer>? morphs {get;set;}
        public DyeSlot[]? dyes {get;set;}
    }

    readonly Dictionary<string,MeshEdit> edits=new(StringComparer.OrdinalIgnoreCase);

    public static FitOverrides Load(){
        var result=new FitOverrides();
        string? path=Environment.GetEnvironmentVariable("JAC_FIT_OVERRIDES");
        if(string.IsNullOrWhiteSpace(path)||!File.Exists(path))return result;
        var parsed=JsonSerializer.Deserialize<Dictionary<string,MeshEdit>>(File.ReadAllText(path));
        if(parsed!=null)foreach(var (k,v) in parsed)result.edits[k]=v;
        return result;
    }

    public bool TryGet(string meshPath,out MeshEdit edit)=>edits.TryGetValue(meshPath,out edit!);

    public static V[] SmoothNormals(V[] pts,Triangle[] faces){
        var n=new V[pts.Length];
        foreach(var (a,b,c) in faces){
            var cross=V.Cross(pts[c]-pts[a],pts[b]-pts[a]);
            n[a]+=cross;n[b]+=cross;n[c]+=cross;
        }
        for(int i=0;i<n.Length;i++)if(n[i].LengthSquared()>1e-16f)n[i]=V.Normalize(n[i]);
        return n;
    }

    public static V[] EvaluateLayer(Layer layer,V[] basePts,Triangle[] faces){
        int nv=basePts.Length;
        var delta=new V[nv];
        V lo=new(float.MaxValue),hi=new(float.MinValue);
        for(int i=0;i<nv;i++){lo=V.Min(lo,basePts[i]);hi=V.Max(hi,basePts[i]);}
        V center=(lo+hi)*0.5f;
        V tr=layer.translate is {Length:3}?new V(layer.translate[0],layer.translate[1],layer.translate[2]):V.Zero;
        V sc=layer.scale is {Length:3}?new V(layer.scale[0],layer.scale[1],layer.scale[2]):V.One;
        tr=V.Clamp(tr,new(-50),new(50));
        sc=V.Clamp(sc,new(0.25f),new(2.5f));
        float inf=Math.Clamp(layer.inflate,-15f,15f);
        V[]? normals=MathF.Abs(inf)>1e-5f?SmoothNormals(basePts,faces):null;
        for(int i=0;i<nv;i++){
            V rel=basePts[i]-center;
            V d=new V(rel.X*(sc.X-1f),rel.Y*(sc.Y-1f),rel.Z*(sc.Z-1f))+tr;
            if(normals!=null)d+=normals[i]*inf;
            delta[i]=d;
        }
        if(layer.sculpt!=null){
            foreach(var rec in layer.sculpt){
                if(rec is not {Length:>=4})continue;
                int vi=(int)MathF.Round(rec[0]);
                if(vi<0||vi>=nv)continue;
                V sd=V.Clamp(new V(rec[1],rec[2],rec[3]),new(-30),new(30));
                delta[vi]+=sd;
            }
        }
        return delta;
    }

    public bool ApplyNeutral(string meshPath,byte[] data,USkeletalMesh mesh,V[][] lodPoints,Triangle[][] lodFaces){
        if(!edits.TryGetValue(meshPath,out var edit)||edit.neutral is not {HasEffect:true} layer)return false;
        var orig0=(V[])lodPoints[0].Clone();
        var delta0=EvaluateLayer(layer,orig0,lodFaces[0]);
        var surface=lodPoints.Length>1?new Surface(orig0,lodFaces[0]):null;
        var layout=new InlineLayout(data,mesh);
        Require(layout.LodCount==lodPoints.Length,"Neutral edit LOD count mismatch");
        for(int l=0;l<lodPoints.Length;l++){
            var pts=lodPoints[l];
            int posOff=layout.Positions(data,pts,l);
            for(int i=0;i<pts.Length;i++){
                V d;
                if(l==0)d=delta0[i];
                else{var h=surface!.Near(pts[i]);d=h.Face.Blend(delta0,h.Weights);}
                pts[i]+=d;
                Require(float.IsFinite(pts[i].LengthSquared())&&pts[i].Length()<750,"Manual armor edit out of bounds");
                int o=posOff+i*12;
                BitConverter.TryWriteBytes(data.AsSpan(o),pts[i].X);
                BitConverter.TryWriteBytes(data.AsSpan(o+4),pts[i].Y);
                BitConverter.TryWriteBytes(data.AsSpan(o+8),pts[i].Z);
            }
        }
        // Expand FBoxSphereBounds (56 bytes before Materials: Origin 24B, BoxExtent 24B, SphereRadius 8B as double)
        // so moved/scaled armor is never frustum-culled.
        int bOff=layout.Materials-56;
        if(bOff>=layout.Header){
            V lo=new(float.MaxValue),hi=new(float.MinValue);
            foreach(var p in lodPoints[0]){lo=V.Min(lo,p);hi=V.Max(hi,p);}
            double ox=BitConverter.ToDouble(data,bOff),oy=BitConverter.ToDouble(data,bOff+8),oz=BitConverter.ToDouble(data,bOff+16);
            double ex=BitConverter.ToDouble(data,bOff+24),ey=BitConverter.ToDouble(data,bOff+32),ez=BitConverter.ToDouble(data,bOff+40);
            double sr=BitConverter.ToDouble(data,bOff+48);
            double minX=Math.Min(ox-ex,lo.X-2),maxX=Math.Max(ox+ex,hi.X+2);
            double minY=Math.Min(oy-ey,lo.Y-2),maxY=Math.Max(oy+ey,hi.Y+2);
            double minZ=Math.Min(oz-ez,lo.Z-2),maxZ=Math.Max(oz+ez,hi.Z+2);
            double nox=(minX+maxX)*0.5,noy=(minY+maxY)*0.5,noz=(minZ+maxZ)*0.5;
            double nex=(maxX-minX)*0.5,ney=(maxY-minY)*0.5,nez=(maxZ-minZ)*0.5;
            double nsr=Math.Max(sr,Math.Sqrt(nex*nex+ney*ney+nez*nez));
            BitConverter.TryWriteBytes(data.AsSpan(bOff),nox);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+8),noy);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+16),noz);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+24),nex);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+32),ney);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+40),nez);
            BitConverter.TryWriteBytes(data.AsSpan(bOff+48),nsr);
        }
        return true;
    }

    public void ApplyMorphs(string meshPath,V[][] lodPoints,Triangle[][] lodFaces,Dictionary<string,V[]>[] lodDeltas){
        if(!edits.TryGetValue(meshPath,out var edit)||edit.morphs==null||edit.morphs.Count==0)return;
        Surface? surface=null;
        foreach(var (target,layer) in edit.morphs){
            if(layer is not {HasEffect:true})continue;
            var base0=lodDeltas[0].TryGetValue(target,out var existing0)
                ? lodPoints[0].Zip(existing0,V.Add).ToArray()
                : lodPoints[0];
            var delta0=EvaluateLayer(layer,base0,lodFaces[0]);
            if(!delta0.Any(v=>v.LengthSquared()>1e-6f))continue;
            if(lodPoints.Length>1)surface??=new Surface(lodPoints[0],lodFaces[0]);
            for(int l=0;l<lodPoints.Length;l++){
                int nv=lodPoints[l].Length;
                if(!lodDeltas[l].TryGetValue(target,out var arr)){arr=new V[nv];lodDeltas[l][target]=arr;}
                for(int i=0;i<nv;i++){
                    V d;
                    if(l==0)d=delta0[i];
                    else{var h=surface!.Near(lodPoints[l][i]);d=h.Face.Blend(delta0,h.Weights);}
                    arr[i]+=d;
                }
            }
        }
    }
}
