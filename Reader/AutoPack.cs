using System.Diagnostics;
using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using static Program;

// Input and output archive names stay inside ZipArchive. Local intermediate
// paths use only generated job numbers and validated hexadecimal chunk IDs.
static class AutoPack {
    static string Env(string name)=>Environment.GetEnvironmentVariable("JAC_"+name)??"";
    static string[] Ids(string key)=>JsonSerializer.Deserialize<string[]>(Env(key))!;
    static string Digest(Stream s)=>Convert.ToHexString(SHA256.HashData(s));
    static string Norm(string name)=>name.Replace('\\','/');
    static readonly StringComparer CI=StringComparer.OrdinalIgnoreCase;
    static string Tool(string exe,params string[] args){
        var info=new ProcessStartInfo(exe){UseShellExecute=false,CreateNoWindow=true,RedirectStandardOutput=true,RedirectStandardError=true};
        foreach(var a in args)info.ArgumentList.Add(a);
        using var proc=Process.Start(info)!;
        var errors=proc.StandardError.ReadToEndAsync();
        string result=proc.StandardOutput.ReadToEnd();
        proc.WaitForExit();
        Require(proc.ExitCode==0,"IoStore "+args[0]+" failed. "+errors.Result.Split('\n')[0]);
        return result;
    }
    static Dictionary<string,(string hash,string kind,string path)> Chunks(string exe,string toc){
        var rows=new Dictionary<string,(string,string,string)>();
        foreach(var line in Tool(exe,"list","--all","--hash","--path",toc).Split('\n',StringSplitOptions.RemoveEmptyEntries)){
            var m=Regex.Match(line.TrimEnd(),@"^\S+\s+([0-9a-f]{24})\s+([0-9a-f]{64})\s+(\S+)\s+(.+)$");
            Require(m.Success,"Unexpected IoStore inventory");
            rows.Add(m.Groups[1].Value,(m.Groups[2].Value,m.Groups[3].Value,m.Groups[4].Value));
        }
        Require(rows.Count>0,"Empty IoStore inventory");
        return rows;
    }
    static void Progress(int percent,string text)=>Console.WriteLine($"JAC_PROGRESS={percent}|{text}");
    public static void Run(string job,string game,string mapping,string source,ZipArchive? archive,TrioIndex index,string sourceDigest){
        string root=Path.GetFullPath(Path.Combine(AppContext.BaseDirectory,"../../../.."));
        string input=Path.Combine(root,"private"),exe=Path.Combine(root,"Tools/retoc/retoc.exe");
        Require(Hash(exe)=="A145F3557EC60B163ED1B78B2F380232D2753FA30350C8013C98E171DB3AE7E7","retoc version mismatch");
        Require(!Directory.Exists(job)&&Env("MODE")=="MeshOnly"&&Env("BODY")=="Vanilla","Automatic fitting requires a new Vanilla standalone job.");
        var sha=sourceDigest;
        Require(string.IsNullOrEmpty(Env("SOURCE_HASH"))||sha==Env("SOURCE_HASH"),"Source changed. Scan again.");
        var ids=Ids("SELECTION");var rigid=Ids("RIGID");
        Require(ids.Length>0&&ids.Distinct().Count()==ids.Length&&ids.All(index.Plans.ContainsKey)&&rigid.Distinct().Count()==rigid.Length&&
            rigid.All(id=>ids.Contains(id)&&index.Plans[id][0].Slot!="Head"),"Invalid automatic selection.");
        var hidden=Env("HIDE_HAIR")==""?Array.Empty<string>():Ids("HIDE_HAIR");
        Require(hidden.Distinct().Count()==hidden.Length&&hidden.All(id=>ids.Contains(id)&&index.Plans[id].All(p=>p.Slot=="Head")),"Invalid hide hair selection");
        var hair=new Dictionary<AutoFit.Piece,bool>();
        var motion=new Dictionary<AutoFit.Piece,bool>();
        foreach(string id in ids)foreach(var part in index.Plans[id]){
            Require(hair.TryAdd(part,hidden.Contains(id))||hair[part]==hidden.Contains(id),"Conflicting hair settings on shared mesh");
            bool enabled=part.Slot!="Head"&&!rigid.Contains(id);
            Require(motion.TryAdd(part,enabled)||motion[part]==enabled,"Conflicting shared jiggle settings");
        }
        Require(!index.Plans.Any(p=>!ids.Contains(p.Key)&&p.Value.Any(motion.ContainsKey)),"Select all items sharing one mesh.");
        var entries=archive!=null?ReplacementZip.Index(archive):new Dictionary<string,ZipArchiveEntry>(CI);
        var docs=Directory.CreateDirectory(Path.Combine(job,"stage","AutoFit")).FullName;
        Notices.Run(["--notices",source,Env("LICENSE") is {Length:>0} license?license:"-",docs,"Standalone",Env("NOTICE_HASH")]);
        File.Copy(Path.Combine(root,"license-jonesing4space.txt"),Path.Combine(docs,"license-jonesing4space.txt"));
        var writes=new Dictionary<string,string>(CI);
        var reports=new List<object>();
        var fitOverrides=FitOverrides.Load();
        using var stock=Open(game,mapping);
        var body=stock.LoadPackageObject<USkeletalMesh>("RSDragonwilds/Content/Art/Skeleton/Player/Body/F_MED_Body_A_01/SK_F_MED_Body_A_01");
        var fitter=new AutoFit.Fit(input,body);
        int n=0;
        var looseOutDir=archive==null?Directory.CreateDirectory(Path.Combine(job,"PakTrio")).FullName:null;
        foreach(var group in motion.Keys.GroupBy(p=>p.Stem)){
            string stem=group.Key;
            var work=Directory.CreateDirectory(Path.Combine(job,"set"+n)).FullName;
            var original=Path.Combine(work,"Source_P");
            var donor=Path.Combine(work,"Donor_P");
            var result=Path.Combine(work,"Output_P");
            var raw=Path.Combine(work,"raw");
            var tree=Path.Combine(work,"tree");
            if(archive!=null){
                Require(!entries.ContainsKey(stem+"_s1.ucas")&&!entries.ContainsKey(stem+".sig"),"Signed or partitioned sets are unsupported.");
                foreach(var ext in new[]{".pak",".utoc",".ucas"}){
                    var entry=entries[stem+ext];
                    Require(entry.Length<=1024L*1024*1024,"Oversized companion");
                    entry.ExtractToFile(original+ext);
                    using var stream=entry.Open();
                    Require(Digest(stream)==Hash(original+ext),"Source companion changed");
                }
            }else{
                Require(index.TryCopyTrio(stem,original),"Could not read source pak trio: "+stem);
            }
            var before=Chunks(exe,original+".utoc");
            using var src=Open(game,mapping,original);
            var fits=new Dictionary<AutoFit.Piece,AutoFit.Fit.Result>();
            foreach(var part in group){
                Progress(10+75*n/motion.Count,"Fitting armour "+(n+1)+" of "+motion.Count);
                fits[part]=fitter.Write(tree,src,part,motion[part],n++);
            }
            Tool(exe,"to-zen","--version","UE5_6",tree,donor+".utoc");
            Tool(exe,"unpack-raw",original+".utoc",raw);
            using var generated=Open(game,mapping,original,false,donor);
            var targets=new Dictionary<string,AutoFit.Piece>();
            foreach(var (part,fit) in fits){
                string key=AutoFit.Key(part.Path)+".uasset";
                var chunk=before.Single(x=>x.Value.path=="../../../"+key&&x.Value.kind=="ExportBundleData").Key;
                Require(Regex.IsMatch(chunk,"^[a-f0-9]{16}00000001$"),"Unsupported mesh chunk type");
                targets.Add(chunk,part);
                var file=Path.Combine(raw,"chunks",chunk);
                var bytes=src.Files[key].Read();
                Require(bytes.SequenceEqual(File.ReadAllBytes(file)),"Container does not own source mesh");
                var template=generated.Files[AutoFit.Key(fit.Donor)+".uasset"].Read();
                File.WriteAllBytes(file,MeshSwap.PatchZen(bytes,template,fit.MorphPayloads,fit.NewSkelMesh,Path.GetFileName(part.Path),part.Path));
            }
            Tool(exe,"pack-raw",raw,result+".utoc");
            // retoc derives the ID from the temporary basename. The retained
            // container-header chunk is keyed by the source ID, even in a renamed ZIP.
            var a=File.ReadAllBytes(original+".utoc");
            var b=File.ReadAllBytes(result+".utoc");
            Require(a[16]==8&&b[16]==8&&BitConverter.ToInt32(a,20)==144&&BitConverter.ToInt32(b,20)==144
                &&BitConverter.ToInt32(a,52)==1&&(a[80]&6)==0,"Unsupported, encrypted or signed IoStore header");
            a.AsSpan(56,8).CopyTo(b.AsSpan(56));
            File.WriteAllBytes(result+".utoc",b);
            Tool(exe,"verify",result+".utoc");
            File.Copy(original+".pak",result+".pak");
            var after=Chunks(exe,result+".utoc");
            Require(before.Count==after.Count&&before.All(x=>after.TryGetValue(x.Key,out var a)&&a.kind==x.Value.kind&&a.path==x.Value.path&&
                (a.hash!=x.Value.hash)==targets.ContainsKey(x.Key)),"A non-selected IoStore chunk or path changed.");
            using var check=Open(game,mapping,result);
            var policies=new List<MaterialFit.Policy>();
            foreach(var (chunk,part) in targets){
                var dyeOv=fitOverrides.TryGet(part.Path,out var me)?me.dyes:null;
                var policy=MaterialFit.Analyze(src.LoadPackageObject<USkeletalMesh>(AutoFit.Key(part.Path)),hair[part],part.Slot,dyeOv);
                policies.Add(policy);
                reports.Add(AutoFit.Verify(src,check,part,fits[part],policy,File.ReadAllBytes(Path.Combine(raw,"chunks",chunk))));
            }
            if(MaterialFit.Write(result+".jbmfit",result+".utoc",policies)){
                if(archive!=null)Require(!entries.ContainsKey(stem+".jbmfit"),"Already contains JBM material rules. Use the original ZIP.");
                writes.Add(stem+".jbmfit",result+".jbmfit");
            }
            writes.Add(stem+".utoc",result+".utoc");
            writes.Add(stem+".ucas",result+".ucas");
            if(archive==null){
                writes.Add(stem+".pak",result+".pak");
                string stemLeaf=Path.GetFileName(stem);
                foreach(var ext in new[]{".pak",".utoc",".ucas",".jbmfit"})
                    if(File.Exists(result+ext))File.Copy(result+ext,Path.Combine(looseOutDir!,stemLeaf+ext),true);
            }
            string prefix=TrioIndex.PackageRoot(stem);
            var marker=entries.Keys.Where(k=>k.EndsWith("/mod.json",StringComparison.OrdinalIgnoreCase)&&prefix.StartsWith(k[..^8],StringComparison.OrdinalIgnoreCase)).OrderByDescending(k=>k.Length).FirstOrDefault();
            if(!stem.Contains("/paks/",StringComparison.OrdinalIgnoreCase)){
                if(marker!=null)prefix=marker[..^8];
                else if(entries.ContainsKey("mod.json"))prefix="";
            }
            foreach(string file in Directory.EnumerateFiles(docs,"*",SearchOption.AllDirectories)){
                string name=prefix+Norm(Path.GetRelativePath(docs,file));
                if(entries.TryGetValue(name,out var existing)){
                    using var s=existing.Open();
                    Require(Digest(s)==Hash(file),"Existing notice conflicts with conversion. Use the original ZIP.");
                }
                writes.TryAdd(name,file);
            }
        }
        Progress(90,"Verifying all original modules, recipes and scripts");
        string output;
        Dictionary<string,string> hashes;
        if(archive!=null){
            (output,hashes)=ReplacementZip.Write(job,source,sha,entries,writes);
        }else{
            string stemName=Regex.Replace(Path.GetFileNameWithoutExtension(source),@"[^\p{L}\p{Nd}._ -]+","-").Trim(' ','.');
            if(string.IsNullOrEmpty(stemName))stemName="Armour";
            output=Path.Combine(job,stemName+"-JBM.zip");
            hashes=new Dictionary<string,string>(CI);
            var partial=output+".partial";
            using(var z=ZipFile.Open(partial,ZipArchiveMode.Create)){
                foreach(var (name,file) in writes){
                    z.CreateEntryFromFile(file,name,CompressionLevel.Fastest);
                    hashes[name]=Hash(file);
                }
            }
            File.WriteAllText(Path.Combine(job,"replacement.json"),JsonSerializer.Serialize(new{sourceFiles=writes.Count,outputFiles=hashes.Count,convertedTrios=motion.Keys.Select(p=>p.Stem).Distinct().Count(),files=hashes}));
        }
        File.WriteAllText(Path.Combine(job,"comparison.json"),JsonSerializer.Serialize(reports));
        File.WriteAllText(Path.Combine(job,"manifest.json"),JsonSerializer.Serialize(new {FullReplacement=true,SourceZipSHA256=sha,ZipSHA256=Hash(output+".partial"),SelectedIds=ids,
            HideHairIds=hidden,JiggleByItem=ids.ToDictionary(id=>id,id=>motion[index.Plans[id][0]]),Meshes=motion.Count,files=hashes}));
        File.Move(output+".partial",output);
    }
}
