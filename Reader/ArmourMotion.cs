using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using V=System.Numerics.Vector3;
using static Program;

// Local JBM body weights in the existing 5110-point fit reference order.
// No source mesh, animation blueprint, or body package is copied to a mod.
static class ArmourMotion {
    public static bool Enabled=>Environment.GetEnvironmentVariable("JAC_JIGGLE")!="0";
    static readonly string[] Channels=["JBBB_Breast_L","JBBB_Breast_R","JBBB_Belly","JBBB_Thigh_L","JBBB_Thigh_R","JBBB_Butt_L","JBBB_Butt_R"];
    const string Profile="Motion-v1.bin";
    public static void Capture(DefaultFileProvider provider,string input){
        using var output=new MemoryStream();
        using var w=new BinaryWriter(output);
        foreach(char sex in "FM"){
            string key=$"RSDragonwilds/Content/Art/Skeleton/Player/Body/{sex}_MED_Body_A_01/SK_{sex}_MED_Body_A_01";
            var skin=provider.LoadPackageObject<USkeletalMesh>(key);
            var lod=skin.LODModels![0];var bones=skin.ReferenceSkeleton.FinalRefBoneInfo;
            var raw=provider.Files[key+".uasset"].Read();
            int n=bones.Length;
            int info=Enumerable.Range(0,raw.Length-10000).Single(i=>BitConverter.ToInt32(raw,i)==n&&BitConverter.ToInt32(raw,i+4+n*12)==n);
            int poses=info+8+n*12;
            var pos=Proof.Points(lod);
            var reference=new Reference(input,sex=='M');
            var map=reference.Points.Select(pt=>{
                int best=-1;float min=.0001f;
                for(int i=0;i<pos.Length;i++){float d=V.DistanceSquared(pt,pos[i]);if(d<min){best=i;min=d;}}
                Require(best>=0,"JBM topology mismatch "+sex+" "+pt);return best;
            }).ToArray();
            foreach(var name in Channels){
                int j=Array.FindIndex(bones,b=>b.Name.Text==name);
                Require(j>=0&&BitConverter.ToInt32(raw,info+12+j*12)==bones[j].ParentIndex,"Unexpected bone "+name);
                var parent=bones[bones[j].ParentIndex].Name.Text;
                w.Write(parent);w.Write(raw,poses+80*j,80);
                var field=Weights(skin,[name]);
                foreach(int v in map)w.Write(field[v]);
                Console.WriteLine($"{sex} {name} parent {parent} active {map.Count(v=>field[v]>0)} peak {field.Max()}");
            }
        }
        string path=Path.Combine(input,Profile);
        if(File.Exists(path))Require(File.ReadAllBytes(path).SequenceEqual(output.ToArray()),"Existing motion profile differs");
        else File.WriteAllBytes(path,output.ToArray());
        Console.WriteLine(Hash(path));
    }

