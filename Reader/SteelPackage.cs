using System.Text;
using System.Text.Json;
using static Program;

static class SteelPackage {
    public const string Id="JACSteel";
    const string Mesh="SK_JBM_RBBB_F_SteelArmour_Body";
    const string Mask="T_JBM_RBBB_F_SteelArmour_Body_BM";
    public const string Item="ITEM_JBM_JACS_SteelArmour_Body";
    public const string Internal="jbm_jacs_steelarmour_body";
    public const string Persistence="rM1Ehd6ZQG2u4RBpZqTy2A";
    static byte[] Rename(byte[] src,bool item=false){
        // Rebuild Zen names via retoc after equal-width legacy name-map substitution.
        var text=Encoding.Latin1.GetString(src).Replace("RBBB","JACS");
        if(item)text=text.Replace("jbm_rbbb_steelarmour_body",Internal).Replace("mQkTWSh3h7AVksZ9aRvUqA",Persistence);
        Require(text.Length==src.Length,"Name width changed");
        return Encoding.Latin1.GetBytes(text);
    }
    static void MaskMips(byte[] pixels,string path,byte[] data){
        // BC1, two opaque endpoints. Preserve UE's four external and seven inline mip locations.
        using var bulk=File.Create(Path.ChangeExtension(path,".ubulk"));
        int offset=177;
        for(int size=1024;size>=1;size/=2){
            using var buffer=new MemoryStream();
            using var w=new BinaryWriter(buffer);
            for(int y=0;y<size;y+=4)for(int x=0;x<size;x+=4){
                uint bits=0;
                for(int i=0;i<16;i++){
                    int j=Math.Min(size-1,y+i/4)*size+Math.Min(size-1,x+i%4);
                    if(pixels[j]<128)bits|=1u<<(2*i);
                }
                w.Write(65535);w.Write(bits);
            }
            if(size>=128)buffer.WriteTo(bulk);
            else{
                Require(BitConverter.ToInt32(data,offset-16)==2*size,"Unknown mip layout");
                buffer.ToArray().CopyTo(data,offset);offset+=(int)buffer.Length+16;
            }
            var next=new byte[size*size/4];
            for(int i=0;i<size/2;i++)for(int j=0;j<size/2;j++){
                int k=2*(i*size+j);
                next[i*size/2+j]=(byte)((pixels[k]+pixels[k+1]+pixels[k+size]+pixels[k+size+1]+2)/4);
            }
            pixels=next;
        }
        Require(bulk.Length==696320 && offset==3033,"Unexpected mask size");
        File.WriteAllBytes(path,data);
    }
    public static void Build(string root,string proofPath,string job){
        Require(!Directory.Exists(job),"Use a fresh output directory");
        using var proof=new SteelProof(proofPath);
        string src=Path.Combine(root,"private","Steel56");
        string tree=Path.Combine(job,"tree");
        using var manifest=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(root,"Writer","templates.json")));
        var files=new Dictionary<string,string>();
        foreach(var entry in manifest.RootElement.EnumerateArray()){
            var rel=entry.GetProperty("path").GetString()!;
            Require(rel.StartsWith("RSDragonwilds/Content/JBM/")&&!rel.Contains("..")&&!rel.Contains('\\'),"Bad template location");
            string from=Path.Combine(src,rel),to=Path.Combine(tree,rel.Replace("RBBB","JACS"));
            Require(Hash(from)==entry.GetProperty("sha256").GetString(),"Template changed "+rel);
            files.Add(from,to);
        }
        Require(files.Count==72,"Steel inputs incomplete");
        foreach(var (from,to) in files){
            Directory.CreateDirectory(Path.GetDirectoryName(to)!);
            var name=Path.GetFileNameWithoutExtension(from);
            string ext=Path.GetExtension(from);
            if(name==Mesh){
                if(ext==".uasset"){
                    var exp=Path.ChangeExtension(from,".uexp");
                    Require(Hash(from)=="FB7E0FE289D3CAE3A63B70C868B83041FBFA85C59E904A8CAA47DE39359A0187" &&
                        Hash(exp)=="63D86EEE940A52390E2DB3472C641051A2A542BF5BDCD75C562AC19987F9C80F","Wrong envelope");
                    SteelWriter.Write(to,Rename(File.ReadAllBytes(from)),File.ReadAllBytes(exp),proof);
                }
            }else if(name==Mask && ext!=".uasset"){
                if(ext==".uexp")MaskMips(proof.mask,to,File.ReadAllBytes(from));
            }else if(ext==".uasset" || name.StartsWith("ITEM_"))
                File.WriteAllBytes(to,Rename(File.ReadAllBytes(from),name.StartsWith("ITEM_")));
            else File.Copy(from,to);
        }
        var mod=Path.Combine(job,"stage",Id);
        Directory.CreateDirectory(Path.Combine(mod,"registry"));
        Directory.CreateDirectory(Path.Combine(mod,"paks",Id));
        File.Copy(Path.Combine(root,"license-jonesing4space.txt"),Path.Combine(mod,"license-jonesing4space.txt"));
        File.WriteAllText(Path.Combine(mod,"ID.txt"),Id+"\r\n");
        var options=new JsonSerializerOptions{WriteIndented=true};
        File.WriteAllText(Path.Combine(mod,"mod.json"),JsonSerializer.Serialize(new {
            format=1,id=Id,name="Steel Body (JACS)",version="0.1.0-private",author="Jonesing4Space",
            contentRoot="/Game/JBM/Items/JACS/v1",requires=Array.Empty<string>(),
            description="Private Steel chest test. Female converter mesh and male reference fit. Optional JBM morphs."
        },options));
        string item="/Game/JBM/Items/JACS/v1/Items/"+Item+"."+Item;
        File.WriteAllText(Path.Combine(mod,"registry","10-items.jsonc"),JsonSerializer.Serialize(new {
            SchemaVersion=1,Entries=Array.Empty<string>(),NativeRegistries=new {Items=new[]{item}}
        },options));
    }
}
