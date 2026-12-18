using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.RegularExpressions;
using CUE4Parse.UE4.Readers;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using static Program;

// Match by directory AND stem. Archive names never become extraction destinations.
sealed class TrioIndex {
    static readonly string[] Extensions=[".pak",".utoc",".ucas"];
    sealed record Part(long Size,Func<Stream> Open);
    sealed class Set(string key) {
        public readonly string Key=key;
        public readonly Dictionary<string,Part> Parts=new(StringComparer.OrdinalIgnoreCase);
        public bool Duplicate;
        public string? Inspection;
        public string Status {
            get {
                if(Duplicate)return "Duplicate companion";
                var missing=Extensions.Where(e=>!Parts.ContainsKey(e)).ToArray();
                if(missing.Length!=0)return "Missing "+string.Join(", ",missing);
                return Parts.Values.Any(p=>p.Size<=0)?"Empty companion":"Complete";
            }
        }
        public byte[] Read(string ext){
            var part=Parts[ext];
            using var input=part.Open();
            var b=new byte[checked((int)part.Size)];
            input.ReadExactly(b);
            Require(input.ReadByte()==-1,"Companion size mismatch");
            return b;
        }
    }
    readonly Dictionary<string,Set> groups=new(StringComparer.OrdinalIgnoreCase);
    public void Visit(string name,long length,Func<Stream> open){
        string ext=Path.GetExtension(name);
        if(!Extensions.Contains(ext,StringComparer.OrdinalIgnoreCase))return;
        if(name.Length>1024||name.Contains(':')||name.Split('/').Any(s=>s is "" or "." or ".."))return;
        string key=name[..^ext.Length];
        if(key.Length==0||key.EndsWith('/'))return;
        if(!groups.TryGetValue(key,out var set))groups.Add(key,set=new(key));
        if(!set.Parts.TryAdd(ext,new(length,open)))set.Duplicate=true;
    }
    public object[] Summary()=>groups.Values.Select(s=>new {path=s.Key,status=s.Status,note=s.Inspection}).ToArray<object>();

    // A wrapper directory or ZIP compression change does not change a reviewed
    // module. Pin every runtime member, including its scripts and definitions.
    static readonly Dictionary<string,string> Digests=new(){
        ["TikoOSRS_Ahrims"]="B720ED263422B9FF15BF2B600FB0E7FDF5281DC7FC8AFBF9D8A67C3273B877CA",
        ["TikoOSRS_Bandos"]="80F00075E29914C2B9E1B80E87BD106D8FC40798B4017667E652393CD329CA4D",
        ["TikoOSRS_FighterTorso"]="C94A98A8FA7BED114BEE589AE8A2A7A3D85A866E9F4E5238833CEF6DC3A6EF81",
        ["TikoOSRS_DragonArmour"]="62760979CE124CD647F83245ECAC00E443684A69E72CE624BB9A17ED238B2BE5",
        ["TikoOSRS_MetalArmour"]="B377DD0EBC6BBFAD48AA2B86FD64BA9DDD710F917203AF1A209AF69C23E4615B",
        ["TikoOSRS_HelmOfNeitiznot"]="2BC82818C65C65F1F5C29244007C44F31EB924CF679C0A4102146F4DB9D045E8",
        ["TikoOSRS_SlayerHelmet"]="C9D9EC7E8B768555C1011DD14C0AB9A722E33734FF444CAF7E38CDC442BD4971",
    };
    public static bool KnownModule(string name)=>Digests.ContainsKey(name);
    public Dictionary<string,string> VerifiedRoots(ZipArchive archive){
        var roots=new Dictionary<string,string>(StringComparer.Ordinal);
        foreach(var (module,expected) in Digests){
            var suffix=$"{module}/paks/{module}/{module}";
            var matches=groups.Values.Where(s=>s.Key==suffix||s.Key.EndsWith("/"+suffix,StringComparison.Ordinal)).Take(2).ToArray();
            if(matches.Length!=1||matches[0].Status!="Complete")continue;
            string root=matches[0].Key[..^("paks/"+module+"/"+module).Length];
            string stem=$"paks/{module}/{module}";
            var paths=new List<string>{"assets/10-items.jsonc","mod.json",stem+".pak",stem+".ucas",stem+".utoc","recipes/20-recipes.jsonc"};
            if(module=="TikoOSRS_Ahrims")paths.Add("ue4ss/scripts/main.lua");
            var files=archive.Entries.Where(e=>e.Name.Length>0&&e.FullName.StartsWith(root,StringComparison.OrdinalIgnoreCase)&&!Notices.IsDocument(e.FullName[root.Length..])).ToArray();
            if(files.Length!=paths.Count||files.Any(e=>e.Length is <=0 or >134217728))continue;
            using var hash=IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
            bool valid=true;
            foreach(string rel in paths){
                var entry=archive.GetEntry(root+rel);
                if(entry==null){valid=false;break;}
                using var stream=entry.Open();
                var data=new byte[checked((int)entry.Length)];
                stream.ReadExactly(data);
                if(stream.ReadByte()!=-1){valid=false;break;}
                hash.AppendData(SHA256.HashData(data));
            }
            if(valid&&Convert.ToHexString(hash.GetHashAndReset())==expected)roots[module]=root;
        }
        return roots;
    }

