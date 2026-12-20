using CUE4Parse.Compression;
using CUE4Parse.FileProvider;
using CUE4Parse.MappingsProvider.Usmap;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Versions;
using System.Security.Cryptography;
using System.Text.Json;
using System.Numerics;
using System.Text.RegularExpressions;

internal static class Program
{
    public static string Hash(string file) {
        using var stream = File.OpenRead(file);
        return Convert.ToHexString(SHA256.HashData(stream));
    }
    public static void Require(bool ok, string message) {
        if (!ok) throw new InvalidDataException(message);
    }

    static string[] Discover(string input) {
        var path = Path.GetFullPath(input);
        var stems = Directory.Exists(path)
            ? Directory.GetFiles(path).Where(IsContainer).Select(Stem).Distinct(StringComparer.OrdinalIgnoreCase)
                .Where(x => !Path.GetFileName(x).Equals("global",StringComparison.OrdinalIgnoreCase)).Order().ToArray()
            : IsContainer(path) && File.Exists(path) ? new[]{Stem(path)} : [];
        Require(stems.Length>0, "Drop a .pak, .utoc, .ucas or folder containing a mod.");
        foreach (var stem in stems) {
            foreach (var ext in new[]{".pak",".utoc",".ucas"}) {
                var file = stem+ext;
                Require(File.Exists(file), $"Missing {Path.GetFileName(file)}. Select the complete IoStore trio. Legacy PAK-only input is unsupported.");
                Require(new FileInfo(file).Length>0, $"Empty companion {file}");
            }
            Require(!File.Exists(stem+"_s1.ucas"),"Partitioned IoStore input is unsupported in this proof.");
        }
        return stems;
        static bool IsContainer(string f) => Path.GetExtension(f).ToLowerInvariant() is ".pak" or ".utoc" or ".ucas";
        static string Stem(string f) => Path.ChangeExtension(f,null)!;
    }

    internal static DefaultFileProvider Open(string toc, string map, string? mod=null,bool jbm=false,string? extra=null,bool fighterOnly=false,Action<DefaultFileProvider>? register=null) {
        var provider = new DefaultFileProvider(Path.GetDirectoryName(toc)!,SearchOption.TopDirectoryOnly,
            new VersionContainer(EGame.GAME_UE5_6), StringComparer.OrdinalIgnoreCase);
        provider.MappingsContainer = new FileUsmapTypeMappingsProvider(map);
        // Only register explicit inputs. Never mount a user's entire installed mod directory.
        provider.RegisterVfs(Path.Combine(Path.GetDirectoryName(toc)!,"global.utoc"));
        provider.RegisterVfs(toc);
        if(mod!=null) {
            provider.RegisterVfs(mod+".pak");
            provider.RegisterVfs(mod+".utoc");
        }
        if(jbm) {
            var binaries=toc.Contains("WinGDK")?"WinGDK":"Win64";
            string mods=Path.GetFullPath(Path.Combine(Path.GetDirectoryName(toc)!,"../../Binaries",binaries,"ue4ss/Mods"));
            foreach(string folder in fighterOnly?new[]{"JBM/paks"}:new[]{"JBM/paks","RuneSchema/mods/JBMRBBB/paks"})
                foreach(string companion in Directory.GetFiles(Path.Combine(mods,folder),"*.utoc",SearchOption.AllDirectories))
                    provider.RegisterVfs(companion);
        }
        if(extra!=null)provider.RegisterVfs(extra+".utoc");
        register?.Invoke(provider);
        provider.Mount();
        if(mod!=null) Require(provider.MountedVfs.Any(x=>Path.GetFileName(x.Name).Equals(Path.GetFileName(mod)+".utoc",StringComparison.OrdinalIgnoreCase)),
            "Could not mount selected IoStore. Check encryption, compression and companion files.");
        return provider;
    }

