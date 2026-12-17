using System.Text;
using System.Security.Cryptography;
using static Program;

// Narrow UE 5.6 unversioned, little-endian, cooked legacy package for retoc to-zen.
// No editor-only fields, external data, name numbers, optional imports or streaming LODs.
sealed class CookedPackage(string path, string[] referenced) {
    const int Magic=unchecked((int)0x9e2a83c1);
    readonly List<string> names=[..referenced];
    readonly List<int[]> imports=[];
    readonly List<(int[] head,byte[] payload,int[] tail)> exports=[];
    readonly List<int> dependencies=[];
    int Index(string s) {
        int i=names.IndexOf(s);
        if(i>=0)return i;
        names.Add(s);
        return names.Count-1;
    }
    public void Import(string package,string type,int outer,string name) =>
        imports.Add([Index(package),0,Index(type),0,outer,Index(name),0,0]);
    public void Export(int type,int template,int outer,string name,byte[] bytes,
        int[] serialize,int[] create,bool mesh=false,bool material=false) {
        int first=dependencies.Count;
        dependencies.AddRange(serialize);
        dependencies.AddRange([type,template]);
        dependencies.AddRange(create);
        exports.Add(([type,0,template,outer,Index(name),0,outer==0?11:2],bytes,
            [0,0,0,0,0,outer==0&&!mesh&&!material?0:1,mesh||material?1:0,0,first,mesh?1:0,serialize.Length-(mesh?1:0),2,create.Length]));
    }
    public void Save(string tree,int? emptyBulkOffset=null) {
        Require(path.StartsWith("/Game/JBM/")&&!path.Contains(".."),"Invalid owned path");
        var dest=Path.Combine(tree,"RSDragonwilds/Content",path[6..]);
        Directory.CreateDirectory(Path.GetDirectoryName(dest)!);
        Index(path);
        using var data=new MemoryStream();
        using var w=new BinaryWriter(data);
        void String(string value) {
            Require(value.All(c=>c>0&&c<128),"Expected ASCII name");
            w.Write(value.Length+1);w.Write(Encoding.ASCII.GetBytes(value));w.Write((byte)0);
        }
        void Ints(int[] values){foreach(var v in values)w.Write(v);}
        int Here()=>checked((int)data.Position);
        void Set(int offset,int value)=>BitConverter.TryWriteBytes(data.GetBuffer().AsSpan(offset),value);
        w.Write(Magic);w.Write(-9);w.Write(new byte[44]);
        String(path);
        int s=Here();
        w.Write(new byte[184]);
        int nameStart=Here();
        foreach(var n in names){String(n);w.Write(0);}
        int importStart=Here();
        foreach(var i in imports)Ints(i);
        int exportStart=Here();
        int depends=exportStart+96*exports.Count;
        int registry=depends+4*exports.Count;
        int preload=registry+4;
        int resources=preload+4*dependencies.Count;
        int header=resources+(emptyBulkOffset.HasValue?53:0);
        long offset=header;
        using var payload=new MemoryStream();
        foreach(var (head,bytes,tail) in exports){
            Ints(head);w.Write((long)bytes.Length);w.Write(offset);Ints(tail);
            payload.Write(bytes);offset+=bytes.Length;
        }
        Require(Here()==depends,"Bad export map size");
        w.Write(new byte[preload-depends]);Ints(dependencies.ToArray());
        if(emptyBulkOffset is int bulk){
            w.Write(2);w.Write(1);w.Write((byte)0);w.Write(0);
            w.Write((long)bulk);w.Write(-1L);w.Write(0L);w.Write(0L);w.Write(63);w.Write(0);
        }
        Require(Here()==header,"Bad resource table");
        Set(44,header);
        void Field(int pos,int v)=>Set(s+pos,v);
        Field(0,unchecked((int)0x80002200));Field(4,names.Count);Field(8,nameStart);
        Field(16,importStart);Field(28,exports.Count);Field(32,exportStart);
        Field(36,imports.Count);Field(40,importStart);
        foreach(int i in new[]{48,56,64})Field(i,depends);
        Field(84,1);Field(88,exports.Count);Field(92,names.Count);
        Field(140,registry);Field(144,checked((int)offset));
        Field(160,dependencies.Count);Field(164,preload);Field(168,referenced.Length);
        Field(172,-1);Field(176,-1);Field(180,emptyBulkOffset.HasValue?resources:-1);
        // retoc rebuilds the Zen name hashes and container checksums.
        payload.Write(BitConverter.GetBytes(Magic));
        SHA256.HashData(payload.ToArray()).AsSpan(0,20).CopyTo(data.GetBuffer().AsSpan(24));
        File.WriteAllBytes(dest+".uasset",data.ToArray());
        File.WriteAllBytes(dest+".uexp",payload.ToArray());
    }
}