    // Bare cooked trios have no RuneSchema definitions. Inspect only the selected
    // archive's own exports. An inferred slot is never permission to rewrite.
    public void Inspect(string game,string mapping,EquipmentSlots slots,IEnumerable<string> definedModules,List<TikoBatch.Item> rows,Dictionary<string,object> details){
        var defined=definedModules.ToHashSet(StringComparer.OrdinalIgnoreCase);
        long budget=256L*1024*1024;
        int opened=0;
        foreach(var set in groups.Values){
            string module=Path.GetFileName(set.Key);
            if(set.Status!="Complete"||defined.Contains(module))continue;
            if(set.Parts.Values.Any(p=>p.Size>128*1024*1024)||set.Parts.Values.Sum(p=>p.Size)>budget||opened>=8){
                set.Inspection="Mesh preview limit reached";
                continue;
            }
            int before=rows.Count;
            ++opened;budget-=set.Parts.Values.Sum(p=>p.Size);
            try{
                using var p=Open(game,mapping,register:provider=>provider.RegisterVfs(
                    new FByteArchive("Inspection.utoc",set.Read(".utoc"),provider.Versions),new MemoryStream(set.Read(".ucas")),null));
                var mounted=p.MountedVfs.Single(v=>Path.GetFileName(v.Name)=="Inspection.utoc");
                foreach(string key in mounted.Files.Keys.Where(k=>k.EndsWith(".uasset",StringComparison.OrdinalIgnoreCase)).Take(4096)){
                    if(rows.Count>=3000){set.Inspection="Wearable limit reached";return;}
                    string name=Path.GetFileNameWithoutExtension(key);
                    string? slot=slots.Mesh(key);
                    bool stock=slot!=null;
                    if(slot is "Conflict" or "Other" or "Cape"||!name.StartsWith("SK_",StringComparison.OrdinalIgnoreCase))continue;
                    if(!stock&&!Regex.IsMatch(key,@"/(Armou?r|Equipment|Outfits?)/",RegexOptions.IgnoreCase))continue;
                    if(Regex.IsMatch(name,@"(Nude|Naked|BodyBase|Bare|Skin|Hair|Face)",RegexOptions.IgnoreCase))continue;
                    try{
                        if(p.Files[key]!=mounted.Files[key])continue;
                        var mesh=p.LoadPackage(key[..^7]).GetExports().OfType<USkeletalMesh>().SingleOrDefault();
                        if(mesh?.LODModels is not {Length:>0})continue;
                        string rig=mesh.Skeleton?.ResolvedObject?.Name.Text??"";
                        var hint=Regex.Match(rig+"_"+name,@"_(BODY|TORSO|TOP|LEGS|PANTS|HEAD|HELMET)(?:_|$)",RegexOptions.IgnoreCase);
                        slot??=hint.Groups[1].Value.ToUpperInvariant() switch{
                            "BODY" or "TORSO" or "TOP"=>"Torso","LEGS" or "PANTS"=>"Legs","HEAD" or "HELMET"=>"Head",_=>"Other"};
                        if(slot=="Other")continue;
                        var id=set.Key+"|"+key;
                        details[id]=MeshReport.Describe(mesh);
                        bool male=name.StartsWith("SK_M_",StringComparison.OrdinalIgnoreCase);
                        rows.Add(new(module,id,name,slot,stock?"Game mesh":"Cooked mesh","",male?"":id,male?id:"",false));
                    }catch(Exception){continue;}
                }
                set.Inspection=rows.Count==before?"No readable armour meshes":$"{rows.Count-before} armour meshes";
            }catch(Exception){set.Inspection="Cannot read this IoStore container";}
        }
    }
}
