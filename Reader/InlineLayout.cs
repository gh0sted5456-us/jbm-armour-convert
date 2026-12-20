using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using static Program;

// UE 5.6 unversioned mesh properties, 1..8 inline render LODs, including
// PhysicsAsset, PostProcessAnimBPLODThreshold, AssetUserData and Chaos Cloth.
internal sealed class InlineLayout {
    public sealed record LodLayout(int Active,int Sections,int[] Palettes,int Required,int Size,int Compressed,int EndOfSize);
    public readonly int Header,Tolerance,Insert,Materials,Bones,Count,Poses,Map,Active,Sections,Required,Size;
    public readonly int[] Palettes;
    public readonly byte[] WithMorphs;
    public readonly LodLayout[] Lods;
    public int LodCount => Lods.Length;

    static bool AllowedProperty(int idx)=>idx is 0 or 3 or 4 or 7 or 11 or 12 or 13 or 16 or 17 or 19 or 20 or 21 or 23 or 24 or 25 or 26 or 27;

    // Decode the unversioned fragment stream rather than comparing a fixed
    // header. Unknown values or zero masks need a schema-aware serializer.
    static int Fields(ReadOnlySpan<byte> data,Span<int> indices,out int count){
        count=0;int next=0;
        for(int offset=0;offset+2<=data.Length&&offset<32;offset+=2){
            int fragment=System.Buffers.Binary.BinaryPrimitives.ReadUInt16LittleEndian(data[offset..]);
            if((fragment&128)!=0)return 0;
            next+=fragment&127;
            int values=fragment>>9;
            if(values==0||values>indices.Length-count)return 0;
            for(int j=0;j<values;j++)indices[count++]=next++;
            if((fragment&256)!=0){
                if(count>=3&&indices[0]==0&&(indices[count-1] is 26 or 27)){
                    bool hasLod=false,hasSamp=false;
                    for(int i=0;i<count;i++){
                        if(!AllowedProperty(indices[i]))return 0;
                        if(indices[i]==7)hasLod=true;
                        if(indices[i]==26)hasSamp=true;
                    }
                    return hasLod&&hasSamp?offset+2:0;
                }
                return 0;
            }
        }
        return 0;
    }
    public static bool Recognized(ReadOnlySpan<byte> data)=>Fields(data,stackalloc int[18],out _)!=0;

    static bool MatchUShorts(byte[] data,int offset,ushort[] expected,int origBoneCount=0,int addedBones=0){
        int total=expected.Length+addedBones;
        if(offset<0||offset+4+2*total>data.Length)return false;
        if(BitConverter.ToInt32(data,offset)!=total)return false;
        for(int i=0;i<expected.Length;i++)
            if(BitConverter.ToUInt16(data,offset+4+2*i)!=expected[i])return false;
        for(int i=0;i<addedBones;i++)
            if(BitConverter.ToUInt16(data,offset+4+2*(expected.Length+i))!=(ushort)(origBoneCount+i))return false;
        return true;
    }
    static bool MatchShorts(byte[] data,int offset,short[] expected,int origBoneCount=0,int addedBones=0){
        int total=expected.Length+addedBones;
        if(offset<0||offset+4+2*total>data.Length)return false;
        if(BitConverter.ToInt32(data,offset)!=total)return false;
        for(int i=0;i<expected.Length;i++)
            if(BitConverter.ToInt16(data,offset+4+2*i)!=expected[i])return false;
        for(int i=0;i<addedBones;i++)
            if(BitConverter.ToUInt16(data,offset+4+2*(expected.Length+i))!=(ushort)(origBoneCount+i))return false;
        return true;
    }

