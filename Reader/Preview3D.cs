using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets.Exports.Material;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using CUE4Parse.UE4.Objects.Core.Math;
using CUE4Parse.UE4.Readers;
using System.IO.Compression;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using V=System.Numerics.Vector3;
using static Program;

// Exports cooked game bodies (Vanilla Male, Vanilla Female, JBM Female) with heads &
// textures, plus dropped armor meshes with live M429/M438 morph previews, into compact
// binary JBM3 packs for the WebGL2 3D Fit Studio. Zero game assets are bundled in the EXE.
static class Preview3D {
    const float MorphScale=0.005f; // 0.05 mm precision, +/-163 cm range in int16

    sealed record TexData(int Format,int Width,int Height,byte[] Bytes);
    sealed record MatData(string Name,float[] BaseColor,TexData? Tex);
    sealed record SecData(int BaseIndex,int NumIndices,int MaterialIndex);
    sealed record MeshData(string Name,V[] Points,V[] Normals,Vector2[] Uvs,uint[] Indices,
        SecData[] Sections,MatData[] Materials,List<(string name,V[] deltas)> Morphs);

    static void Align4(BinaryWriter w){
        int pad=(int)((4-(w.BaseStream.Position&3))&3);
        for(int i=0;i<pad;i++)w.Write((byte)0);
    }
    static void WriteStr(BinaryWriter w,string s){
        var b=Encoding.UTF8.GetBytes(s);
        w.Write((ushort)b.Length);
        w.Write(b);
        Align4(w);
    }

    static void WritePack(string path,List<MeshData> meshes){
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        string tmp=path+".tmp";
        using(var fs=File.Create(tmp))
        using(var w=new BinaryWriter(fs)){
            w.Write("JBM3"u8);
            w.Write(1u);
            w.Write((uint)meshes.Count);
            foreach(var m in meshes){
                WriteStr(w,m.Name);
                w.Write((uint)m.Points.Length);
                w.Write((uint)(m.Indices.Length/3));
                w.Write(MemoryMarshal.AsBytes(m.Points.AsSpan()));
                w.Write(MemoryMarshal.AsBytes(m.Normals.AsSpan()));
                w.Write(MemoryMarshal.AsBytes(m.Uvs.AsSpan()));
                w.Write(MemoryMarshal.AsBytes(m.Indices.AsSpan()));
                w.Write((uint)m.Sections.Length);
                foreach(var s in m.Sections){w.Write((uint)s.BaseIndex);w.Write((uint)s.NumIndices);w.Write(s.MaterialIndex);}
                w.Write((uint)m.Materials.Length);
                foreach(var mat in m.Materials){
                    WriteStr(w,mat.Name);
                    foreach(float c in mat.BaseColor)w.Write(c);
                    if(mat.Tex is {} t){
                        w.Write((uint)t.Format);w.Write((uint)t.Width);w.Write((uint)t.Height);w.Write((uint)t.Bytes.Length);
                        w.Write(t.Bytes);Align4(w);
                    }else{
                        w.Write(0u);w.Write(0u);w.Write(0u);w.Write(0u);
                    }
                }
                w.Write((uint)m.Morphs.Count);
                foreach(var (mname,deltas) in m.Morphs){
                    WriteStr(w,mname);
                    var active=new List<int>();
                    for(int i=0;i<deltas.Length;i++)if(deltas[i].LengthSquared()>1e-6f)active.Add(i);
                    w.Write((uint)active.Count);
                    foreach(int idx in active)w.Write((uint)idx);
                    foreach(int idx in active){
                        var d=deltas[idx];
                        w.Write((short)Math.Clamp(MathF.Round(d.X/MorphScale),short.MinValue,short.MaxValue));
                        w.Write((short)Math.Clamp(MathF.Round(d.Y/MorphScale),short.MinValue,short.MaxValue));
                        w.Write((short)Math.Clamp(MathF.Round(d.Z/MorphScale),short.MinValue,short.MaxValue));
                    }
                    Align4(w);
                }
            }
        }
        File.Move(tmp,path,true);
    }

