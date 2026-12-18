using System.IO.Compression;
using System.Text;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using static Program;

// Refresh file inventories in the generated archive only. Bind a manifest to
// the package by its member paths. Never use these paths for filesystem I/O.
static class ArchiveInventory {
    public static void Refresh(string work,Dictionary<string,ZipArchiveEntry> entries,Dictionary<string,string> writes){
        int serial=0;
        string Read(ZipArchiveEntry e){
            Require(e.Length is >0 and <=4194304,"Invalid inventory size");
            using var source=e.Open();
            var bytes=new byte[e.Length];
            source.ReadExactly(bytes);
            return new UTF8Encoding(false,true).GetString(bytes).TrimStart('\uFEFF');
        }
        void Save(string key,string text){
            var file=Path.Combine(work,"inventory-"+serial+++".txt");
            File.WriteAllText(file,text);
            writes.Add(key,file);
        }
        string? Resolve(string manifest,string path){
            if(entries.ContainsKey(path))return path;
            var matches=entries.Keys.Where(k=>k.EndsWith("/"+path,StringComparison.OrdinalIgnoreCase)
                &&manifest.StartsWith(k[..^path.Length],StringComparison.OrdinalIgnoreCase)).Take(2).ToArray();
            return matches.Length==1?matches[0]:null;
        }
        foreach(var (key,entry) in entries.Where(p=>Path.GetFileName(p.Key).Equals("OWNED_FILES.txt",StringComparison.OrdinalIgnoreCase))){
            var text=Read(entry);
            if(!text.TrimStart().StartsWith('{'))continue;
            var doc=JsonNode.Parse(text)!;
            if(doc["files"] is not JsonArray files)continue;
            bool changed=false;
            var added=new List<JsonObject>();
            var seen=new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach(var item in files.OfType<JsonObject>()){
                if(item["path"]?.GetValue<string>() is not string path)continue;
                var member=Resolve(key,path);
                if(member==null||!seen.Add(member))continue;
                if(!writes.TryGetValue(member,out var file))continue;
                item["bytes"]=new FileInfo(file).Length;
                item["sha256"]=Hash(file).ToLowerInvariant();
                changed=true;
                if(!member.EndsWith(".utoc",StringComparison.OrdinalIgnoreCase))continue;
                var root=TrioIndex.PackageRoot(member);
                int wrapper=member.Length-path.Length;
                foreach(var (name,source) in writes.Where(p=>p.Key.StartsWith(root,StringComparison.OrdinalIgnoreCase)&&!entries.ContainsKey(p.Key))){
                    if(wrapper>root.Length||!seen.Add(name))continue;
                    added.Add(new JsonObject {["path"]=name[wrapper..],["bytes"]=new FileInfo(source).Length,
                        ["sha256"]=Hash(source).ToLowerInvariant(),["archive"]=item["archive"]?.DeepClone()});
                }
            }
            if(!changed)continue;
            foreach(var row in added)files.Add(row);
            Save(key,doc.ToJsonString(new JsonSerializerOptions{WriteIndented=true})+"\n");
        }
        foreach(var (key,entry) in entries.Where(p=>Path.GetFileName(p.Key).Equals("OWNED_FILES.sha256.txt",StringComparison.OrdinalIgnoreCase))){
            var text=Read(entry);
            var extra=new SortedSet<string>(StringComparer.Ordinal);
            var updated=Regex.Replace(text,@"(?m)^[0-9A-Fa-f]{64}([ \t]+[*]?)([^\r\n]+)",match=>{
                string path=match.Groups[2].Value;
                var member=Resolve(key,path);
                if(member==null||!writes.TryGetValue(member,out var file))return match.Value;
                if(member.EndsWith(".utoc",StringComparison.OrdinalIgnoreCase)){
                    var root=TrioIndex.PackageRoot(member);
                    int wrapper=member.Length-path.Length;
                    foreach(var (name,source) in writes.Where(p=>p.Key.StartsWith(root,StringComparison.OrdinalIgnoreCase)&&!entries.ContainsKey(p.Key)))
                        if(wrapper<=root.Length)extra.Add(Hash(source).ToLowerInvariant()+"  "+name[wrapper..]);
                }
                return Hash(file).ToLowerInvariant()+match.Groups[1].Value+path;
            });
            if(updated!=text)Save(key,updated.TrimEnd('\r','\n')+"\n"+string.Concat(extra.Select(s=>s+"\n")));
        }
    }
}
