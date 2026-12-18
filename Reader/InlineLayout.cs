using static Program;

// UE 5.6 unversioned mesh properties, one inline render LOD. Derive the offsets
// from the property fragments and counted arrays, including the section maps.
internal sealed class InlineLayout {
    public readonly int Header,Tolerance,Insert,Materials,Bones,Count,Poses,Map,Active,Sections,Required,Size;
    public readonly int[] Palettes;
    public readonly byte[] WithMorphs;
    // Decode the unversioned fragment stream rather than comparing a fixed
    // header. Unknown values or zero masks need a schema-aware serializer.
    static int Fields(ReadOnlySpan<byte> data,Span<int> indices){
        int count=0,next=0;
        for(int offset=0;offset+2<=data.Length&&offset<16;offset+=2){
            int fragment=System.Buffers.Binary.BinaryPrimitives.ReadUInt16LittleEndian(data[offset..]);
            if((fragment&128)!=0)return 0;
            next+=fragment&127;
            int values=fragment>>9;
            if(values==0||values>indices.Length-count)return 0;
            for(int j=0;j<values;j++)indices[count++]=next++;
            if((fragment&256)!=0){
                if(count is 3 or 4&&indices[0]==0&&indices[1]==7&&indices[count-1]==26&&(count==3||indices[2]==13))
                    return offset+2;
                return 0;
            }
        }
        return 0;
    }
    public static bool Recognized(ReadOnlySpan<byte> data)=>Fields(data,stackalloc int[4])!=0;
    public InlineLayout(byte[] data){
        Span<int> fields=stackalloc int[4];
        Header=Fields(data,fields);
        Require(data.Length>854&&Header!=0,"Unsupported mesh property set");
        // Schema indices: skeleton 0, LODInfo 7, optional vertex colors 13,
        // morph targets 22, sampling info 26. Keep omitted properties omitted.
        bool colors=fields[2]==13;
        int[] output=colors?[0,7,13,22,26]:[0,7,22,26];
        WithMorphs=new byte[output.Length*2];
        int previous=-1;
        for(int i=0;i<output.Length;i++){
            WithMorphs[2*i]=(byte)(output[i]-previous-1);
            WithMorphs[2*i+1]=(byte)(i==output.Length-1?3:2);
            previous=output[i];
        }
        Tolerance=Header+124;
        Insert=Header+138+(colors?1:0);
        Materials=Insert+82;
        int Read(int offset){
            Require(offset>=0&&offset<=data.Length-4,"Truncated skeletal array");
            return BitConverter.ToInt32(data,offset);
        }
        int Length(int offset,int limit){
            int n=Read(offset);
            Require(n>0&&n<=limit,"Invalid skeletal array count at "+offset);
            return n;
        }
        Bones=Materials+4+44*Length(Materials,256);
        Count=Length(Bones,65535);
        Poses=Bones+4+12*Count;
        Map=Poses+4+80*Count;
        Require(Read(Poses)==Count&&Read(Map)==Count,"Bone pose or name map length mismatch");
        Active=Map+4+12*Count+18;
        Sections=Active+4+2*Length(Active,Count);
        Palettes=new int[Length(Sections,256)];
        int cursor=Sections+37;
        for(int i=0;i<Palettes.Length;i++){
            Palettes[i]=cursor;
            cursor+=71+2*Length(cursor,Count);
        }
        Required=cursor-33;
        Size=Required+4+2*Length(Required,Count);
        Require(Size<data.Length-114&&Read(Size)==data.Length-100-Size,"Unsupported inline LOD buffer size");
    }
    // Fixed influence data has a 32-bit count, vertex count, two format
    // flags and a bulk array header. A bare byte length also occurs in UVs.
    public (int offset,int influences) Skin(byte[] data,int vertices){
        int Read(int i)=>BitConverter.ToInt32(data,i);
        int start=0,width=0;
        for(int i=Size+4;i<data.Length-146;i++){
            int k=Read(i);
            if(k is not (4 or 8 or 12)||Read(i+4)!=vertices*k||Read(i+8)!=vertices||
                Read(i+12)!=0||Read(i+16)!=0||Read(i+20)!=1||Read(i+24)!=vertices*k*2||
                i+28L+vertices*k*2>data.Length-114)continue;
            Require(start==0,"Ambiguous skin weight buffers");
            start=i+28;width=k;
        }
        Require(start!=0,"Expected fixed 8-bit skin weights");
        return (start,width);
    }
}