    static bool Portable=>Environment.GetEnvironmentVariable("JAC_PORTABLE")=="1";
    static bool WorkingRoot(string path)=>Portable||"FD".Contains(char.ToUpperInvariant(path[0]));
    static string? Probe(string? explicitPath,params string[] suffixes){
        if(!string.IsNullOrWhiteSpace(explicitPath)&&File.Exists(explicitPath))return explicitPath;
        for(char drive='C';drive<='Z';drive++){
            foreach(var suffix in suffixes){
                var candidate=$"{drive}:\\{suffix}";
                if(File.Exists(candidate))return candidate;
            }
        }
        return null;
    }
    static (string toc,string map) GameFiles(string input,bool gdk) {
        if(Portable&&Environment.GetEnvironmentVariable("JAC_PLATFORMS")=="GamePass")gdk=true;
        string[] steamPaths=[
            @"Program Files (x86)\Steam\steamapps\common\RSDragonwilds\RSDragonwilds\Content\Paks\RSDragonwilds-Windows.utoc",
            @"SteamLibrary\steamapps\common\RSDragonwilds\RSDragonwilds\Content\Paks\RSDragonwilds-Windows.utoc",
            @"Steam\steamapps\common\RSDragonwilds\RSDragonwilds\Content\Paks\RSDragonwilds-Windows.utoc",
            @"Games\SteamLibrary\steamapps\common\RSDragonwilds\RSDragonwilds\Content\Paks\RSDragonwilds-Windows.utoc"
        ];
        string[] xboxPaths=[
            @"XboxGames\RuneScape- Dragonwilds\Content\RSDragonwilds\Content\Paks\RSDragonwilds-WinGDK.utoc"
        ];
        var toc=Portable
            ? (Environment.GetEnvironmentVariable(gdk?"JAC_GAMEPASS_TOC":"JAC_STEAM_TOC")
                ?? Probe(null,gdk?xboxPaths:steamPaths)
                ?? Probe(null,gdk?steamPaths:xboxPaths) ?? "")
            : (Environment.GetEnvironmentVariable("JBM_GAME_TOC")
                ?? Environment.GetEnvironmentVariable(gdk?"JAC_GAMEPASS_TOC":"JAC_STEAM_TOC")
                ?? Probe(null,gdk?xboxPaths:steamPaths)
                ?? Probe(null,gdk?steamPaths:xboxPaths) ?? "");
        Require(!string.IsNullOrWhiteSpace(toc)&&File.Exists(toc)&&File.Exists(Path.Combine(Path.GetDirectoryName(toc)!,"global.utoc")),
            "Missing Dragonwilds installation or global.utoc. Check your game folder or set JAC_STEAM_TOC / JAC_GAMEPASS_TOC.");
        var customMap=Environment.GetEnvironmentVariable("JBM_USMAP");
        var map=!string.IsNullOrWhiteSpace(customMap)?customMap:Path.Combine(input,"Luminance.usmap");
        Require(File.Exists(map),"Missing build mapping (Luminance.usmap). Supply private/Luminance.usmap or set JBM_USMAP.");
        if(string.IsNullOrWhiteSpace(customMap))
            Require(Hash(map)=="847629738B7B35D713E2FAABF3B6A6042D631BF3F23F1E840FF537D1E843A408",
                "Mismatched bundled build mapping. Supply the verified private/Luminance.usmap or set JBM_USMAP.");
        var oodle=Probe(Environment.GetEnvironmentVariable("JBM_OODLE"),
            @"Program Files\Epic Games\UE_5.6\Engine\Binaries\Win64\oo2core_9_win64.dll",
            @"Program Files\Epic Games\UE_5.5\Engine\Binaries\Win64\oo2core_9_win64.dll",
            @"Program Files\Epic Games\UE_5.7\Engine\Binaries\Win64\oo2core_9_win64.dll",
            @"Program Files\Epic Games\UE_5.4\Engine\Binaries\Win64\oo2core_9_win64.dll",
            @"Epic Games\UE_5.6\Engine\Binaries\Win64\oo2core_9_win64.dll");
        Require(oodle!=null&&File.Exists(oodle),"Set JBM_OODLE to a licensed local oo2core_9_win64.dll.");
        OodleHelper.Initialize(oodle);
        return (toc,map);
    }