    static byte[] DecodeBC1(byte[] src,int w,int h){
        var dst=new byte[w*h*4];
        int bx=(w+3)/4,by=(h+3)/4;
        Span<byte> c=stackalloc byte[16];
        for(int y=0;y<by;y++)for(int x=0;x<bx;x++){
            int o=(y*bx+x)*8;
            if(o+8>src.Length)continue;
            ushort c0=(ushort)(src[o]|(src[o+1]<<8)),c1=(ushort)(src[o+2]|(src[o+3]<<8));
            c[0]=(byte)((c0>>11)*255/31);c[1]=(byte)(((c0>>5)&63)*255/63);c[2]=(byte)((c0&31)*255/31);c[3]=255;
            c[4]=(byte)((c1>>11)*255/31);c[5]=(byte)(((c1>>5)&63)*255/63);c[6]=(byte)((c1&31)*255/31);c[7]=255;
            if(c0>c1){
                c[8]=(byte)((2*c[0]+c[4])/3);c[9]=(byte)((2*c[1]+c[5])/3);c[10]=(byte)((2*c[2]+c[6])/3);c[11]=255;
                c[12]=(byte)((c[0]+2*c[4])/3);c[13]=(byte)((c[1]+2*c[5])/3);c[14]=(byte)((c[2]+2*c[6])/3);c[15]=255;
            }else{
                c[8]=(byte)((c[0]+c[4])/2);c[9]=(byte)((c[1]+c[5])/2);c[10]=(byte)((c[2]+c[6])/2);c[11]=255;
                c[12]=0;c[13]=0;c[14]=0;c[15]=0;
            }
            uint bits=BitConverter.ToUInt32(src,o+4);
            for(int py=0;py<4;py++){
                int dy=y*4+py;if(dy>=h)break;
                for(int px=0;px<4;px++){
                    int dx=x*4+px;
                    int code=(int)((bits>>(2*(py*4+px)))&3);
                    if(dx>=w)continue;
                    int di=(dy*w+dx)*4;
                    dst[di]=c[code*4];dst[di+1]=c[code*4+1];dst[di+2]=c[code*4+2];dst[di+3]=c[code*4+3];
                }
            }
        }
        return dst;
    }

    static byte[] DecodeBC3(byte[] src,int w,int h){
        var dst=new byte[w*h*4];
        int bx=(w+3)/4,by=(h+3)/4;
        Span<byte> c=stackalloc byte[16];
        Span<byte> a=stackalloc byte[8];
        for(int y=0;y<by;y++)for(int x=0;x<bx;x++){
            int o=(y*bx+x)*16;
            if(o+16>src.Length)continue;
            a[0]=src[o];a[1]=src[o+1];
            if(a[0]>a[1]){
                for(int i=1;i<=6;i++)a[i+1]=(byte)(((7-i)*a[0]+i*a[1])/7);
            }else{
                for(int i=1;i<=4;i++)a[i+1]=(byte)(((5-i)*a[0]+i*a[1])/5);
                a[6]=0;a[7]=255;
            }
            ulong abits=0;
            for(int i=0;i<6;i++)abits|=(ulong)src[o+2+i]<<(8*i);
            int co=o+8;
            ushort c0=(ushort)(src[co]|(src[co+1]<<8)),c1=(ushort)(src[co+2]|(src[co+3]<<8));
            c[0]=(byte)((c0>>11)*255/31);c[1]=(byte)(((c0>>5)&63)*255/63);c[2]=(byte)((c0&31)*255/31);
            c[4]=(byte)((c1>>11)*255/31);c[5]=(byte)(((c1>>5)&63)*255/63);c[6]=(byte)((c1&31)*255/31);
            c[8]=(byte)((2*c[0]+c[4])/3);c[9]=(byte)((2*c[1]+c[5])/3);c[10]=(byte)((2*c[2]+c[6])/3);
            c[12]=(byte)((c[0]+2*c[4])/3);c[13]=(byte)((c[1]+2*c[5])/3);c[14]=(byte)((c[2]+2*c[6])/3);
            uint bits=BitConverter.ToUInt32(src,co+4);
            for(int py=0;py<4;py++){
                int dy=y*4+py;if(dy>=h)break;
                for(int px=0;px<4;px++){
                    int dx=x*4+px;
                    int pIdx=py*4+px;
                    int code=(int)((bits>>(2*pIdx))&3);
                    int acode=(int)((abits>>(3*pIdx))&7);
                    if(dx>=w)continue;
                    int di=(dy*w+dx)*4;
                    dst[di]=c[code*4];dst[di+1]=c[code*4+1];dst[di+2]=c[code*4+2];dst[di+3]=a[acode];
                }
            }
        }
        return dst;
    }

