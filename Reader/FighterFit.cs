using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using System.Numerics;
using V=System.Numerics.Vector3;
using static Program;

static class FighterFit {
    record Counts(int Torso,int Gloves);
    // Sample the original BC1 skin mask at each intersecting edge. Counts are diagnostics,
    // not a guarantee about bilinear filtering, motion or the game's hiding rules.
    public static object Measure(DefaultFileProvider provider,char sex,V[] p,Triangle[] faces,
        Dictionary<string,V[]> decoded,bool jbm,bool standalone,V[]? chest){
        var body=provider.LoadPackageObject<USkeletalMesh>(
            $"RSDragonwilds/Content/Art/Skeleton/Player/Body/{sex}_MED_Body_A_01/SK_{sex}_MED_Body_A_01");
        var mask=provider.LoadPackageObject<UTexture2D>(
            $"RSDragonwilds/Content/{Fighter.Assets(standalone)}Armour/FighterTorso/{sex}_MED/T_{sex}_BODY_FighterTorso_BM");
        var mip=mask.GetFirstMip()!;
        int size=mip.SizeX;
        var bc=mip.BulkData!.Data!;
        Require(mask.Format.ToString()=="PF_DXT1"&&size==512&&mip.SizeY==size&&bc.Length==size*size/2,"Mask mip");
        bool Visible(Vector2 uv){
            int x=(int)MathF.Floor(uv.X*size)&511,y=(int)MathF.Floor(uv.Y*size)&511;
            int start=(y/4*128+x/4)*8;
            int a=BitConverter.ToUInt16(bc,start),b=BitConverter.ToUInt16(bc,start+2);
            int r=a>>11,s=b>>11;
            int index=bc[start+4+y%4]>>(2*(x%4))&3;
            int value=index switch {0=>r,1=>s,2=>a>b?(2*r+s)/3:(r+s)/2,_=>a>b?(r+2*s)/3:0};
            return value>=16;
        }
        var lod=body.LODModels![0];
        var skin=Proof.Points(lod);
        var triangles=Proof.Faces(lod);
        var buffer=lod.VertexBufferGPUSkin;
        var uv=buffer.VertsFloat?.Select(x=>new Vector2(x.UVs[0].U,x.UVs[0].V)).ToArray()
            ??buffer.VertsHalf!.Select(x=>new Vector2((float)x.UVs[0].U,(float)x.UVs[0].V)).ToArray();
        var visible=triangles.Where(t=>Visible((uv[t.A]+uv[t.B]+uv[t.C])/3)).ToArray();
        Require(visible.Length>0&&visible.Length<triangles.Length,"No mask coverage");
        var bodyNames=body.MorphTargets?.Select(x=>x.ResolvedObject!.Name.Text).ToArray()??[];
        Console.WriteLine($"Body vertices {skin.Length}, {bodyNames.Length} morphs, visible faces {visible.Length}/{triangles.Length}");
        Require(jbm?bodyNames.Length>0:bodyNames.Length==0,"Wrong body mounted for test");
        bool Sample(Triangle t,V w)=>Visible(uv[t.A]*w.X+uv[t.B]*w.Y+uv[t.C]*w.Z);
        Counts Count(V[] q,V[] mesh){
            var surface=new Surface(mesh,triangles);
            int torso=0,gloves=0;
            Parallel.For(0,faces.Length,i=>{
                var (a,b,c)=faces[i];
                if(!surface.Crosses(q[a],q[b],q[c],Sample))return;
                if(i<5088)Interlocked.Increment(ref torso);
                else Interlocked.Increment(ref gloves);
            });
            return new Counts(torso,gloves);
        }
        var original=Count(p,skin);
        if(jbm&&decoded.TryGetValue("JBM_F_StandardShape",out var standard))
            p=p.Zip(standard,V.Add).ToArray();
        var neutral=Count(p,skin);
        Console.WriteLine($"Unconverted on this body {original}");
        // Synthetic joint translations test weight transfer, not the game's physics.
        var motion=new List<object>();
        if(jbm&&chest!=null){
            var bodyChest=FighterRig.Weights(body);
            foreach(var offset in new V[]{new(0,-2,0),new(0,0,2),new(0,0,-2),new(1,0,0)}){
                V Shift(V v,V weights)=>v+offset*(weights.X+weights.Y);
                var deformed=skin.Zip(bodyChest,Shift).ToArray();
                int rigid=Count(p,deformed).Torso;
                int bound=Count(p.Zip(chest,Shift).ToArray(),deformed).Torso;
                Console.WriteLine($"Simulated joint offset {offset} cm, rigid {rigid}, weighted {bound}");
                motion.Add(new {offsetCm=new[]{offset.X,offset.Y,offset.Z},rigid,bound});
            }
        }
        var tests=new Dictionary<string,Counts>();
        Counts? combined=null;
        if(jbm){
            var combinedBody=skin.ToArray();
            var combinedArmour=p.ToArray();
            int selected=0;
            var gpu=lod.MorphTargetVertexInfoBuffers!;
            foreach(var (name,delta) in decoded){
                if(name=="JBM_F_StandardShape")continue;
                int m=Array.IndexOf(bodyNames,name);
                Require(m>=0,"Installed JBM body missing "+name);
                var q=skin.ToArray();
                for(int i=0;i<gpu.BatchesPerMorph[m];i++){
                    var batch=gpu.MorphData[gpu.BatchStartOffsetPerMorph[m]+i];
                    foreach(var d in batch.QuantizedDelta)
                        q[d.Index]+=new V(d.Position.X+batch.PositionMin.X,d.Position.Y+batch.PositionMin.Y,d.Position.Z+batch.PositionMin.Z)*gpu.PositionPrecision;
                }
                if(name.EndsWith("_ChestDay")||name.EndsWith("_Biceps")||name=="JBBB_HandSize"){
                    selected++;
                    for(int i=0;i<q.Length;i++)combinedBody[i]+=.5f*(q[i]-skin[i]);
                    for(int i=0;i<p.Length;i++)combinedArmour[i]+=.5f*delta[i];
                }
                tests.Add(name,Count(p.Zip(delta,V.Add).ToArray(),q));
            }
            Require(selected==3,"Combination test missing targets");
            combined=Count(combinedArmour,combinedBody);
            if(sex=='F')Require(neutral.Torso<original.Torso,"Fixed shape failed to improve torso coverage");
        }
        Console.WriteLine($"Approximate masked crossings neutral {neutral}, highest torso {tests.Values.DefaultIfEmpty(neutral).Max(c=>c.Torso)}, gloves {tests.Values.DefaultIfEmpty(neutral).Max(c=>c.Gloves)}");
        return new {motion,bodyVertices=skin.Length,visibleCentroids=visible.Length,originalCrossings=original,neutralCrossings=neutral,halfChestBicepsHands=combined,singleSliderCrossings=tests};
    }
}