    public InlineLayout(byte[] data,USkeletalMesh? mesh=null,int addedBones=0){
        Span<int> fields=stackalloc int[18];
        Header=Fields(data,fields,out int fieldCount);
        Require(data.Length>854&&Header!=0,"Unsupported mesh property set");
        var decoded=fields[..fieldCount].ToArray();
        // Insert MorphTargets (schema index 22) in ascending schema order.
        var output=decoded.Append(22).OrderBy(x=>x).ToArray();
        WithMorphs=new byte[output.Length*2];
        int previous=-1;
        for(int i=0;i<output.Length;i++){
            WithMorphs[2*i]=(byte)(output[i]-previous-1);
            WithMorphs[2*i+1]=(byte)(i==output.Length-1?3:2);
            previous=output[i];
        }
        int Read(int offset){
            Require(offset>=0&&offset<=data.Length-4,"Truncated skeletal array");
            return BitConverter.ToInt32(data,offset);
        }
        int Length(int offset,int limit){
            int n=Read(offset);
            Require(n>0&&n<=limit,"Invalid skeletal array count at "+offset);
            return n;
        }
        int? expectedMaterials=mesh?.SkeletalMaterials?.Length;
        int origBones=mesh?.ReferenceSkeleton.FinalRefBoneInfo.Length??0;
        int? expectedBones=mesh==null?null:origBones+addedBones;
        var lodModels=mesh?.LODModels;
        bool simpleSingle=decoded.All(x=>x is 0 or 7 or 13 or 26)&&Read(Header+4)==1;
        bool has23=decoded.Contains(23),has24=decoded.Contains(24),has25=decoded.Contains(25),has27=decoded.Contains(27);
        int lodCount;
        if(simpleSingle){
            lodCount=1;
            bool colors=decoded.Contains(13);
            Tolerance=Header+124;
            Insert=Header+138+(colors?1:0);
            Materials=Insert+82;
            Bones=Materials+4+44*Length(Materials,256);
            Count=Length(Bones,65535);
            Poses=Bones+4+12*Count;
            Map=Poses+4+80*Count;
            Require(Read(Poses)==Count&&Read(Map)==Count,"Bone pose or name map length mismatch");
        }else{
            Tolerance=-1;
            int foundMats=-1,foundBones=-1,foundCount=-1,foundLods=-1,foundSamp=-1;
            int scanEnd=Math.Min(data.Length-200,Header+65536);
            for(int i=Header+82;i<scanEnd;i++){
                int mc=BitConverter.ToInt32(data,i);
                if(mc is <=0 or >256)continue;
                if(expectedMaterials.HasValue&&mc!=expectedMaterials.Value)continue;
                if(BitConverter.ToUInt16(data,i-58)!=5||BitConverter.ToInt32(data,i-62)!=0)continue;
                int bOff=i+4+44*mc;
                if(bOff>data.Length-128)continue;
                int bc=BitConverter.ToInt32(data,bOff);
                if(bc is <=0 or >65535)continue;
                if(expectedBones.HasValue&&bc!=expectedBones.Value)continue;
                long pOff=(long)bOff+4+12L*bc;
                long mOff=pOff+4+80L*bc;
                long after=mOff+4+12L*bc;
                if(after+22>data.Length)continue;
                if(BitConverter.ToInt32(data,(int)pOff)!=bc||BitConverter.ToInt32(data,(int)mOff)!=bc)continue;
                if(BitConverter.ToInt32(data,(int)after)!=1)continue;
                int lc=BitConverter.ToInt32(data,(int)after+4);
                if(lc is <1 or >8)continue;
                int propEnd=i-62;
                int samp=-1;
                if(!has27){
                    int s=propEnd-(8+12*lc);
                    if(s>=Header+4&&BitConverter.ToUInt16(data,s)==0x0301&&BitConverter.ToUInt16(data,s+2)==0x0300&&BitConverter.ToInt32(data,s+4)==lc)
                        samp=s;
                }else{
                    for(int aud=0;aud<=32;aud++){
                        int audOff=propEnd-(4+4*aud);
                        int s=audOff-(8+12*lc);
                        if(s<Header+4)break;
                        if(BitConverter.ToInt32(data,audOff)==aud&&BitConverter.ToUInt16(data,s)==0x0301&&BitConverter.ToUInt16(data,s+2)==0x0300&&BitConverter.ToInt32(data,s+4)==lc){
                            samp=s;break;
                        }
                    }
                }
                if(samp<0)continue;
                Require(foundMats<0,"Ambiguous multi-LOD skeletal layout");
                foundMats=i;foundBones=bOff;foundCount=bc;foundLods=lc;foundSamp=samp;
            }
            Require(foundMats>Header+82,"Unsupported multi-LOD property layout");
            lodCount=foundLods;
            Materials=foundMats;
            int cur=foundSamp;
            if(has25){
                int clothLen=-1;
                for(int n=0;n<=32;n++){
                    int off=cur-(4+4*n);
                    if(off<Header+4)break;
                    if(BitConverter.ToInt32(data,off)!=n)continue;
                    bool ok=true;
                    for(int k=0;k<n;k++){
                        int r=BitConverter.ToInt32(data,off+4+4*k);
                        if(r==0||r<-512||r>512){ok=false;break;}
                    }
                    if(ok){clothLen=n;break;}
                }
                Require(clothLen>=0,"Unsupported MeshClothingAssets layout");
                cur-=4+4*clothLen;
            }
            if(has24)cur-=4;
            if(has23)cur-=4;
            Insert=cur;
            Require(Insert>Header+4,"Invalid MorphTargets insert offset");
            Bones=foundBones;
            Count=foundCount;
            Poses=Bones+4+12*Count;
            Map=Poses+4+80*Count;
        }
        int afterMap=Map+4+12*Count;
        Require(Read(afterMap)==1&&Read(afterMap+4)==lodCount,"Unsupported render LOD header");
        Lods=new LodLayout[lodCount];
        int lodCursor=afterMap+18;
        for(int l=0;l<lodCount;l++){
            int active=lodCursor;
            int sections=active+4+2*Length(active,Count);
            int secCount=Length(sections,256);
            var palettes=new int[secCount];
            bool hasCloth=lodModels!=null&&l<lodModels.Length&&lodModels[l].Sections!.Any(s=>s.CorrespondClothAssetIndex>=0);
            int required;
            if(!hasCloth){
                int cursor=sections+37;
                for(int i=0;i<secCount;i++){
                    palettes[i]=cursor;
                    cursor+=71+2*Length(cursor,Count);
                }
                required=cursor-33;
            }else{
                var reqArr=lodModels![l].RequiredBones!;
                required=-1;
                int reqTotal=reqArr.Length+addedBones;
                int limit=data.Length-96-(4+2*reqTotal+4+18);
                for(int pos=sections+4;pos<=limit;pos++){
                    if(!MatchShorts(data,pos,reqArr,origBones,addedBones))continue;
                    int sOff=pos+4+2*reqTotal;
                    int sVal=BitConverter.ToInt32(data,sOff);
                    long eos=(long)sOff+4+sVal;
                    if(sVal<18||eos>data.Length-96)continue;
                    bool validEnd=l+1<lodCount
                        ?(eos+10<=data.Length-96&&BitConverter.ToUInt16(data,(int)eos)==5&&BitConverter.ToInt32(data,(int)eos+6)==1)
                        :(eos==data.Length-96);
                    if(!validEnd)continue;
                    required=pos;
                    break;
                }
                Require(required>sections,"Could not locate RequiredBones after cloth section");
                int secScan=sections+4;
                for(int i=0;i<secCount;i++){
                    var sec=lodModels[l].Sections![i];
                    if(sec.CorrespondClothAssetIndex>=0){palettes[i]=-1;continue;}
                    int found=-1;
                    int mapTotal=sec.BoneMap.Length+addedBones;
                    for(int pos=secScan;pos<=required-(4+2*mapTotal);pos++){
                        if(MatchUShorts(data,pos,sec.BoneMap,origBones,addedBones)){found=pos;break;}
                    }
                    Require(found>=0,"Could not locate bone map for section "+i);
                    palettes[i]=found;
                    secScan=found+4+2*mapTotal;
                }
            }
            int size=required+4+2*Length(required,Count);
            int sizeVal=Read(size);
            Require(sizeVal>=18,"Truncated inline LOD buffer");
            int endOfSize=size+4+sizeVal;
            Require(endOfSize<=data.Length-96,"Unsupported inline LOD buffer size");
            int compressed=endOfSize-18;
            Lods[l]=new(active,sections,palettes,required,size,compressed,endOfSize);
            if(l+1<lodCount){
                Require(BitConverter.ToUInt16(data,endOfSize)==5&&Read(endOfSize+6)==1,"Unsupported inline LOD separator");
                lodCursor=endOfSize+10;
            }else{
                Require(endOfSize==data.Length-96,"Unsupported inline LOD buffer size");
            }
        }
        Active=Lods[0].Active;
        Sections=Lods[0].Sections;
        Palettes=Lods[0].Palettes;
        Required=Lods[0].Required;
        Size=Lods[0].Size;
    }