    static TexData? DecodeTexture(UTexture2D? tex,int maxDim=512){
        if(tex?.PlatformData?.Mips is not {Length:>0} mips)return null;
        var mip=mips.FirstOrDefault(m=>m.SizeX<=maxDim&&m.SizeY<=maxDim&&m.BulkData?.Data is {Length:>0})
            ?? mips.LastOrDefault(m=>m.BulkData?.Data is {Length:>0});
        if(mip?.BulkData?.Data is not {Length:>0} raw)return null;
        int w=mip.SizeX,h=mip.SizeY;
        if(w<=0||h<=0)return null;
        return tex.Format switch {
            EPixelFormat.PF_DXT1 => new(1,w,h,DecodeBC1(raw,w,h)),
            EPixelFormat.PF_DXT5 => new(1,w,h,DecodeBC3(raw,w,h)),
            EPixelFormat.PF_B8G8R8A8 => ConvertBgra(raw,w,h),
            EPixelFormat.PF_R8G8B8A8 => raw.Length>=w*h*4?new(1,w,h,raw[..(w*h*4)]):null,
            EPixelFormat.PF_G8 => ConvertG8(raw,w,h),
            EPixelFormat.PF_BC7 => new(2,w,h,raw),
            _ => null
        };
        static TexData? ConvertBgra(byte[] src,int w,int h){
            if(src.Length<w*h*4)return null;
            var dst=new byte[w*h*4];
            for(int i=0;i<dst.Length;i+=4){dst[i]=src[i+2];dst[i+1]=src[i+1];dst[i+2]=src[i];dst[i+3]=src[i+3];}
            return new(1,w,h,dst);
        }
        static TexData? ConvertG8(byte[] src,int w,int h){
            if(src.Length<w*h)return null;
            var dst=new byte[w*h*4];
            for(int i=0;i<w*h;i++){byte v=src[i];dst[i*4]=v;dst[i*4+1]=v;dst[i*4+2]=v;dst[i*4+3]=255;}
            return new(1,w,h,dst);
        }
    }

    static UTexture2D? FindDiffuseTexture(UMaterialInterface? mat){
        var visited=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        while(mat is UMaterialInstanceConstant mi && visited.Add(mi.GetPathName())){
            if(mi.TextureParameterValues!=null){
                UTexture2D? fallback=null;
                foreach(var tp in mi.TextureParameterValues){
                    string pName=tp.ParameterInfo?.Name.Text??"";
                    string tPath=tp.ParameterValue?.ResolvedObject?.GetPathName()??"";
                    if(pName.Contains("VT",StringComparison.OrdinalIgnoreCase)||tPath.Contains("/UDIM/",StringComparison.OrdinalIgnoreCase))continue;
                    if(Regex.IsMatch(pName,@"(Normal|ORM|Rough|Metal|Mask|Opacity|Emissive|Flow|Curve|Thickness|Subsurface|Convex|AO)",RegexOptions.IgnoreCase))continue;
                    if(Regex.IsMatch(pName,@"(Base\s*Color|Albedo|Diffuse|Color|MainTex|BaseTex)",RegexOptions.IgnoreCase)||Regex.IsMatch(tPath,@"_(D|BC|BaseColor|Albedo)\.",RegexOptions.IgnoreCase)){
                        if(tp.ParameterValue?.TryLoad<UTexture2D>(out var t)==true&&t!=null)return t;
                    }
                    if(fallback==null&&!Regex.IsMatch(tPath,@"_(N|ORM|M|R|E|TM|T|TSM)\.",RegexOptions.IgnoreCase)&&tp.ParameterValue?.TryLoad<UTexture2D>(out var tf)==true)
                        fallback=tf;
                }
                if(fallback!=null)return fallback;
            }
            mat=mi.Parent?.TryLoad<UMaterialInterface>(out var parent)==true?parent:null;
        }
        return null;
    }

