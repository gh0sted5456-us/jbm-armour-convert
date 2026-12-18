using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using static Program;

// Recognition happens before conversion. The uncompressed path scan is restricted
// to the pinned Fighter UE 5.6 container. Unknown layouts never use this adapter.
static class RigAudit {
    const string Stem="TikoOSRS_FighterTorso";
    const string Toc="B9F5000785F7712B2DCF876FA945EAB70218A59D5FE2B1AE62CFB0E1246E45E8";
    const string Cas="7B907B769FB01CC6A6130A00FE48164C98A96C48F0A2064A2E0F4500FF39B3B3";
    public static void Identify(string path,bool quiet=false){
        byte[] data;
        if(Path.GetExtension(path).Equals(".zip",StringComparison.OrdinalIgnoreCase)){
            using var archive=ZipFile.OpenRead(path);
            byte[] Read(string ext,int size,string hash){
                string key=$"RuneSchema/mods/{Stem}/paks/{Stem}/{Stem}."+ext;
                var e=archive.GetEntry(key)??throw new InvalidDataException("Missing Fighter input");
                Require(e.Length==size,"Unknown Fighter file size");
                using var stream=e.Open();
                var bytes=new byte[size];stream.ReadExactly(bytes);
                Require(stream.ReadByte()==-1&&Convert.ToHexString(SHA256.HashData(bytes))==hash,"Unknown Fighter revision");
                return bytes;
            }
            Read("utoc",7497,Toc);
            data=Read("ucas",23628896,Cas);
        }else{
            Fighter.Pin(Path.ChangeExtension(path,null)!);
            data=File.ReadAllBytes(Path.ChangeExtension(path,"ucas"));
        }
        foreach(char sex in "FM"){
            var name=$"{sex}_MED_BODY_IronArmour_01";
            var pathRoot=$"/Game/Art/Skeleton/Armour/{sex}_MED/IronArmour_01/";
            foreach(string prefix in new[]{"SKEL_","ABP_"})
                Require(data.AsSpan().IndexOf(Encoding.ASCII.GetBytes(pathRoot+prefix+name))>=0,"Missing expected Iron Armour binding");
        }
        if(!quiet)Console.WriteLine("IronArmour_01");
    }
}
