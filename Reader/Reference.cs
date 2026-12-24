using System.IO.Compression;
using System.Numerics;
using System.Runtime.InteropServices;
using System.Text;
using System.Text.RegularExpressions;
using static Program;

// Loads JBM body morph references from either the GitHub-synced AppData directory
// (JBM_MORPHS_DIR, allowing independent JBM morph updates) or the hash-pinned local private/ pack.
sealed class Reference {
    public readonly Vector3[] Points;
    public readonly Triangle[] Faces;
    public readonly Dictionary<string,Vector3[]> Morphs=new();
    public Reference(string dir,bool male=false) {
        string? synced=Environment.GetEnvironmentVariable("JBM_MORPHS_DIR");
        string fileName=male?"Male.npz":"Female.npz";
        bool usingSynced=!string.IsNullOrWhiteSpace(synced)&&File.Exists(Path.Combine(synced,fileName));
        string path=usingSynced?Path.Combine(synced!,fileName):Path.Combine(dir,fileName);
        if(!usingSynced)
            Require(File.Exists(path)&&Hash(path)==(male?"F329DF9D3CC85CDE71FBC366F2827E0E62C33352AD8A263EC1885650FB47B9FD":"76AAE9B829F4A9B41213150C228E4DA21DA79B2B65FDE645538ED91F9E509D27"),"Missing or unknown JBM reference.");
        using var file=ZipFile.OpenRead(path);
        (string header,T[] data) ReadArray<T>(string key) where T:unmanaged {
            using var br=new BinaryReader(file.GetEntry(key+".npy")!.Open());
            Require(br.ReadBytes(6).SequenceEqual(new byte[]{147,78,85,77,80,89}),"Invalid reference header.");
            byte major=br.ReadByte();br.ReadByte();
            int hdrLen=major==1?br.ReadUInt16():br.ReadInt32();
            var header=Encoding.ASCII.GetString(br.ReadBytes(hdrLen));
            Require(header.Contains("False"),"Expected C-order array.");
            using var ms=new MemoryStream();
            br.BaseStream.CopyTo(ms);
            var raw=ms.ToArray();
            int elem=Marshal.SizeOf<T>();
            Require(raw.Length%elem==0,"Unexpected array byte length.");
            var result=new T[raw.Length/elem];
            raw.AsSpan().CopyTo(MemoryMarshal.AsBytes(result.AsSpan()));
            return (header,result);
        }
        (_,Points)=ReadArray<Vector3>("P");
        (_,Faces)=ReadArray<Triangle>("T");
        var (nHdr,nameBytes)=ReadArray<byte>("names");
        var shapeMatch=Regex.Match(nHdr,@"'shape'\s*:\s*\(\s*(\d+)");
        var strideMatch=Regex.Match(nHdr,@"[<|]U(\d+)");
        int count=shapeMatch.Success?int.Parse(shapeMatch.Groups[1].Value):(male?82:100);
        int stride=strideMatch.Success?int.Parse(strideMatch.Groups[1].Value)*4:(male?92:96);
        Require(count>0&&nameBytes.Length==count*stride,"Unexpected morph name array shape.");
        var (_,values)=ReadArray<Vector3>("D");
        Require(values.Length==count*Points.Length,"Unexpected morph delta array shape.");
        for(int i=0;i<count;i++) Morphs.Add(Encoding.UTF32.GetString(nameBytes,i*stride,stride).TrimEnd('\0'),
            values[(i*Points.Length)..((i+1)*Points.Length)]);
    }
}
