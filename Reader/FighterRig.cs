using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Numerics;
using V=System.Numerics.Vector3;
using static Program;

// Local author input for the pinned female body. No body geometry, no game changes.
static class FighterRig {
    const string Left="JBBB_Breast_L", Right="JBBB_Breast_R";
    const string Profile="Female-Chest-v1.bin";
    public static void Capture(DefaultFileProvider provider,string input){
        const string root="RSDragonwilds/Content/";
        const string bodyPath=root+"Art/Skeleton/Player/Body/F_MED_Body_A_01/SK_F_MED_Body_A_01";
        var skin=provider.LoadPackageObject<USkeletalMesh>(bodyPath);
        var iron=provider.LoadPackageObject<USkeletalMesh>(root+"Art/Skeleton/Armour/F_MED/IronArmour_01/SK_F_MED_BODY_IronArmour_01");
        foreach(var mesh in new[]{skin,iron}){
            var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo;
            Require(bones[57].Name.Text==Left&&bones[58].Name.Text==Right&&bones[57].ParentIndex==4&&bones[58].ParentIndex==4&&bones[4].Name.Text=="spine_03","Unexpected JBM rig");
            var field=Weights(mesh);
            Console.WriteLine($"{mesh.Name}: {bones.Length} bones. Left {field.Count(v=>v.X>0)}, right {field.Count(v=>v.Y>0)} weighted vertices. Peak {field.Max(v=>v.X+v.Y)}");
        }
        var r=new Reference(input);
        var pos=Proof.Points(skin.LODModels![0]);
        var weights=Weights(skin);
        var result=new V[r.Points.Length];
        for(int i=0;i<result.Length;i++){
            float best=.0001f; int index=-1;
            for(int j=0;j<pos.Length;j++){
                float d=V.DistanceSquared(r.Points[i],pos[j]);
                if(d<best){best=d;index=j;}
            }
            Require(index>=0,"JBM body topology changed");
            result[i]=weights[index];
        }
        var steel=Path.Combine(input,"Steel56","RSDragonwilds/Content/JBM/Providers/v1/Female/Armor/RBBB/v1/SK_JBM_RBBB_F_SteelArmour_Body.uexp");
        Require(Hash(steel)=="63D86EEE940A52390E2DB3472C641051A2A542BF5BDCD75C562AC19987F9C80F","Reference bone data changed");
        var poses=File.ReadAllBytes(steel).AsSpan(11837+12*76+4+80*57,160);
        var path=Path.Combine(input,Profile);
        using var bytes=new MemoryStream();
        using var w=new BinaryWriter(bytes);
        w.Write(poses);
        foreach(var row in result){w.Write(row.X);w.Write(row.Y);}
        if(File.Exists(path))Require(File.ReadAllBytes(path).SequenceEqual(bytes.ToArray()),"Profile exists and differs");
        else File.WriteAllBytes(path,bytes.ToArray());
        Console.WriteLine(Hash(path));
    }

    public static V[] Weights(USkeletalMesh mesh){
        var lod=mesh.LODModels![0];
        var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo;
        var result=new V[lod.NumVertices];
        foreach(var s in lod.Sections!){
            for(int k=(int)s.BaseVertexIndex;k<s.BaseVertexIndex+s.NumVertices;k++){
                var inf=lod.VertexBufferGPUSkin.VertsFloat?[k].Infs??lod.VertexBufferGPUSkin.VertsHalf![k].Infs!;
                for(int a=0;a<inf.BoneWeight!.Length;a++){
                    if(inf.BoneWeight[a]==0)continue;
                    var name=bones[s.BoneMap[inf.BoneIndex![a]]].Name.Text;
                    float wt=inf.BoneWeight[a]/(inf.bUse16BitBoneWeight?65535f:255f);
                    if(name==Left)result[k].X+=wt;
                    if(name==Right)result[k].Y+=wt;
                }
            }
        }
        return result;
    }

