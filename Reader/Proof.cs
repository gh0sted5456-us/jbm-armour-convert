using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Text.Json;
using V=System.Numerics.Vector3;
using static Program;

static class Proof {
    internal static V[] Points(FStaticLODModel l) {
        var v=l.VertexBufferGPUSkin;
        return v.VertsFloat?.Select(a=>new V(a.Pos.X,a.Pos.Y,a.Pos.Z)).ToArray()
            ?? v.VertsHalf!.Select(a=>new V(a.Pos.X,a.Pos.Y,a.Pos.Z)).ToArray();
    }
    internal static Triangle[] Faces(FStaticLODModel l) {
        var t=l.Indices!;
        return Enumerable.Range(0,t.Length/3).Select(i=>new Triangle((int)t[i*3],(int)t[i*3+1],(int)t[i*3+2])).ToArray();
    }
    record Audit(string Pose,int SampledVertices,int Inside,int SignDisagreements,int Crossings,float MinCm,float MaxMoveCm);
    static Audit Check(string name,Surface surface,V[] q,Triangle[] tris,V[] neutral,Surface? full=null,Triangle[]? visible=null) {
        float[] distances=new float[q.Length];
        int crossings=0;
        int disagreements=0;
        var keep=visible?.ToHashSet();
        Parallel.For(0,q.Length,i=>{
            var nearest=(full??surface).Near(q[i]);
            if(keep!=null&&!keep.Contains(nearest.Face)){distances[i]=float.PositiveInfinity;return;}
            float d=nearest.Distance;
            if(full!=null && d<-.01f && !full.Inside(q[i])){
                Interlocked.Increment(ref disagreements);
                d=-d;
            }
            distances[i]=d;
        });
        distances=distances.Where(x=>!float.IsPositiveInfinity(x)).ToArray();
        Parallel.For(0,tris.Length,i=>{
            var (a,b,c)=tris[i];
            if(surface.Crosses(q[a],q[b],q[c])) Interlocked.Increment(ref crossings);
        });
        Require(distances.All(float.IsFinite),"Nonfinite fit.");
        return new(name,distances.Length,distances.Count(x=>x<-.01f),disagreements,crossings,distances.Min(),q.Zip(neutral,V.Distance).Max());
    }
    static V Push(V x, Surface body, float margin) {
        var h=body.Near(x);
        if(h.Distance>=margin)return x;
        V direction=Math.Abs(h.Distance)<.0001f?h.Normal:(x-h.Point)/h.Distance;
        return h.Point+direction*margin;
    }
    // Diffuse corrections in a spatial grid so split seams and separate plates
    // receive the same displacement. Keep the high-frequency surface detail.
    static V[] Smooth(V[] x,V[] d,float step) {
        var min=x.Aggregate(V.Min)-new V(3*step);
        var max=x.Aggregate(V.Max)+new V(3*step);
        var size=(max-min)/step;
        int width=1+(int)size.X,row=width*(1+(int)size.Y);
        var grid=new System.Numerics.Vector4[row*(1+(int)size.Z)];
        for(int i=0;i<x.Length;i++){
            var r=(x[i]-min)/step+new V(.5f);
            grid[(int)r.X+(int)r.Y*width+(int)r.Z*row]+=new System.Numerics.Vector4(d[i],1);
        }
        var tmp=new System.Numerics.Vector4[grid.Length];
        foreach(int s in new[]{1,width,row,1,width,row}) {
            for(int i=s;i<grid.Length-s;i++)tmp[i]=grid[i]*2+grid[i-s]+grid[i+s];
            (tmp,grid)=(grid,tmp);
        }
        var result=new V[x.Length];
        for(int i=0;i<x.Length;i++){
            var r=(x[i]-min)/step;
            int j=(int)r.X+(int)r.Y*width+(int)r.Z*row;
            r-=new V((int)r.X,(int)r.Y,(int)r.Z);
            System.Numerics.Vector4 accum=default;
            for(int k=0;k<8;k++){
                int a=k&1,b=(k>>1)&1,c=k>>2;
                accum+=grid[j+a+b*width+c*row]*(a==1?r.X:1-r.X)*(b==1?r.Y:1-r.Y)*(c==1?r.Z:1-r.Z);
            }
            result[i]=new V(accum.X,accum.Y,accum.Z)/accum.W;
        }
        return result;
    }
    static V[] Fit(V[] original,Surface stock,Surface jbm) {
        var q=new V[original.Length];
        Parallel.For(0,q.Length,i=>{
            var x=original[i];
            // M358 RBBB waist correction in cm, restricted to the torso.
            var hip=MathF.Exp(-MathF.Pow((x.Z-99)/16,2))*Math.Clamp((34-Math.Abs(x.X))/12,0,1);
            x+=hip*new V(x.X*.22f,Math.Min(x.Y,0)*.32f-1.2f,0);

            q[i]=x;
        });
        var delta=new V[q.Length];
        foreach(float step in new[]{3f,2f,1.5f,1f,1f,1f,1f}) {
            Parallel.For(0,q.Length,i=>delta[i]=Push(Push(q[i],jbm,1.35f),stock,1.35f)-q[i]);
            var correction=Smooth(q,delta,step);
            for(int i=0;i<q.Length;i++)q[i]+=correction[i];
        }
        Parallel.For(0,q.Length,i=>{
            float gap=.85f;
            for(int j=0;j<3;j++)q[i]=Push(Push(q[i],jbm,gap),stock,gap);
        });
        for(int i=0;i<q.Length;i++)q[i]=V.Lerp(q[i],original[i],Math.Clamp((Math.Abs(original[i].X)-51)/5,0,1));
        return q;
    }
    internal static (string[],string[]) Pin(string stem){
        string[] source={stem+".pak",stem+".utoc",stem+".ucas"};
        var hashes=source.Select(Hash).ToArray();
        Require(hashes.SequenceEqual(new[]{"75E7144577253917F6DA7312EF5E585B12FB728226A22B0938323751A6B555CD","3BA6145311CD9BFA6FC1E088B3E3580B8C73ECA3ACF29EA9481F3F7B30297B91","2B0B9686F3F9E027F66FE7939C50646433A04ABC28A0CA110B8FBA847CD87639"}),"Unrecognised RBBB revision. Steel proof requires the verified original trio.");
        return (source,hashes);
    }
    public static void Run(USkeletalMesh mesh,USkeletalMesh body,string input,string output,string stem) {
        var (source,hashes)=Pin(stem);
        var reference=new Reference(input);
        var l=mesh.LODModels![0];
        var original=Points(l);var tris=Faces(l);
        var b=body.LODModels![0];
        var stock=new Surface(Points(b),Faces(b));
        var jbm=new Surface(reference.Points,reference.Faces);
        var mask=new Gloves(b,Points(b),Faces(b),reference,input);
        var before=Check("raw",stock,original,tris,original);
        var fitted=Fit(original,stock,jbm);
        int[] slots=new int[tris.Length];
        foreach(var s in l.Sections) Array.Fill(slots,(int)s.MaterialIndex,s.BaseIndex/3,s.NumTriangles);
        void Render(string label,V[] q,V[] skin,Triangle[] skinFaces,bool hand=false) {
            var preview=new Preview();
            preview.Draw(skin,skinFaces,null,hand);
            preview.Draw(q,tris,slots,hand);
            preview.Save(Path.Combine(output,label+".png"));
        }
        Render("Vanilla",fitted,Points(b),mask.Stock);
        Render("Gauntlet",fitted,Points(b),mask.Stock,true);
        Render("Original",original,Points(b),Faces(b));
        var unmasked=Check("No mask",stock,fitted,tris,original);
        var off=Check("Vanilla",new Surface(Points(b),mask.Stock),fitted,tris,original,stock,mask.Stock);
        var zero=Check("JBM neutral",new Surface(reference.Points,mask.Jbm),fitted,tris,original,jbm,mask.Jbm);
        Console.WriteLine(off);Console.WriteLine(zero);
        var hit=new Hit[fitted.Length];
        Parallel.For(0,hit.Length,i=>hit[i]=jbm.Near(fitted[i]));
        var morphs=new Dictionary<string,V[]>();
        foreach(var (name,delta) in reference.Morphs) {
            var movement=hit.Select(h=>h.Face.Blend(delta,h.Weights)).ToArray();
            if(!movement.Any(x=>x.LengthSquared()>1e-6f))continue;
            // Smooth the deformation field, never the underlying plate relief.
            if(movement.Max(x=>x.LengthSquared())>1) {
                var smooth=Smooth(fitted,movement,2.2f);
                for(int i=0;i<movement.Length;i++){
                    float scale=Math.Clamp((50-Math.Abs(fitted[i].X))/8,0,1);
                    var change=smooth[i]-movement[i];
                    movement[i]+=change*scale*Math.Min(1f,.42f/Math.Max(.001f,change.Length()));
                }
            }
            morphs.Add(name,movement);
        }
        Console.WriteLine($"Transferred {morphs.Count} morphs");
        var poses=new List<Audit>{off,zero};
        void Test(string label,params (string name,float value)[] sliders) {
            var q=fitted.ToArray();var skin=reference.Points.ToArray();
            foreach(var (name,value) in sliders){
                var d=morphs[name];var sd=reference.Morphs[name];
                for(int i=0;i<q.Length;i++)q[i]+=value*d[i];
                for(int i=0;i<skin.Length;i++)skin[i]+=value*sd[i];
            }
            var result=Check(label,new Surface(skin,mask.Jbm),q,tris,fitted,new Surface(skin,reference.Faces),mask.Jbm);
            if(sliders.Length==1 && (result.Crossings>0 || result.Inside>0)){
                // Clearance takes precedence over smoothing. Retry with exact barycentric transfer.
                var d=reference.Morphs[label];
                morphs[label]=hit.Select(h=>h.Face.Blend(d,h.Weights)).ToArray();
                q=fitted.Zip(morphs[label],(a,b)=>a+b).ToArray();
                result=Check(label,new Surface(skin,mask.Jbm),q,tris,fitted,new Surface(skin,reference.Faces),mask.Jbm);
            }
            if(result.Crossings>0||result.Inside>0)Console.WriteLine(result);
            if(label=="Combined")Render(label,q,skin,mask.Jbm);
            poses.Add(result);
        }
        foreach(string key in morphs.Keys)
            Test(key,(key,1));
        Test("Combined",("JBM_F_BreastVolume",1),("JBM_F_BodyFat",.75f),("JBM_F_ChestDay",.5f));
        Test("Half",("JBM_F_BreastVolume",.5f),("JBM_F_MuscleGain",.5f));
        var artifact=Export.Save(output,mesh,body,fitted,tris,morphs,mask.Mask);
        Require(hashes.SequenceEqual(source.Select(Hash)),"Source changed during proof.");
        bool geometryPassed=morphs.Count==59 && poses.Count==63 &&
            poses.All(x=>x.Crossings==0&&x.Inside==0&&x.SampledVertices>50000 && x.MinCm>0) &&
            poses.Skip(2).All(x=>x.MaxMoveCm>.001f);
        var report=new {geometryPassed,gameTested=false,cooked=false,artifact,hashes,before,unmasked,poses,targets=morphs.Keys};
        File.WriteAllText(Path.Combine(output,"proof.json"),JsonSerializer.Serialize(report,new JsonSerializerOptions{WriteIndented=true}));
        Console.WriteLine($"Offline geometry: {geometryPassed}, {poses.Count} poses. No game package written.");
        Require(geometryPassed,"Steel proof held. Inspect proof.json before proceeding.");
    }
}