    static float[] FindTint(UMaterialInterface? mat,string name){
        if(name.Contains("Eye",StringComparison.OrdinalIgnoreCase))return [0.76f,0.82f,0.85f,1f];
        if(name.Contains("Hair",StringComparison.OrdinalIgnoreCase))return [0.22f,0.16f,0.12f,1f];
        if(name.Contains("Skin",StringComparison.OrdinalIgnoreCase)||name.Contains("Body",StringComparison.OrdinalIgnoreCase)||name.Contains("Head",StringComparison.OrdinalIgnoreCase))
            return [0.85f,0.72f,0.63f,1f];
        if(mat is UMaterialInstanceConstant mi && mi.VectorParameterValues!=null){
            foreach(var vp in mi.VectorParameterValues){
                string pName=vp.ParameterInfo?.Name.Text??"";
                if(Regex.IsMatch(pName,@"(Tint|BaseColor|Color)",RegexOptions.IgnoreCase)&&vp.ParameterValue is FLinearColor c){
                    float r=Math.Clamp(MathF.Pow(Math.Max(0,c.R),1/2.2f),0.08f,1f);
                    float g=Math.Clamp(MathF.Pow(Math.Max(0,c.G),1/2.2f),0.08f,1f);
                    float b=Math.Clamp(MathF.Pow(Math.Max(0,c.B),1/2.2f),0.08f,1f);
                    return [r,g,b,1f];
                }
            }
        }
        return [0.72f,0.76f,0.80f,1f];
    }

    static MeshData ExtractMesh(USkeletalMesh sk,List<(string name,V[] deltas)>? morphs=null,bool skipHairCards=false){
        var lod=sk.LODModels![0];
        var pts=Proof.Points(lod);
        var faces=Proof.Faces(lod);
        var normals=FitOverrides.SmoothNormals(pts,faces);
        var vb=lod.VertexBufferGPUSkin;
        var uvs=vb.VertsFloat?.Select(x=>new Vector2(x.UVs[0].U,x.UVs[0].V)).ToArray()
            ?? vb.VertsHalf!.Select(x=>new Vector2((float)x.UVs[0].U,(float)x.UVs[0].V)).ToArray();
        var rawIdx=lod.Indices!;
        var indices=new uint[rawIdx.Length];
        for(int i=0;i<rawIdx.Length;i++)indices[i]=(uint)rawIdx[i];
        var mats=new List<MatData>();
        foreach(var sm in sk.SkeletalMaterials){
            UMaterialInterface? mi=null;
            try{sm.MaterialInterface?.TryLoad<UMaterialInterface>(out mi);}catch{}
            string mname=mi?.Name??sm.MaterialSlotName.Text??"Material";
            var tex=DecodeTexture(FindDiffuseTexture(mi));
            mats.Add(new(mname,FindTint(mi,mname),tex));
        }
        var secs=new List<SecData>();
        foreach(var s in lod.Sections!){
            int mIdx=s.MaterialIndex;
            if(skipHairCards&&mIdx>=0&&mIdx<mats.Count&&mats[mIdx].Name.Contains("HairCombinations",StringComparison.OrdinalIgnoreCase))continue;
            secs.Add(new((int)s.BaseIndex,(int)s.NumTriangles*3,mIdx));
        }
        return new(sk.Name,pts,normals,uvs,indices,secs.ToArray(),mats.ToArray(),morphs??[]);
    }

    static MeshData BuildBody(DefaultFileProvider stock,string input,char sex){
        bool male=sex=='M';
        string bodyKey=$"RSDragonwilds/Content/Art/Skeleton/Player/Body/{sex}_MED_Body_A_01/SK_{sex}_MED_Body_A_01";
        var sk=stock.LoadPackageObject<USkeletalMesh>(bodyKey);
        var lod=sk.LODModels![0];
        var pts=Proof.Points(lod);
        var reference=new Reference(input,male);
        var morphs=new List<(string,V[])>();
        var fitted=pts;
        if(!male){
            var std=Fighter.Standard(pts,lod,input,reference,pts.Length);
            morphs.Add(("JBM_F_StandardShape",std));
            fitted=pts.Zip(std,V.Add).ToArray();
        }
        var surface=new Surface(reference.Points,reference.Faces);
        var hits=fitted.Select(surface.Near).ToArray();
        foreach(var (name,field) in reference.Morphs){
            var d=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
            if(d.Any(v=>v.LengthSquared()>1e-6f))morphs.Add((name,d));
        }
        return ExtractMesh(sk,morphs);
    }

    static MeshData BuildHead(DefaultFileProvider stock,char sex){
        string headKey=$"RSDragonwilds/Content/Art/Skeleton/Player/Heads/{sex}_MED_Head_A_01/SK_{sex}_MED_Head_A_01";
        var sk=stock.LoadPackageObject<USkeletalMesh>(headKey);
        return ExtractMesh(sk,skipHairCards:true);
    }