    // UE5.6 Fighter 1.0.0 inline LOD0 only. Append children to spine_03. Existing
    // mesh bone indices, other sections and the complete neutral vertex stream stay stable.
    public static (string[] names,byte[] data,V[] weights) Extend(string input,string[] names,byte[] src,Hit[] hits,FStaticLODModel? lod=null){
        var path=Path.Combine(input,Profile);
        Require(Hash(path)=="56D005A55C7A064E23C631D4164BA1CAC2F1273DC5AAC3ED5B9D40B75D43A357","Missing or incompatible JBM chest reference");
        int Read(int i)=>BitConverter.ToInt32(src,i);
        int bones=233+44*Read(229),active=bones+6582,sections=active+130;
        int size=Fighter.SizeOffset(src),palette=sections+37;
        Require(Read(bones)==63 && Read(bones+760)==63 && Read(bones+5804)==63 &&
            names[Read(bones+4+6*12)]=="spine_03" && Read(active)==63,"Unsupported chest skeleton");
        var palettes=new List<int>();
        int[] limits=new int[hits.Length];
        for(int j=0;j<Read(sections);j++){
            int n=Read(palette);
            Require(n is >0 and <254,"Bad palette");
            if(lod!=null){
                var s=lod.Sections![j];
                Require(n==s.BoneMap.Length && Enumerable.Range(0,n).All(i=>s.BoneMap[i]==BitConverter.ToUInt16(src,palette+4+i*2)),"Bone palette mismatch");
                Array.Fill(limits,n,(int)s.BaseVertexIndex,(int)s.NumVertices);
                palettes.Add(palette);
            }else if(j==0){
                Require(src.Length==309878 && n==16 && palette==7070 && names.Length==65,"Unknown Fighter layout");
                Array.Fill(limits,n,0,3343);
                palettes.Add(palette);
            }
            palette+=71+2*n;
        }
        int required=palette-33;
        Require(required+4+2*Read(required)==size,"Invalid required bones");
        int weight=src.AsSpan().IndexOf(BitConverter.GetBytes(hits.Length*8))+4;
        Require(weight>size && weight+hits.Length*8<src.Length,"Missing four-influence weight buffer");
        using var r=new BinaryReader(File.OpenRead(path));
        var pose=r.ReadBytes(160);
        var field=Enumerable.Range(0,5110).Select(_=>new V(r.ReadSingle(),r.ReadSingle(),0)).ToArray();
        var weights=new V[hits.Length];
        var data=(byte[])src.Clone();
        for(int i=0;i<hits.Length;i++){
            if(limits[i]==0)continue;
            var hit=hits[i];
            var target=hit.Face.Blend(field,hit.Weights);
            if(Math.Max(target.X,target.Y)<.5f/255)continue;
            int at=weight+i*8;
            var list=new List<(int joint,int weight)>();
            for(int k=0;k<4;k++)if(src[at+4+k]>0)list.Add((src[at+k],src[at+4+k]));
            Require(list.Sum(x=>x.weight)==255,"Bad source weights");
            // Copy the active skin contribution, retaining the relative blend of the
            // original joints for the remaining weight. The source favours spine_02.
            int[] soft=[(int)MathF.Round(target.X*255),(int)MathF.Round(target.Y*255)];
            int remaining=255-soft.Sum();
            Require(remaining>=0,"Chest weight overflow");
            int total=0;
            for(int k=0;k<list.Count;k++){
                int part=(int)MathF.Round(list[k].weight*remaining/255f);
                list[k]=(list[k].joint,part);total+=part;
            }
            list[0]=(list[0].joint,list[0].weight+remaining-total);
            for(int side=0;side<2;side++)list.Add((limits[i]+side,soft[side]));
            list=list.Where(x=>x.weight>0).OrderByDescending(x=>x.weight).ToList();
            while(list.Count>4){
                var removed=list[^1];list.RemoveAt(list.Count-1);
                list[0]=(list[0].joint,list[0].weight+removed.weight);
            }
            Array.Clear(data,at,8);
            for(int k=0;k<list.Count;k++){
                var (index,value)=list[k];
                data[at+k]=(byte)index;data[at+4+k]=checked((byte)value);
                if(index>=limits[i])weights[i][index-limits[i]]=value/255f;
            }
        }
        Console.WriteLine($"Chest weights L {weights.Count(v=>v.X>0)} R {weights.Count(v=>v.Y>0)} peak {weights.Max(v=>v.X+v.Y):F3}");
        Require(weights.Any(v=>v.X>.3f)&&weights.Any(v=>v.Y>.3f),"No effective chest transfer");
        using var buffer=new MemoryStream();
        using var w=new BinaryWriter(buffer);
        int cursor=0;
        void Increase(int start,int end){
            w.Write(data,cursor,start-cursor);w.Write(Read(start)+2);
            w.Write(data,start+4,end-start-4);cursor=end;
        }
        void Append(){w.Write((ushort)63);w.Write((ushort)64);}
        Increase(bones,bones+760);
        for(int i=0;i<2;i++){w.Write(names.Length+i);w.Write(0);w.Write(6);}
        Increase(bones+760,bones+5804);w.Write(pose);
        Increase(bones+5804,bones+6564);
        for(int i=0;i<2;i++){w.Write(names.Length+i);w.Write(0);w.Write(63+i);}
        Increase(active,sections);Append();
        foreach(int offset in palettes){Increase(offset,offset+4+2*Read(offset));Append();}
        Increase(required,size);Append();
        w.Write(data,cursor,data.Length-cursor);
        Require(buffer.Length==data.Length+216+4*palettes.Count,"Chest binding layout");
        return ([..names,Left,Right],buffer.ToArray(),weights);
    }
}
