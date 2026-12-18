using System.IO.Compression;
using System.Security.Cryptography;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Program;

// Treat source documents as data. Never extract an archive-supplied path.
static class Notices {
    const string Module = "TikoOSRS_FighterTorso";
    const int MaxFile = 2 * 1024 * 1024;
    static readonly Regex Label = new(
        @"licen[cs]|copy(?:ing|right|left)|legal|notices?|credits?|attributions?|permissions?|redistribut|terms|consent|third[\W_]*party|read[\W_]*me|acknowledg|authors?|eula|spdx|disclaimer|unlicen[cs]e|^(?:mit|bsd|apache|[al]?gpl|mpl|cc[-_ ]by)\b",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);
    public static bool IsDocument(string relative)=>Label.IsMatch(relative)
        && Path.GetExtension(relative).ToLowerInvariant() is "" or ".txt" or ".md" or ".rst" or ".pdf" or ".license" or ".licence";
    static readonly Regex Terms = new(
        @"copyright|©|licen[sc]ed? (?:to|under|agreement)|all rights reserved|(?:may not|do not|don't|no) (?:copy|redistribute|reupload|re-upload|modify|repost)|permission (?:is|to|required)|creative commons|spdx-licen[sc]e|redistribution (?:and|of)",
        RegexOptions.IgnoreCase | RegexOptions.CultureInvariant | RegexOptions.NonBacktracking);
    record Doc(string Name, byte[] Bytes, bool Custom);
    sealed class Scan {
        public readonly List<Doc> Docs = new();
        int visits, budget = 16 * 1024 * 1024;
        public void Visit() => Require(++visits <= 20000, "Too many files. Select just the armour mod.");
        public void Add(string name, long size, Func<Stream> open, bool custom = false, bool namedOnly = false) {
            var ext = Path.GetExtension(name).ToLowerInvariant();
            bool named = custom || Label.IsMatch(name);
            if (custom) Require(ext == ".txt", "Choose a .txt license.");
            if (namedOnly && !named) return;
            if (ext is not ("" or ".txt" or ".md" or ".markdown" or ".rst" or ".rtf" or ".pdf" or ".html" or ".htm" or ".text" or ".license" or ".licence" or ".spdx" or ".adoc" or ".docx" or ".odt" or ".json" or ".xml" or ".yaml" or ".yml")) {
                if (named && Label.IsMatch(Path.GetFileNameWithoutExtension(name)))
                    throw new InvalidDataException("Unsupported notice format. Use a mod folder with a plain text copy of " + Path.GetFileName(name));
                return;
            }
            if (!named && ext is not (".txt" or ".md" or ".rst" or ".markdown" or ".text")) return;
            Require(size is >= 0 and <= MaxFile && size <= budget, "Notice scan limit exceeded (2 MiB per file, 16 MiB total).");
            budget -= (int)size;
            using var stream = open();
            byte[] bytes = new byte[(int)size];
            stream.ReadExactly(bytes);
            Require(stream.ReadByte() == -1, "A notice changed or exceeded its declared size.");
            if (custom || !named) {
                using var reader = new StreamReader(new MemoryStream(bytes), new UTF8Encoding(false, custom), true);
                string text;
                try { text = reader.ReadToEnd(); }
                catch (DecoderFallbackException) { throw new InvalidDataException("Save your license as UTF-8 text."); }
                if (custom) Require(!string.IsNullOrWhiteSpace(text) && !text.Contains('\0'), "Choose a non-empty plain text license.");
                else if (!Terms.IsMatch(text)) return;
            }
            Require(Docs.Count < 64, "More than 64 notices. Select just the armour mod.");
            Require(name.Length <= 512 && !name.Any(char.IsControl) && !name.Contains(':') && !name.Contains('\\')
                && name.Split('/').All(p => p is not ("" or "." or "..")), "Invalid notice path.");
            Docs.Add(new Doc(name, bytes, custom));
        }
        public void Archive(string path) {
            using var zip = ZipFile.OpenRead(path);
            Require(zip.Entries.Count<=20000,"Too many archive members.");
            var roots=zip.Entries.Select(e=>e.FullName.Replace('\\','/'))
                .Select(s=>s.EndsWith("/mod.json",StringComparison.OrdinalIgnoreCase)?s[..^8]:
                    s.EndsWith(".utoc",StringComparison.OrdinalIgnoreCase)?TrioIndex.PackageRoot(s):"")
                .Where(s=>s.Length>0).ToHashSet(StringComparer.OrdinalIgnoreCase);
            foreach (var e in zip.Entries) {
                Visit();
                if (e.Name.Length == 0) continue;
                var name = e.FullName.Replace('\\','/');
                const string mods="RuneSchema/mods/";
                var start=("/"+name).LastIndexOf("/"+mods,StringComparison.OrdinalIgnoreCase);
                if(start>=0){
                    var shared=name[(start+mods.Length)..];
                    var top=shared.Split('/')[0];
                    if(shared.Contains('/')&&!TrioIndex.KnownModule(top)&&!roots.Contains(name[..(start+mods.Length)]+top+"/")&&!Label.IsMatch(top)&&!top.Equals("docs",StringComparison.OrdinalIgnoreCase))continue;
                }
                Add(name, e.Length, e.Open);
            }
        }
        public void Folder(string path) {
            var dir = new DirectoryInfo(Directory.Exists(path) ? path : Path.GetDirectoryName(path)!);
            var root = dir;
            if (dir.Parent?.Name.Equals("paks", StringComparison.OrdinalIgnoreCase) == true &&
                dir.Parent.Parent is {} parent && File.Exists(Path.Combine(parent.FullName, "mod.json"))) root = parent;
            Require(root.Parent != null, "Choose a mod folder, not the drive root.");
            Require((root.Attributes & FileAttributes.ReparsePoint)==0, "Choose the original mod folder instead of a link.");
            bool module = File.Exists(Path.Combine(root.FullName, "mod.json"));
            // A loose trio can be in a shared download directory. Do not collect
            // unrelated documents alongside other mods.
            bool mixed = !module && (root.Name.Equals("Downloads",StringComparison.OrdinalIgnoreCase)
                || root.EnumerateFiles().Count(f => f.Extension.Equals(".utoc",StringComparison.OrdinalIgnoreCase)) > 1);
            bool Related(string name) => name.StartsWith(Path.GetFileNameWithoutExtension(path),StringComparison.OrdinalIgnoreCase)
                || name.StartsWith("Tiko",StringComparison.OrdinalIgnoreCase) && Path.GetFileName(path).StartsWith("Tiko",StringComparison.OrdinalIgnoreCase)
                || name.StartsWith("RBBB",StringComparison.OrdinalIgnoreCase) && Path.GetFileName(path).StartsWith("RSHCRBBB",StringComparison.OrdinalIgnoreCase);
            void Walk(DirectoryInfo here, int depth) {
                Require(depth <= 12, "Notice folders are nested too deeply.");
                foreach (var entry in here.EnumerateFileSystemInfos()) {
                    Visit();
                    if (mixed && depth==0 && !Related(entry.Name)) continue;
                    if ((entry.Attributes & FileAttributes.ReparsePoint) != 0) {
                        Require(!module && !Label.IsMatch(entry.Name), "A linked file prevents notice verification. Use the original ZIP.");
                        continue;
                    }
                    if (entry is DirectoryInfo sub) {
                        if (module || depth > 0 || Label.IsMatch(sub.Name) || sub.Name.Equals("docs",StringComparison.OrdinalIgnoreCase))
                            Walk(sub, depth+1);
                    } else if (entry is FileInfo file) {
                        Add(Path.GetRelativePath(root.FullName,file.FullName).Replace('\\','/'), file.Length, file.OpenRead,
                            namedOnly: !module && depth == 0 && !Directory.Exists(path));
                    }
                }
            }
            Walk(root, 0);
            if (module && root.Name.Equals(Module,StringComparison.OrdinalIgnoreCase) && root.Parent!.Name.Equals("mods",StringComparison.OrdinalIgnoreCase)) {
                foreach (var file in root.Parent.EnumerateFiles()) {
                    Visit();
                    if (!file.Name.StartsWith("Tiko",StringComparison.OrdinalIgnoreCase) || !Label.IsMatch(file.Name)) continue;
                    Require((file.Attributes & FileAttributes.ReparsePoint)==0,"Linked shared notice. Use the original ZIP.");
                    Add("Shared/"+file.Name,file.Length,file.OpenRead);
                }
            }
        }
    }
    public static void Run(string[] args) {
        Require(args.Length is 3 or 6, "Invalid notice request.");
        var url=(Environment.GetEnvironmentVariable("JAC_SOURCE_URL")??"").Trim();
        Require(url.Length==0 || (url.Length<=2048 && !url.Any(c=>char.IsWhiteSpace(c)||char.IsControl(c)||c=='\\')
            && Uri.TryCreate(url,UriKind.Absolute,out var page) && page.Scheme=="https" && page.IsDefaultPort && page.UserInfo.Length==0
            && Regex.IsMatch(url,@"^https://(?:www\.)?(?:nexusmods\.com/(?:games/)?[a-z0-9_-]+/mods/\d+|curseforge\.com/[a-z0-9_-]+/(?:mods|projects|game-mods)/[a-z0-9_-]+)/?(?:[?#].*)?\z",RegexOptions.IgnoreCase|RegexOptions.CultureInvariant)),
            "Enter a full HTTPS Nexus Mods or CurseForge mod page URL.");
        var scan = new Scan();
        if (args[1] != "-") {
            var source = Path.GetFullPath(args[1]);
            Require(File.Exists(source) || Directory.Exists(source), "Original source unavailable for notice scan.");
            if (File.Exists(source) && Path.GetExtension(source).Equals(".zip",StringComparison.OrdinalIgnoreCase)) scan.Archive(source);
            else scan.Folder(source);
        }
        if (args[2] != "-") {
            var custom = new FileInfo(args[2]);
            Require(custom.Exists && (custom.Attributes & FileAttributes.ReparsePoint)==0,"Selected license unavailable. Choose it again.");
            scan.Add(custom.Name, custom.Length, custom.OpenRead, custom:true);
        }
        var docs = scan.Docs.OrderBy(d=>d.Custom).ThenBy(d=>d.Name,StringComparer.Ordinal).ToList();
        var files = docs.Select((d,i) => {
            var ext = Path.GetExtension(d.Name).ToLowerInvariant();
            var leaf = Regex.Replace(Path.GetFileNameWithoutExtension(d.Name), @"[^A-Za-z0-9_.-]", "_");
            leaf = leaf[..Math.Min(64,leaf.Length)];
            if (ext is "" or ".html" or ".htm" or ".json" or ".xml" or ".yaml" or ".yml") ext += ".txt";
            string path = d.Custom ? "Notices/Modder/license.txt" : $"Notices/Original/{i+1:D2}-{leaf}{ext}";
            return new {name=d.Name, custom=d.Custom, path, sha256=Convert.ToHexString(SHA256.HashData(d.Bytes))};
        }).ToArray();
        var fingerprint = Convert.ToHexString(SHA256.HashData(JsonSerializer.SerializeToUtf8Bytes(files)));
        if (args.Length == 6) {
            Require(args[5]=="-" || args[5]==fingerprint, "Notices changed. Drop the mod again and review the files.");
            var mod = Path.GetFullPath(args[3]);
            var project = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
            var rel = Path.GetRelativePath(Path.Combine(project,".work"),mod).Replace('\\','/');
            Require(Regex.IsMatch(rel,@"^(?:Fighter/[a-f0-9]{32}/stage/JACFighter(?:Standalone)?|Steel/[a-f0-9]{32}/stage/JACSteel|Batch/[a-f0-9]{32}/stage/AutoFit|Batch/[a-f0-9]{32}/stage/RuneSchema/mods/(?:JAC|TikoOSRS_)(?:Bandos|DragonArmour|MetalArmour|Ahrims|FighterTorso|HelmOfNeitiznot|SlayerHelmet))$")
                && Directory.Exists(mod) && args[4] is "Standalone" or "AddOn", "Invalid notice destination.");
            void Save(string path, byte[] bytes) {
                var target = Path.Combine(mod,path);
                Directory.CreateDirectory(Path.GetDirectoryName(target)!);
                using (var output = new FileStream(target,FileMode.CreateNew,FileAccess.Write)) output.Write(bytes);
                Require(Hash(target)==Convert.ToHexString(SHA256.HashData(bytes)), "Notice copy verification failed.");
            }
            string sourceName=Path.GetFileName(mod) switch {
                "AutoFit"=>Path.GetFileName(args[1]),
                "JACSteel"=>"RBBB 3 Steel chest",
                "JACFighter" or "JACFighterStandalone"=>"Fighter Torso by Tiko Developments",
                var module=>Regex.Replace(module,"^(?:TikoOSRS_|JAC)","")+" by Tiko Developments"
            };
            var lines = new List<string> {
                "JBM Armour Converter  |  Jonesing4Space (J4S)", "",
                "Source armour — "+sourceName,
                "Conversion — " + (args[4]=="Standalone"?"Standalone":"Add-on") + " with optional JBM morph support.",
                "The converter prepared the armour mesh for JBM morphs while retaining a vanilla fit.", "",
                "The original mod author retains ownership of their work and sets its license terms.",
                "Jonesing4Space (J4S) owns its original JBM content and conversion contributions.",
                "See license-jonesing4space.txt for the terms covering those contributions.",
                "Third-party and game content remain subject to their respective owners' terms.",
                "Conversion grants no additional permission to modify or redistribute the source mod.",
                "An added modder notice applies only to material its author has authority to license.", "",
                "Included documents"
            };
            lines.Insert(3,"JBM — https://www.nexusmods.com/games/runescapedragonwilds/mods/993");
            if (url.Length>0) lines.Insert(3,"Original mod — "+url);
            if (!docs.Any(d=>!d.Custom)) lines.Add("No source notice was detected. Check the original distribution and author permissions.");
            for (var i=0; i<files.Length; i++) {
                Save(files[i].path,docs[i].Bytes);
                lines.Add($"{files[i].name}  ->  {files[i].path}");
            }
            Save("JBM-CONVERSION.txt", Encoding.UTF8.GetBytes(string.Join("\r\n",lines)+"\r\n"));
        }
        Console.WriteLine(JsonSerializer.Serialize(new {files,fingerprint}));
    }
}
