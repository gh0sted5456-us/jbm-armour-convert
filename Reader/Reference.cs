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
    public Reference(string dir) {
        string path=Path.Combine(dir,"Female.npz");
        Require(File.Exists(path)&&Hash(path)=="5A238CAC7309A82676F5FD11156474C246748B3C8B08D6F9944094B73E524497","Missing or unknown JBM reference.");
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
        byte[] names=Read<byte>("names",85*96);
        var values=Read<Vector3>("D",85*Points.Length);
        for(int i=0;i<85;i++) Morphs.Add(Encoding.UTF32.GetString(names,i*96,96).TrimEnd('\0'),
            values[(i*Points.Length)..((i+1)*Points.Length)]);
    }
}