    // Fixed influence data has a 32-bit count, vertex count, two format
    // flags and a bulk array header. A bare byte length also occurs in UVs.
    public (int offset,int influences) Skin(byte[] data,int vertices,int lodIndex=0){
        int Read(int i)=>BitConverter.ToInt32(data,i);
        var lod=Lods[lodIndex];
        int start=0,width=0;
        for(int i=lod.Size+4;i<lod.Compressed-28;i++){
            int k=Read(i);
            if(k is not (4 or 8 or 12)||Read(i+4)!=vertices*k||Read(i+8)!=vertices||
                Read(i+12)!=0||Read(i+16)!=0||Read(i+20)!=1||Read(i+24)!=vertices*k*2||
                i+28L+vertices*k*2>lod.Compressed)continue;
            Require(start==0,"Ambiguous skin weight buffers");
            start=i+28;width=k;
        }
        Require(start!=0,"Expected fixed 8-bit skin weights");
        return (start,width);
    }

    // Locate the contiguous float32[3 * N] PositionVertexBuffer inside a render LOD.
    // Header is [Stride=12, NumVertices=N, ElementSize=12, ElementCount=N].
    public int Positions(byte[] data,System.Numerics.Vector3[] expected,int lodIndex=0){
        int Read(int i)=>BitConverter.ToInt32(data,i);
        var lod=Lods[lodIndex];
        int nv=expected.Length;
        int found=-1;
        long bytes=12L*nv;
        for(int i=lod.Size+4;i<=lod.Compressed-16-bytes;i++){
            if(Read(i)!=12||Read(i+4)!=nv||Read(i+8)!=12||Read(i+12)!=nv)continue;
            int pos=i+16;
            bool match=true;
            for(int k=0;k<Math.Min(nv,3);k++){
                float x=BitConverter.ToSingle(data,pos+k*12);
                float y=BitConverter.ToSingle(data,pos+k*12+4);
                float z=BitConverter.ToSingle(data,pos+k*12+8);
                if(MathF.Abs(x-expected[k].X)>1e-4f||MathF.Abs(y-expected[k].Y)>1e-4f||MathF.Abs(z-expected[k].Z)>1e-4f){match=false;break;}
            }
            if(!match)continue;
            Require(found<0,"Ambiguous position vertex buffer in LOD "+lodIndex);
            found=pos;
        }
        Require(found>=0,"Could not locate position vertex buffer in LOD "+lodIndex);
        return found;
    }
}
