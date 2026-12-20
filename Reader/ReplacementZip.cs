using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Program;

// Every ZIP conversion starts with the input archive. The writer supplies only
// verified IoStore replacements, policy files, and notices. Nothing is renamed.
static class ReplacementZip {
    static readonly StringComparer CI=StringComparer.OrdinalIgnoreCase;
    static string Norm(string path)=>path.Replace('\\','/');
    static string Digest(Stream input)=>Convert.ToHexString(SHA256.HashData(input));
    static bool Inventory(string name)=>Regex.IsMatch(name,@"(?i)(^|/)OWNED_FILES(\.sha256)?\.txt$");
    static bool Safe(string key)=>key.Length is >0 and <=512&&!key.Any(char.IsControl)&&
        !key.Contains(':')&&key.Split('/').All(s=>s is not ("" or "." or "..")&&s==s.TrimEnd(' ','.'));
    public static Dictionary<string,ZipArchiveEntry> Index(ZipArchive archive,bool output=false){
        Require(archive.Entries.Count is >0 and <=20000&&archive.Entries.Sum(e=>e.Length)<=(output?5L:4L)*1024*1024*1024,"Unsafe or oversized ZIP");
        var entries=new Dictionary<string,ZipArchiveEntry>(CI);
        foreach(var entry in archive.Entries){
            var key=Norm(entry.FullName);
            bool dir=key.EndsWith('/');
            Require(Safe(dir?key[..^1]:key)&&(!dir||entry.Length==0)&&((entry.ExternalAttributes>>16)&0xf000)!=0xa000&&
                entries.TryAdd(key,entry),"Unsafe, linked or duplicate ZIP member: "+key);
        }
        return entries;
    }
    static string Name(string source){
        string stem=Regex.Replace(Path.GetFileNameWithoutExtension(source),@"[^\p{L}\p{Nd}._ -]+","-").Trim(' ','.');
        if(stem.Length>64)stem=stem[..64].TrimEnd(' ','.');
        return (stem==""?"Armour":stem)+"-JBM-0.8.1.zip";
    }
    public static (string output,Dictionary<string,string> hashes) Write(string job,string source,string sha,
            Dictionary<string,ZipArchiveEntry> entries,Dictionary<string,string> writes){
        var containers=new HashSet<string>(CI);
        foreach(var (name,file) in writes){
            Require(Safe(name),"Unsafe output path");
            if(name.EndsWith(".utoc",StringComparison.OrdinalIgnoreCase)){
                var stem=name[..^5];
                foreach(string ext in new[]{".utoc",".ucas",".pak"})
                    Require(entries.ContainsKey(stem+ext),"Original trio missing: "+stem);
                Require(writes.ContainsKey(stem+".ucas")&&writes.ContainsKey(stem+".jbmfit"),"Incomplete mesh replacement");
                using var fit=JsonDocument.Parse(File.ReadAllBytes(writes[stem+".jbmfit"]));
                Require(fit.RootElement.GetProperty("tocSha256").GetString()==Hash(file),"Stale mesh rules");
                containers.Add(name);containers.Add(stem+".ucas");
            }
        }
        Require(containers.Count>0,"No verified mesh replacements");
        foreach(var (name,file) in writes){
            if(!entries.TryGetValue(name,out var old)||containers.Contains(name))continue;
            using var original=old.Open();
            Require(Digest(original)==Hash(file),"Refusing to overwrite an original non-mesh file: "+name);
        }
        const string instructions="JBM-INSTALL.txt";
        Require(!entries.ContainsKey(instructions),"Already converted. Use the original mod ZIP.");
        var guide=Path.Combine(job,instructions);
        File.WriteAllLines(guide,[
            "JBM armour | Full replacement ZIP", "",
            "1. Close Dragonwilds. Keep your original download for rollback.",
            "2. Remove the original installed mod and any previous conversion of that same mod.",
            "3. Install this ZIP using the original mod's folder layout and dependencies.",
            "4. Start the game only after the complete replacement is in place.",
            "", "Never load both versions together. Do not remove shared dependencies or delete saves.",
            "Keep each .jbmfit file beside its matching .pak, .utoc and .ucas.",
            "JBM is optional for vanilla fit. Shader and headwear rules require a compatible JBM runtime.",
            "The original author's license, credits and installation requirements still apply."
        ]);
        writes.Add(instructions,guide);
        ArchiveInventory.Refresh(job,entries,writes);
        var output=Path.Combine(job,Name(source));
        var hashes=new Dictionary<string,string>(CI);
        var partial=output+".partial";
        using(var zip=ZipFile.Open(partial,ZipArchiveMode.Create)){
            var buffer=new byte[131072];
            foreach(string name in entries.Keys.Concat(writes.Keys).Distinct(CI)){
                entries.TryGetValue(name,out var original);
                bool replace=writes.TryGetValue(name,out var path);
                using Stream data=replace?File.OpenRead(path!):original!.Open();
                var member=zip.CreateEntry(original?.FullName??name,CompressionLevel.Fastest);
                if(original!=null){
                    member.LastWriteTime=original.LastWriteTime;
                    member.ExternalAttributes=original.ExternalAttributes;
                    member.Comment=original.Comment;
                }
                using var dest=member.Open();
                using var hash=IncrementalHash.CreateHash(HashAlgorithmName.SHA256);
                long expected=replace?new FileInfo(path!).Length:original!.Length,length=0;
                int count;
                while((count=data.Read(buffer))!=0){
                    length+=count;
                    Require(length<=expected,"ZIP size mismatch");
                    hash.AppendData(buffer,0,count);dest.Write(buffer,0,count);
                }
                Require(length==expected,"Truncated ZIP member");
                hashes.Add(name,Convert.ToHexString(hash.GetHashAndReset()));
            }
        }
        using(var zip=ZipFile.OpenRead(partial)){
            var actual=Index(zip,true);
            Require(actual.Count==hashes.Count,"ZIP entry count changed");
            foreach(var (name,hash) in hashes){
                var entry=actual[name];
                if(entries.TryGetValue(name,out var old)){
                    Require(entry.FullName==old.FullName,"Original path changed: "+name);
                    if(!containers.Contains(name)&&!(Inventory(name)&&writes.ContainsKey(name))){
                        using var src=old.Open();
                        Require(hash==Digest(src),"Original module, recipe or asset changed: "+name);
                    }
                }
                using var read=entry.Open();
                Require(Digest(read)==hash,"ZIP verification failed: "+name);
            }
        }
        Require(Hash(source)==sha,"Source changed during conversion");
        var protectedFiles=entries.Keys.Where(k=>Regex.IsMatch(k,@"(?i)(^|/)(mod\.json$|recipes/|assets/)|\.lua$")).ToDictionary(k=>k,k=>hashes[k]);
        File.WriteAllText(Path.Combine(job,"replacement.json"),JsonSerializer.Serialize(new{
            sourceFiles=entries.Count,outputFiles=hashes.Count,convertedTrios=containers.Count/2,
            changedContainers=containers,added=hashes.Keys.Except(entries.Keys,CI),protectedFiles,files=hashes}));
        return (output,hashes);
    }
    public static void Pinned(string source,string job,string expected){
        Require(Hash(source)==expected,"ZIP changed since scan");
        using var archive=ZipFile.OpenRead(source);
        var entries=Index(archive);
        var writes=new Dictionary<string,string>(CI);
        var stage=Path.Combine(job,"stage","RuneSchema","mods");
        foreach(var dir in Directory.EnumerateDirectories(stage)){
            string id=Path.GetFileName(dir);
            Require(Regex.IsMatch(id,@"^TikoOSRS_[a-zA-Z0-9_]+$"),"Unexpected staged module");
            string marker=entries.Keys.Single(k=>("/"+k).EndsWith("/"+id+"/mod.json",StringComparison.Ordinal));
            string root=marker[..^8];
            string stem="paks/"+id+"/"+id;
            foreach(var path in Directory.EnumerateFiles(dir,"*",SearchOption.AllDirectories)){
                string rel=Norm(Path.GetRelativePath(dir,path)),key=root+rel;
                if(rel==stem+".utoc"||rel==stem+".ucas"||rel==stem+".jbmfit"||
                    rel is "license-jonesing4space.txt" or "JBM-CONVERSION.txt"||rel.StartsWith("Notices/")){
                    writes.Add(key,path);
                }else{
                    Require(entries.ContainsKey(key),"New runtime file forbidden: "+key);
                    using var src=entries[key].Open();
                    Require(Digest(src)==Hash(path),"Staged recipe, owner or runtime file changed: "+key);
                }
            }
        }
        if(!entries.ContainsKey("INSTALL-AND-REPORT.txt"))writes.Add("INSTALL-AND-REPORT.txt",Path.Combine(job,"INSTALL-AND-REPORT.txt"));
        var (output,_)=Write(job,source,expected,entries,writes);
        File.Move(output+".partial",output);
    }
}