    public static void ExportBodies(string game,string mapping,string input,string outDir){
        Directory.CreateDirectory(outDir);
        string stampFile=Path.Combine(outDir,"bodies.json");
        string femPath=Path.Combine(outDir,"female.jbm3");
        string malePath=Path.Combine(outDir,"male.jbm3");
        string sig=Convert.ToHexString(System.Security.Cryptography.SHA256.HashData(Encoding.UTF8.GetBytes("v1|"+game+"|"+new FileInfo(game).Length)))[..16];
        if(File.Exists(stampFile)&&File.Exists(femPath)&&File.Exists(malePath)){
            try{
                using var doc=JsonDocument.Parse(File.ReadAllText(stampFile));
                if(doc.RootElement.TryGetProperty("sig",out var s)&&s.GetString()==sig){
                    Console.WriteLine(File.ReadAllText(stampFile));
                    return;
                }
            }catch{}
        }
        using var stock=Open(game,mapping);
        var femBody=BuildBody(stock,input,'F');
        var femHead=BuildHead(stock,'F');
        WritePack(femPath,[femBody,femHead]);
        var maleBody=BuildBody(stock,input,'M');
        var maleHead=BuildHead(stock,'M');
        WritePack(malePath,[maleBody,maleHead]);
        var meta=JsonSerializer.Serialize(new{
            sig,
            female="bodies/female.jbm3",
            male="bodies/male.jbm3",
            femaleMorphs=femBody.Morphs.Select(m=>m.name).ToArray(),
            maleMorphs=maleBody.Morphs.Select(m=>m.name).ToArray()
        });
        File.WriteAllText(stampFile,meta);
        Console.WriteLine(meta);
    }

    static DefaultFileProvider MountModForMesh(string game,string mapping,string modPath,string key,out ZipArchive? zip,out List<Stream> streams){
        zip=null;streams=new();
        string normKey=key+".uasset";
        if(File.Exists(modPath)&&Path.GetExtension(modPath).Equals(".zip",StringComparison.OrdinalIgnoreCase)){
            zip=ZipFile.OpenRead(modPath);
            var trios=new TrioIndex();
            foreach(var e in zip.Entries.Where(x=>x.Name.Length>0))trios.Visit(e.FullName,e.Length,e.Open);
            var streamsLocal=streams;
            var entries=zip.Entries.Where(x=>x.Name.Length>0).ToDictionary(x=>x.FullName.Replace('\\','/'),x=>x,StringComparer.OrdinalIgnoreCase);
            var stems=entries.Keys.Where(k=>k.EndsWith(".utoc",StringComparison.OrdinalIgnoreCase)).Select(k=>k[..^5]).ToArray();
            foreach(var stem in stems){
                if(!entries.TryGetValue(stem+".utoc",out var tocEntry)||!entries.TryGetValue(stem+".ucas",out var casEntry))continue;
                using var ts=tocEntry.Open();
                var tocBytes=new byte[tocEntry.Length];ts.ReadExactly(tocBytes);
                Stream cas;
                if(casEntry.Length<=128L*1024*1024){
                    var buf=new byte[casEntry.Length];using(var s=casEntry.Open())s.ReadExactly(buf);
                    cas=new MemoryStream(buf,false);
                }else{
                    var tmp=new FileStream(Path.Combine(Path.GetTempPath(),"jbm-prev-"+Guid.NewGuid().ToString("N")+".ucas"),
                        FileMode.CreateNew,FileAccess.ReadWrite,FileShare.None,1<<20,FileOptions.DeleteOnClose);
                    using(var s=casEntry.Open())s.CopyTo(tmp);
                    tmp.Position=0;cas=tmp;
                }
                var p=Open(game,mapping,register:prov=>prov.RegisterVfs(new FByteArchive("Preview_P.utoc",tocBytes,prov.Versions),cas,null));
                var vfs=p.MountedVfs.Single(v=>Path.GetFileName(v.Name)=="Preview_P.utoc");
                if(vfs.Files.ContainsKey(normKey)){streamsLocal.Add(cas);return p;}
                p.Dispose();cas.Dispose();
            }
            throw new InvalidDataException("Mesh not found in ZIP: "+key);
        }
        if(Directory.Exists(modPath)){
            foreach(var utoc in Directory.EnumerateFiles(modPath,"*.utoc",SearchOption.AllDirectories)){
                string stem=Path.ChangeExtension(utoc,null)!;
                if(!File.Exists(stem+".pak")||!File.Exists(stem+".ucas"))continue;
                var p=Open(game,mapping,stem);
                if(p.Files.ContainsKey(normKey))return p;
                p.Dispose();
            }
            throw new InvalidDataException("Mesh not found in folder: "+key);
        }
        return Open(game,mapping,Path.ChangeExtension(modPath,null)!);
    }