    static int Main(string[] args) {
        try {
            if(args.Length==4 && args[0]=="--replacement-zip"){
                Require(Guid.TryParseExact(args[2],"N",out _),"Invalid replacement job");
                var job=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../.work/Batch",args[2]));
                ReplacementZip.Pinned(args[1],job,args[3]);
                return 0;
            }
            if(args.Length>0 && args[0]=="--notices"){
                try { Notices.Run(args); return 0; }
                catch(Exception e) { Console.Error.WriteLine(e.Message); return 1; }
            }
            if(args.Length==0) throw new ArgumentException("Usage: JbmArmour <trio member or folder> [--steel] [--gamepass]");
            if(args.Length==3 && args[0]=="--write-steel"){
                var project=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
                Require(WorkingRoot(project)&&Guid.TryParseExact(args[2],"N",out _),"Expected a supported working directory and fresh job ID");
                SteelPackage.Build(project,args[1],Path.Combine(project,".work","Steel",args[2]));
                return 0;
            }
            if(args.Length==2&&args[1]=="--identify-fighter"){
                RigAudit.Identify(args[0]);
                return 0;
            }
            if(args[0]=="--scan-zip" && (args.Length==2 || args.Length==3 && args[2]=="--gamepass")||args[0]=="--auto"&&args.Length==3){
                string? autoJob=null;
                if(args[0]=="--auto"){
                    Require(Guid.TryParseExact(args[2],"N",out _),"Invalid job");
                    autoJob=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../.work/Batch",args[2]));
                }
                var dir=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private"));
                EquipmentSlots? slots=null;
                string? warning=null;
                string game="",mapping="";
                try {
                    (game,mapping)=GameFiles(dir,args.Length==3&&autoJob==null);
                    using var baseGame=Open(game,mapping);
                    slots=new EquipmentSlots(baseGame);
                } catch(Exception e) {
                    warning="Game slot lookup unavailable. "+e.Message;
                }
                TikoBatch.Scan(args[1],slots,warning,game,mapping,autoJob); return 0;
            }
            if(args.Length==3 && args[0]=="--piece-details"){
                var dir=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private"));
                var (game,mapping)=GameFiles(dir,false);
                bool steel=args[2]=="Steel";
                if(!steel&&Path.GetExtension(args[1]).Equals(".zip",StringComparison.OrdinalIgnoreCase)){
                    RigAudit.Identify(args[1],true);
                    using var zip=System.IO.Compression.ZipFile.OpenRead(args[1]);
                    var containers=new MeshReport.Containers();
                    foreach(var entry in zip.Entries)containers.Visit(entry.FullName,entry.Length,entry.Open);
                    using var pinned=Open(game,mapping,register:p=>Require(containers.Register(p,"TikoOSRS_FighterTorso"),"Unexpected Fighter input"));
                    MeshReport.Single(pinned,args[1],false);
                }else{
                    string stem=Discover(args[1]).Single();
                    if(!steel)Fighter.Pin(stem);
                    else Proof.Pin(stem);
                    using var provider=Open(game,mapping,stem);
                    MeshReport.Single(provider,args[1],steel);
                }
                return 0;
            }
            if(args.Length==1&&args[0]=="--capture-motion"){
                var project=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
                var folder=Path.Combine(project,"private");
                var (game,mapping)=GameFiles(folder,false);
                using var p=Open(game,mapping,null,true,null,true);
                ArmourMotion.Capture(p,folder);
                return 0;
            }
            if(args.Length==2&&args[0]=="--index-armour"){
                var project=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
                var (game,mapping)=GameFiles(Path.Combine(project,"private"),false);
                using var armour=Open(game,mapping,null,true,null,true);
                ArmourIndex.Build(armour,args[1]);
                return 0;
            }
            if(args.Length==2&&args[0]=="--preview-bodies"){
                var dir=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private"));
                var (game,mapping)=GameFiles(dir,false);
                Preview3D.ExportBodies(game,mapping,dir,args[1]);
                return 0;
            }
            if(args.Length==6&&args[0]=="--preview-armor"){
                var dir=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../../private"));
                var (game,mapping)=GameFiles(dir,false);
                Preview3D.ExportArmor(game,mapping,dir,args[1],args[2],char.ToUpperInvariant(args[3][0]),args[4],args[5]);
                return 0;
            }
            var stems=Discover(args[0]);
            bool audit=args.Length>=3 && args[1]=="--audit-steel";
            bool fighter=args.Length>=3 && args[1] is "--fighter" or "--audit-fighter";
            bool standalone=args.Contains("--standalone");
            bool materials=args.Length>=2 && args[1]=="--check-fighter-materials";
            if(!args.Contains("--swap")&&!args.Contains("--batch")&&!audit&&!fighter&&!materials&&!args.Contains("--capture-fighter-weights"))Require(args.Skip(1).All(a=>a is "--steel" or "--gamepass"),"Unknown option.");
            bool proof=args.Contains("--steel"), gdk=args.Contains("--gamepass");
            var root=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
            Require(WorkingRoot(root),"Use a development checkout on F: or D:.");
            var tmp=Directory.CreateDirectory(Path.Combine(root,".work","tmp")).FullName;
            foreach(var key in new[]{"TEMP","TMP","TMPDIR"})Environment.SetEnvironmentVariable(key,tmp);
            var input=Path.Combine(root,"private");
            var (toc,map)=GameFiles(input,gdk);
            if(args.Contains("--capture-fighter-weights")){
                using var loaded=Open(toc,map,null,true,null,true);
                FighterRig.Capture(loaded,input);
                return 0;
            }
            if(materials){
                if(standalone){
                    Require(args.Skip(2).All(a=>a is "--standalone" or "--gamepass" or "--with-jbm"),"Standalone checks take no original mod.");
                    using var standaloneMod=Open(toc,map,stems.Single(),args.Contains("--with-jbm"),null,true);
                    FighterMaterials.Check(standaloneMod,true);
                    return 0;
                }
                Require(args.Length>=3 && args.Skip(3).All(a=>a is "--gamepass" or "--with-jbm"),"Expected the original Fighter Torso trio.");
                var original=Discover(args[2]).Single();
                Fighter.Pin(original);
                using var pair=Open(toc,map,original,args.Contains("--with-jbm"),stems.Single(),true);
                FighterMaterials.Check(pair);
                return 0;
            }
            if(args.Length>=4 && args[1]=="--swap"){
                var stem=stems.Single();
                string name=Path.GetFileName(stem);
                Require(Guid.TryParseExact(args[2],"N",out _)&&Regex.IsMatch(name,"^TikoOSRS_(Ahrims|Bandos|DragonArmour|MetalArmour|FighterTorso|HelmOfNeitiznot|SlayerHelmet)$"),"Invalid swap job");
                string code=name[9..],work=Path.Combine(root,".work","Batch",args[2],code);
                using var source=Open(toc,map,stem);
                using var donor=Open(toc,map,stem,false,Discover(args[3]).Single(),true);
                using var result=args.Length>=5?Open(toc,map,Discover(args[4]).Single(),args.Contains("--with-jbm"),null,true):null;
                MeshSwap.Run(work,code,source,donor,result,result==null?null:args[4]);
                return 0;
            }
            using var stock=Open(toc,map);
            var body=stock.LoadPackageObject<USkeletalMesh>("RSDragonwilds/Content/Art/Skeleton/Player/Body/F_MED_Body_A_01/SK_F_MED_Body_A_01");
            Require(body.ReferenceSkeleton.FinalRefBoneInfo.Length==69 && body.LODModels![0].NumVertices==25636
                && body.Skeleton!=null && body.SkeletalMaterials.Length>0,"Stock skeletal mesh schema probe failed.");
            if(args.Length>=3 && args[1]=="--batch"){
                Require(Guid.TryParseExact(args[2],"N",out _),"Invalid batch job");
                var batchRoot=Path.Combine(root,".work","Batch",args[2]);
                var stem=stems.Single();
                using var source=Open(toc,map,stem);
                using var result=args.Length>=4?Open(toc,map,stem,args.Contains("--with-jbm"),Discover(args[3]).Single(),true):null;
                TikoBatch.Run(new EquipmentSlots(stock),source,result,body,input,batchRoot,stem,(gdk?"GamePass":"Steam")+(args.Contains("--with-jbm")?"-JBM":""));
                return 0;
            }
            if(fighter){
                Require(Guid.TryParseExact(args[2],"N",out _),"Expected Fighter job ID");
                var job=Path.Combine(root,".work","Fighter",args[2]);
                bool check=args[1]=="--audit-fighter";
                bool jbm=args.Contains("--with-jbm");
                var stem=stems.Single();
                Fighter.Pin(stem);
                Require(args.Skip(3).All(a=>a is "--standalone" or "--gamepass" or "--with-jbm"),"Unknown Fighter option");
                var module=standalone?"JACFighterStandalone":"JACFighter";
                var candidate=Path.Combine(job,"stage",module,"paks",module,module+"_P");
                if(check)Discover(candidate+".utoc");
                // Isolate comparison data from the runtime mount. An original dependency cannot
                // silently rescue a broken standalone material or mask during validation.
                using var source=Open(toc,map,stem);
                using var runtime=check?Open(toc,map,candidate,jbm,standalone?null:stem,true):null;
                Fighter.Run(body,source,runtime,input,job,standalone,(gdk?"GamePass":"Steam")+(jbm?"-JBM":""));
                return 0;
            }
            if(audit){
                bool jbm=args.Contains("--with-jbm");
                using var candidate=Open(toc,map,stems.Single(),jbm);
                SteelAudit.Verify(candidate,stems.Single(),args[2],(gdk?"GamePass":"Steam")+(jbm?"-JBM":""));
                return 0;
            }
            var outDir=Path.Combine(root,".work",gdk?"GamePass":"Steam",Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(outDir);
            Console.WriteLine(outDir);
            Console.WriteLine(proof?"Checking the original female RBBB Steel chest...":"Scanning armour candidates...");
            var equipment=new EquipmentSlots(stock);
            var matches=0;
            var rows=new List<object>();
            var errors=new List<string>();
            foreach (var stem in stems) {
                using var p=Open(toc,map,stem);
                var vfs=p.MountedVfs.Single(v=>Path.GetFileName(v.Name).Equals(Path.GetFileName(stem)+".utoc",StringComparison.OrdinalIgnoreCase));
                var keys=vfs.Files.Keys.Where(k=>equipment.Mesh(k) is "Torso" or "Legs" || Regex.IsMatch(k, @"/Armou?r/(?:[^/]+/)+SK_[^/]+\.uasset$", RegexOptions.IgnoreCase)).Order();
                foreach(var key in keys) {
                    var name=Path.GetFileNameWithoutExtension(key);
                    string? slot=equipment.Mesh(key);
                    if(slot is "Head" or "Cape" or "Conflict" or "Other")continue;
                    if((slot==null && !Regex.IsMatch(name,@"_(BODY|LEGS|PANTS|TOP|LOWERHALF|UPPERHALF)(_|$)",RegexOptions.IgnoreCase)) ||
                        Regex.IsMatch(name,@"(nude|naked|bare|head|face|hair|feet|skin|bodybase)",RegexOptions.IgnoreCase)) continue;
                    try {
                        Require(p.Files[key]==vfs.Files[key],"Package shadowed by another container.");
                        var mesh=p.LoadPackage(key[..^7]).GetExports().OfType<USkeletalMesh>().SingleOrDefault();
                        if(mesh==null) continue;
                        Require(mesh.LODModels is {Length:>0},"Missing cooked LODs.");
                        var slots=mesh.SkeletalMaterials.Select(m=>new { name=m.MaterialSlotName.Text, path=m.MaterialInterface?.ResolvedObject?.GetPathName() }).ToArray();
                        bool cloth=mesh.LODModels!.Any(l=>l.Sections.Any(s=>s.CorrespondClothAssetIndex>=0));
                        bool mixed=slots.Any(s=>Regex.IsMatch(s.name,@"skin|nude|bare|foot|feet|body|head",RegexOptions.IgnoreCase));
                        bool steel=key.EndsWith("/Armour/F_RB3/SteelArmour_01/SK_F_MED_BODY_SteelArmour_01.uasset",StringComparison.OrdinalIgnoreCase);
                        var sections=mesh.LODModels!.Select(l=>new {l.NumVertices,triangles=l.Indices!.Length/3,
                            sections=l.Sections.Select(s=>new {s.MaterialIndex,s.NumTriangles,s.NumVertices,s.MaxBoneInfluences}).ToArray()}).ToArray();
                        rows.Add(new {container=Path.GetFileName(stem),key,slot,slotSource=slot==null?"Name hint":"Game mesh reference",slots,sections,cloth,mixed,
                            bones=mesh.ReferenceSkeleton.FinalRefBoneInfo.Length, skeleton=mesh.Skeleton?.ResolvedObject?.GetPathName(),
                            status=cloth?"unsupported cloth":mixed?"review embedded skin":steel?"Steel candidate":"inventory only"});
                        if(steel && proof) {
                            Require(!mixed && !cloth && slots.Length==7 && slots.All(s=>!string.IsNullOrWhiteSpace(s.path)) &&
                                sections.Length==1 && sections[0].NumVertices==83215,"Unexpected Steel chest revision or missing materials.");
                            Require(++matches==1,"Multiple Steel chest candidates. Select one trio.");
                            Console.WriteLine($"Steel {key} {sections[0].triangles} triangles");
                            Proof.Run(mesh,body,input,outDir,stem);
                            File.WriteAllText(Path.Combine(outDir,"source-mesh.json"),JsonSerializer.Serialize(MeshReport.Describe(mesh)));
                            File.WriteAllText(Path.Combine(outDir,"notice-source.txt"),Path.GetFullPath(args[0]));
                        }
                    } catch(Exception e) { errors.Add(key+" — "+e.Message); }
                }
            }
            File.WriteAllText(Path.Combine(outDir,"inventory.json"),JsonSerializer.Serialize(new {toc,gameSha256=Hash(toc),mappingSha256=Hash(map),rows,errors},new JsonSerializerOptions{WriteIndented=true}));
            Console.WriteLine($"{rows.Count} armour candidates, {errors.Count} rejected packages");
            Require(errors.Count==0,string.Join("\n",errors.Take(3)));
            Require(rows.Count>0,"No supported skeletal armour candidates in this container.");
            Require(!proof||matches==1,"Original female RBBB Steel Armour chest not found.");
            return 0;
        } catch(Exception e) {
            if(args.Length>0&&args[0]=="--auto")Console.Error.WriteLine("JAC_ERROR="+e.Message);
            Console.Error.WriteLine(e); return 1;
        }
    }
}