    internal static float[] Weights(USkeletalMesh mesh,string[] channels){
        var lod=mesh.LODModels![0];
        var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo;
        var result=new float[lod.NumVertices*channels.Length];
        foreach(var s in lod.Sections!){
            for(int v=(int)s.BaseVertexIndex;v<s.BaseVertexIndex+s.NumVertices;v++){
                var inf=lod.VertexBufferGPUSkin.VertsFloat?[v].Infs??lod.VertexBufferGPUSkin.VertsHalf![v].Infs!;
                for(int k=0;k<inf.BoneWeight!.Length;k++){
                    if(inf.BoneWeight[k]==0)continue;
                    int index=Array.IndexOf(channels,bones[s.BoneMap[inf.BoneIndex![k]]].Name.Text);
                    if(index>=0)result[v*channels.Length+index]+=inf.BoneWeight[k]/(inf.bUse16BitBoneWeight?65535f:255f);
                }
            }
        }
        return result;
    }
    public record Binding(string[] Names,float[] Values){
        public int Vertices=>Enumerable.Range(0,Values.Length/Names.Length).Count(i=>Values.AsSpan(i*Names.Length,Names.Length).ContainsAnyExcept(0f));
        public void Check(USkeletalMesh mesh){
            Require(Weights(mesh,Names).SequenceEqual(Values),"Motion skin weights changed");
        }
        public V[] Chest()=>Enumerable.Range(0,Values.Length/Names.Length).Select(i=>new V(Values[i*Names.Length],Values[i*Names.Length+1],0)).ToArray();
    }
    // Append joint references. Keep original indices and leave Fighter gloves untouched.
    public static (string[],byte[],Binding) Extend(string input,char sex,bool legs,string[] names,byte[] src,Hit[] hits,FStaticLODModel lod,bool fighter=false){
        var path=Path.Combine(input,Profile);
        Require(Hash(path)=="CE1DFC41B2A59CFEE8D6DEC9292C284C9208261F6E226D6DE93882104AF706D6","Missing or incompatible JBM motion profile");
        var channels=legs?Channels[2..]:Channels[..3];
        int added=channels.Length;
        var fields=new List<(string parent,byte[] pose,float[] weights)>();
        using var r=new BinaryReader(File.OpenRead(path));
        foreach(char body in "FM")foreach(var channel in Channels){
            string parent=r.ReadString();var pose=r.ReadBytes(80);
            var samples=new float[5110];
            r.BaseStream.ReadExactly(System.Runtime.InteropServices.MemoryMarshal.AsBytes(samples.AsSpan()));
            if(body==sex&&channels.Contains(channel))fields.Add((parent,pose,samples));
        }
        int Read(int i)=>BitConverter.ToInt32(src,i);
        var layout=new InlineLayout(src);
        int bones=layout.Bones,count=layout.Count,poses=layout.Poses,map=layout.Map;
        int active=layout.Active,sections=layout.Sections,size=layout.Size;
        Require(count+added<=ushort.MaxValue&&Read(sections)==lod.Sections!.Length,"Unsupported skeleton or section count");
        var parents=fields.Select(f=>{
            var indices=Enumerable.Range(0,count).Where(i=>names[Read(bones+4+12*i)]==f.parent&&Read(bones+8+12*i)==0).ToArray();
            Require(indices.Length==1,"Missing or ambiguous motion parent "+f.parent);
            return indices[0];
        }).ToArray();
        foreach(int offset in new[]{active,layout.Required}){
            var set=Enumerable.Range(0,Read(offset)).Select(i=>(int)BitConverter.ToUInt16(src,offset+4+2*i)).ToHashSet();
            Require(set.Count==Read(offset)&&set.Max()<count&&parents.All(set.Contains),"Motion parent unavailable in this LOD");
        }
        var palettes=new List<int>();
        int[] limits=new int[hits.Length];
        for(int j=0;j<Read(sections);j++){
            int palette=layout.Palettes[j],n=Read(palette);
            Require(n>0&&n+added<=255,"Bad palette");
            if(!fighter){
                var s=lod.Sections![j];
                Require(n==s.BoneMap.Length && Enumerable.Range(0,n).All(i=>s.BoneMap[i]==BitConverter.ToUInt16(src,palette+4+i*2)),"Bone palette mismatch");
                Array.Fill(limits,n,(int)s.BaseVertexIndex,(int)s.NumVertices);
                palettes.Add(palette);
            }else if(j==0){
                Require(src.Length==309878 && n==16 && palette==7070 && names.Length==65,"Unknown Fighter layout");
                Array.Fill(limits,n,0,3343);
                palettes.Add(palette);
            }
        }
        int required=layout.Required;
        var (weight,width)=layout.Skin(src,hits.Length);
        var weights=new float[hits.Length*added];
        var data=(byte[])src.Clone();
        for(int i=0;i<hits.Length;i++){
            if(limits[i]==0)continue;
            var hit=hits[i];
            var soft=fields.Select(f=>(int)MathF.Round(255*(
                f.weights[hit.Face.A]*hit.Weights.X+f.weights[hit.Face.B]*hit.Weights.Y+f.weights[hit.Face.C]*hit.Weights.Z))).ToArray();
            if(soft.Sum()==0)continue;
            int at=weight+i*2*width;
            var list=new List<(int joint,int weight)>();
            for(int k=0;k<width;k++)if(src[at+width+k]>0){
                Require(src[at+k]<limits[i],"Source weight indexes a missing section bone");
                list.Add((src[at+k],src[at+width+k]));
            }
            Require(list.Sum(x=>x.weight)==255,"Bad source weights");
            // Copy the active skin contribution, retaining the relative blend of the
            // original joints for the remaining weight. The source favours spine_02.
            int remaining=255-soft.Sum();
            Require(remaining>=0,"Motion weight overflow");
            int total=0;
            for(int k=0;k<list.Count;k++){
                int part=(int)MathF.Round(list[k].weight*remaining/255f);
                list[k]=(list[k].joint,part);total+=part;
            }
            list[0]=(list[0].joint,list[0].weight+remaining-total);
            for(int side=0;side<added;side++)list.Add((limits[i]+side,soft[side]));
            list=list.Where(x=>x.weight>0).OrderByDescending(x=>x.weight).ToList();
            while(list.Count>width){
                var removed=list[^1];list.RemoveAt(list.Count-1);
                list[0]=(list[0].joint,list[0].weight+removed.weight);
            }
            Array.Clear(data,at,2*width);
            for(int k=0;k<list.Count;k++){
                var (index,value)=list[k];
                data[at+k]=(byte)index;data[at+width+k]=checked((byte)value);
                if(index>=limits[i])weights[i*added+index-limits[i]]=value/255f;
            }
        }
        Require(weights.Any(v=>v>.01f),"No motion weights transferred");
        using var buffer=new MemoryStream();
        using var w=new BinaryWriter(buffer);
        int cursor=0;
        void Increase(int start,int end){
            w.Write(data,cursor,start-cursor);w.Write(Read(start)+added);
            w.Write(data,start+4,end-start-4);cursor=end;
        }
        void Append(){for(int i=0;i<added;i++)w.Write(checked((ushort)(count+i)));}
        Increase(bones,poses);
        for(int i=0;i<added;i++){w.Write(names.Length+i);w.Write(0);w.Write(parents[i]);}
        Increase(poses,map);
        foreach(var field in fields)w.Write(field.pose);
        Increase(map,map+4+count*12);
        for(int i=0;i<added;i++){w.Write(names.Length+i);w.Write(0);w.Write(count+i);}
        Increase(active,sections);Append();
        foreach(int offset in palettes){Increase(offset,offset+4+2*Read(offset));Append();}
        Increase(required,size);Append();
        w.Write(data,cursor,data.Length-cursor);
        Require(buffer.Length==data.Length+added*(108+2*palettes.Count),"Motion binding layout");
        return ([..names,..channels],buffer.ToArray(),new(channels,weights));
    }
}