    public static void ExportArmor(string game,string mapping,string input,string modPath,string meshPath,char sex,string slot,string outFile){
        string key=meshPath.StartsWith("/Game/",StringComparison.OrdinalIgnoreCase)?"RSDragonwilds/Content/"+meshPath[6..]:meshPath;
        if(key.Contains('.'))key=key.Split('.')[0];
        ZipArchive? zip=null;
        List<Stream> streams=new();
        try{
            using var provider=MountModForMesh(game,mapping,modPath,key,out zip,out streams);
            var sk=provider.LoadPackageObject<USkeletalMesh>(key);
            var lod=sk.LODModels![0];
            var pts=Proof.Points(lod);
            var reference=new Reference(input,sex=='M');
            var surface=new Surface(reference.Points,reference.Faces);
            var morphs=new List<(string,V[])>();
            var fitted=pts;
            if(sex=='F'){
                var body=provider.LoadPackageObject<USkeletalMesh>("RSDragonwilds/Content/Art/Skeleton/Player/Body/F_MED_Body_A_01/SK_F_MED_Body_A_01");
                var std=Fighter.Standard(pts,body.LODModels![0],input,reference,pts.Length);
                if(std.Any(v=>v.LengthSquared()>1e-6f)){
                    morphs.Add(("JBM_F_StandardShape",std));
                    fitted=pts.Zip(std,V.Add).ToArray();
                }
            }
            var hits=fitted.Select(surface.Near).ToArray();
            var regions=MorphRules.Sample(sk,lod);
            foreach(var (name,field) in reference.Morphs){
                if(MorphRules.IsM465Morph(name,sex)){
                    if(MorphRules.TryTransferM465(name,sex,reference.Points,field,fitted,regions,out var m465,reference.Morphs))
                        morphs.Add((name,m465));
                    continue;
                }
                var d=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
                MorphRules.Apply(name,sex,regions,d);
                if(d.Any(v=>v.LengthSquared()>1e-6f))morphs.Add((name,d));
            }
            var meshData=ExtractMesh(sk,morphs);
            WritePack(outFile,[meshData]);
            var matParams=sk.SkeletalMaterials.Select((sm,idx)=>{
                UMaterialInterface? mi=null;
                try{sm.MaterialInterface?.TryLoad<UMaterialInterface>(out mi);}catch{}
                string? colorParam=null;
                var cur=mi;
                for(int d=0;d<6&&cur is UMaterialInstanceConstant mic;d++){
                    if(mic.VectorParameterValues!=null){
                        foreach(var vp in mic.VectorParameterValues){
                            string pn=vp.ParameterInfo?.Name.Text??"";
                            if(Regex.IsMatch(pn,@"(Primary|Secondary|Trim|Accent|Dye|Pigment|Tint|BaseColor|ArmorTint)",RegexOptions.IgnoreCase)){colorParam=pn;break;}
                        }
                    }
                    if(colorParam!=null)break;
                    cur=mic.Parent?.TryLoad<UMaterialInterface>(out var par)==true?par:null;
                }
                return new{slot=idx,name=mi?.Name??sm.MaterialSlotName.Text??$"Slot_{idx}",colorParam};
            }).ToArray();
            V lo=new(float.MaxValue),hi=new(float.MinValue);
            foreach(var p in pts){lo=V.Min(lo,p);hi=V.Max(hi,p);}
            Console.WriteLine(JsonSerializer.Serialize(new{
                file=Path.GetFileName(outFile),
                mesh=meshPath,
                name=sk.Name,
                sex=sex.ToString(),
                slot,
                vertices=pts.Length,
                triangles=lod.Indices!.Length/3,
                bounds=new[]{lo.X,lo.Y,lo.Z,hi.X,hi.Y,hi.Z},
                morphs=morphs.Select(m=>m.Item1).ToArray(),
                materialParams=matParams
            }));
        }finally{
            foreach(var s in streams)s.Dispose();
            zip?.Dispose();
        }
    }
}
