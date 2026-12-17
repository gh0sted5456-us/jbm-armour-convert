using System.IO.Compression;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Text;
using static Program;

// This offline proof consumes a private, hash-pinned numpy export. No Python runtime needed.
sealed class Reference {
    public readonly Vector3[] Points;
    public readonly Triangle[] Faces;
    public readonly Dictionary<string,Vector3[]> Morphs=new();
    public Reference(string dir,bool male=false) {
        string path=Path.Combine(dir,male?"Male.npz":"Female.npz");
        Require(File.Exists(path)&&Hash(path)==(male?"1A0AF295ACCC3C9D22C28950AFD61F92E78A0936EEDC5A18EFD8FB0A55161706":"5A238CAC7309A82676F5FD11156474C246748B3C8B08D6F9944094B73E524497"),"Missing or unknown JBM reference.");
        using var file=ZipFile.OpenRead(path);
        T[] Read<T>(string key,int n) where T:unmanaged {
            using var br=new BinaryReader(file.GetEntry(key+".npy")!.Open());
            Require(br.ReadBytes(8).SequenceEqual(new byte[]{147,78,85,77,80,89,1,0}),"Invalid reference header.");
            var header=Encoding.ASCII.GetString(br.ReadBytes(br.ReadUInt16()));
            Require(header.Contains("False"),"Expected C-order array.");
            T[] result=new T[n];
            br.BaseStream.ReadExactly(MemoryMarshal.AsBytes(result.AsSpan()));
            Require(br.BaseStream.ReadByte()==-1,"Unexpected array length.");
            return result;
        }
        Points=Read<Vector3>("P",5110);
        Faces=Read<Triangle>("T",8694);
        int count=male?79:85, stride=male?92:96;
        byte[] names=Read<byte>("names",count*stride);
        var values=Read<Vector3>("D",count*Points.Length);
        for(int i=0;i<count;i++) Morphs.Add(Encoding.UTF32.GetString(names,i*stride,stride).TrimEnd('\0'),
            values[(i*Points.Length)..((i+1)*Points.Length)]);
    }
}
