using System.IO.Compression;
using System.Security.Cryptography;
using System.Text.RegularExpressions;
using CUE4Parse.UE4.Readers;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Objects.Core.i18N;
using CUE4Parse.UE4.Objects.UObject;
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
        public Stream OpenStream(string ext){
            var part=Parts[ext];
            var input=part.Open();
            if(input.CanSeek)return input;
            if(part.Size<=128L*1024*1024){
                using(input){
                    var b=new byte[checked((int)part.Size)];
                    input.ReadExactly(b);
                    Require(input.ReadByte()==-1,"Companion size mismatch");
                    return new MemoryStream(b,false);
                }
            }
            var temp=Path.Combine(Path.GetTempPath(),"jac-ucas-"+Guid.NewGuid().ToString("N")+ext);
            var fs=new FileStream(temp,FileMode.CreateNew,FileAccess.ReadWrite,FileShare.None,131072,FileOptions.DeleteOnClose);
            try{
                using(input){input.CopyTo(fs);}
                Require(fs.Length==part.Size,"Companion size mismatch");
                fs.Position=0;
                return fs;
            }catch{fs.Dispose();throw;}
        }
    }
    readonly Dictionary<string,Set> groups=new(StringComparer.OrdinalIgnoreCase);
    // Read only literal item data, never evaluate or load mod scripts.
    readonly Dictionary<(string item,string persistent),HashSet<(string slot,string suffix)>> bindings=new();
    int scriptBudget=4*1024*1024;
    void ReadBindings(long length,Func<Stream> open){
        if(length<=0||length>scriptBudget||length>1024*1024)return;
        scriptBudget-=(int)length;
        using var input=open();
        var bytes=new byte[(int)length];
        input.ReadExactly(bytes);
        foreach(string line in System.Text.Encoding.UTF8.GetString(bytes).Split('\n')){
            if(line.Length>4096||!line.TrimStart().StartsWith('{')||!line.Contains('}'))continue;
            var values=new Dictionary<string,string>();
            foreach(Match m in Regex.Matches(line[..line.IndexOf('}')],"""(?:[{,]\s*)(internal|id|slot|owned)\s*=\s*['"]([A-Za-z0-9_-]+)['"]""",RegexOptions.NonBacktracking))
                values[m.Groups[1].Value]=m.Groups[2].Value;
            if(values.Count!=4)continue;
            var key=(values["internal"],values["id"]);
            if(!bindings.TryGetValue(key,out var refs))bindings[key]=refs=new();
            refs.Add((values["slot"]=="Body"?"Torso":values["slot"],values["owned"]));
        }
    }
    public static string PackageRoot(string stem){
        int marker=stem.LastIndexOf("/paks/",StringComparison.OrdinalIgnoreCase);
        return marker>=0?stem[..(marker+1)]:stem[..(stem.LastIndexOf('/')+1)];
    }
    void Reconcile(TikoBatch.Item[] definitions,List<TikoBatch.Item> rows,List<(string id,AutoFit.Piece[] parts)> found){
        var singles=found.Where(f=>f.parts.Length==1&&f.id.StartsWith("mesh-")).ToArray();
        var merged=new HashSet<string>();
        foreach(var item in definitions){
            if(item.female!=""||item.male!=""||item.slotSource is not ("Game item" or "Item slot")||
                !bindings.TryGetValue((item.Internal,item.Persistent),out var refs)||refs.Count!=1)continue;
            var (slot,suffix)=refs.Single();
            if(slot!=item.slot)continue;
            var matches=singles.Where(f=>{
                var part=f.parts[0];
                return part.Slot==slot&&Path.GetFileName(PackageRoot(part.Stem).TrimEnd('/'))==item.module
                    &&part.Path.EndsWith("_"+suffix,StringComparison.Ordinal);
            }).OrderBy(f=>f.parts[0].Sex).ToArray();
            if(matches.Length!=2)continue;
            var a=matches[0];var b=matches[1];
            var first=a.parts[0];var second=b.parts[0];
            if(first.Sex!='F'||second.Sex!='M'||first.Stem!=second.Stem)continue;
            int index=rows.IndexOf(item);
            if(index<0)continue;
            rows[index]=item with {female=a.id,male=b.id,slotSource="Item and script binding"};
            if(Reasons.TryGetValue(a.id,out var why)||Reasons.TryGetValue(b.id,out why))Reasons[item.id]=why;
            found.Add((item.id,[first,second]));
            merged.Add(a.id);merged.Add(b.id);
        }
        rows.RemoveAll(r=>merged.Contains(r.id));
        found.RemoveAll(f=>merged.Contains(f.id));
    }
    public void Visit(string name,long length,Func<Stream> open){
        if(name.EndsWith(".lua",StringComparison.OrdinalIgnoreCase)){ReadBindings(length,open);return;}
        string ext=Path.GetExtension(name);
        if(!Extensions.Contains(ext,StringComparer.OrdinalIgnoreCase))return;
        if(name.Length>1024||name.Contains(':')||name.Split('/').Any(s=>s is "" or "." or ".."))return;
        string key=name[..^ext.Length];
        if(key.Length==0||key.EndsWith('/'))return;
        if(!groups.TryGetValue(key,out var set))groups.Add(key,set=new(key));
        if(!set.Parts.TryAdd(ext,new(length,open)))set.Duplicate=true;
    }
    public bool TryCopyTrio(string stemKey,string destPrefix){
        if(!groups.TryGetValue(stemKey,out var set)||set.Status!="Complete")return false;
        foreach(var ext in Extensions){
            using var src=set.OpenStream(ext);
            using var dst=File.Create(destPrefix+ext);
            src.CopyTo(dst);
        }
        return true;
    }
    static string PairKey(string path){
        string s=path.Replace('\\','/');
        s=Regex.Replace(s,@"(?:^|(?<=[/_]))SK_[FM]_MED_", "SK_X_MED_", RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"(?:^|(?<=[/_]))[FM]_MED_", "X_MED_", RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"(?:^|(?<=[/_]))(Female|Femme|Male)(?=[/_0-9]|$)", "X", RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"(?:^|(?<=[/_]))([FM])(?=[/_0-9]|$)", "X", RegexOptions.IgnoreCase);
        return s.ToLowerInvariant();
    }
    static string CleanMeshDisplayName(string raw){
        string s=Regex.Replace(raw,@"^SK_[FM]_MED_(BODY|LEGS|HEAD|UPPERHALF|LOWERHALF)_","",RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"^SK_[FM]_MED_","",RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"^SK_[FM]_","",RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"^SK_","",RegexOptions.IgnoreCase);
        s=Regex.Replace(s,@"_(Female|Male|F|M)(?=_|$)","",RegexOptions.IgnoreCase);
        s=s.Replace('_',' ').Trim();
        return string.IsNullOrWhiteSpace(s)?raw:s;
    }
    void PairLooseMeshes(List<TikoBatch.Item> rows,List<(string id,AutoFit.Piece[] parts)> found,Dictionary<string,object> details){
        var singles=found.Where(f=>f.parts.Length==1&&f.id.StartsWith("mesh-")).ToArray();
        if(singles.Length<2)return;
        var grouped=singles.GroupBy(s=>(s.parts[0].Stem.ToLowerInvariant(),s.parts[0].Slot,PairKey(s.parts[0].Path)));
        var merged=new HashSet<string>();
        foreach(var g in grouped){
            var fem=g.Where(x=>x.parts[0].Sex=='F').ToArray();
            var mal=g.Where(x=>x.parts[0].Sex=='M').ToArray();
            if(fem.Length!=1||mal.Length!=1)continue;
            var a=fem[0];var b=mal[0];
            var fPart=a.parts[0];var mPart=b.parts[0];
            var fRow=rows.FirstOrDefault(r=>r.id==a.id);
            if(fRow==null)continue;
            string pairId="pair-"+Convert.ToHexString(SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(fPart.Stem+"|"+fPart.Path+"|"+mPart.Path)))[..24];
            if(details.TryGetValue(a.id,out var df))details[fPart.Path]=df;
            if(details.TryGetValue(b.id,out var dm))details[mPart.Path]=dm;
            string label=CleanMeshDisplayName(fRow.name);
            int idx=rows.IndexOf(fRow);
            if(idx>=0){
                rows[idx]=new(fRow.module,pairId,label,fPart.Slot,"Matched F/M pair","",fPart.Path,mPart.Path,false);
                if(Reasons.TryGetValue(a.id,out var wf))Reasons[pairId]=wf;
                else if(Reasons.TryGetValue(b.id,out var wm))Reasons[pairId]=wm;
                found.Add((pairId,[fPart,mPart]));
                merged.Add(a.id);merged.Add(b.id);
            }
        }
        if(merged.Count>0){
            rows.RemoveAll(r=>merged.Contains(r.id));
            found.RemoveAll(f=>merged.Contains(f.id));
        }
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

    public readonly Dictionary<string,AutoFit.Piece[]> Plans=new(StringComparer.Ordinal);
    public readonly Dictionary<string,string> Reasons=new(StringComparer.Ordinal);
    public bool HasExtra(ISet<string> modules)=>groups.Values.Any(g=>g.Status=="Complete"&&!modules.Contains(Path.GetFileName(g.Key)));
    public string? Shared(string id){
        if(!Plans.TryGetValue(id,out var plan))return null;
        return Plans.Values.Count(p=>p.SequenceEqual(plan))>1?plan[0].Path:null;
    }
    public void Inspect(string game,string mapping,EquipmentSlots slots,List<TikoBatch.Item> rows,Dictionary<string,object> details,bool automatic){
        long budget=2L*1024*1024*1024;
        int opened=0;
        var definitions=rows.ToArray();
        var found=new List<(string id,AutoFit.Piece[] parts)>();
        foreach(var set in groups.Values){
            string module=Path.GetFileName(set.Key);
            if(set.Status!="Complete")continue;
            if(set.Parts.Values.Any(p=>p.Size>1024L*1024*1024)||set.Parts.Values.Sum(p=>p.Size)>budget||opened>=32){
                set.Inspection="Mesh preview limit reached";continue;
            }
            ++opened;budget-=set.Parts.Values.Sum(p=>p.Size);
            try{
                using var cas=set.OpenStream(".ucas");
                using var p=Open(game,mapping,register:provider=>provider.RegisterVfs(
                    new FByteArchive("Inspection_P.utoc",set.Read(".utoc"),provider.Versions),cas,null));
                var mounted=p.MountedVfs.Single(v=>Path.GetFileName(v.Name)=="Inspection_P.utoc");
                bool Owned(string key)=>mounted.Files.TryGetValue(key,out var file)&&p.Files[key]==file;
                var linked=new Dictionary<string,string>();
                foreach(var link in definitions.SelectMany(r=>new[]{r.female,r.male}).Distinct()){
                    if(!Regex.IsMatch(link,@"^/Game/[A-Za-z0-9_/]{1,220}(\.[A-Za-z0-9_]+)?$"))continue;
                    string data=AutoFit.Key(link.Split('.')[0]);
                    if(!Owned(data+".uasset"))continue;
                    try{linked[link]=EquipmentSlots.SoftLink(p.LoadPackage(data).GetExports().Single(),"SoftSkeletalMesh");}
                    catch(Exception){continue;}
                }
                var parts=new Dictionary<string,AutoFit.Piece>();
                var issues=new Dictionary<string,string>();
                var targets=linked.Values.ToHashSet();
                foreach(string key in mounted.Files.Keys.Where(k=>k.EndsWith(".uasset")&&k.StartsWith("RSDragonwilds/Content/")).Take(8192)){
                    if(rows.Count>=3000||parts.Count>=256){set.Inspection="Wearable limit reached";break;}
                    string name=Path.GetFileNameWithoutExtension(key);
                    string path="/Game/"+key["RSDragonwilds/Content/".Length..^7];
                    string? stock=slots.Mesh(key);
                    if(!Owned(key)||stock is "Conflict" or "Other" or "Cape")continue;
                    if(Regex.IsMatch(name,@"(Nude|Naked|BodyBase|Bare|Skin|Hair|Face|PlayerBody)",RegexOptions.IgnoreCase))continue;
                    try{
                        // Unknown filenames can still identify as the UE 5.6 inline layout.
                        if(!targets.Contains(path)&&stock==null&&!name.StartsWith("SK_")){
                            var bytes=p.Files[key].Read();
                            if(bytes.Length<144)continue;
                            int offset=BitConverter.ToInt32(bytes,4),map=BitConverter.ToInt32(bytes,32),end=BitConverter.ToInt32(bytes,36);
                            if(end>map&&(end-map)%72==0&&end<=bytes.Length)offset+=(int)BitConverter.ToInt64(bytes,end-72);
                            if(offset<144||offset>bytes.Length-8||!InlineLayout.Recognized(bytes.AsSpan(offset)))continue;
                        }
                        var mesh=p.LoadPackage(key[..^7]).GetExports().OfType<USkeletalMesh>().SingleOrDefault();
                        if(mesh?.LODModels is not {Length:>0})continue;
                        var (sex,slot)=AutoFit.Rig(mesh);
                        if(slot=="Other"&&!targets.Contains(path)&&stock==null)continue;
                        var part=new AutoFit.Piece(set.Key,path,sex,stock??slot);
                        var report=MeshReport.Describe(mesh);
                        foreach(var (link,target) in linked)if(target==path)details[link]=report;
                        try{
                            Require(stock==null||stock==slot,"Slot conflict");
                            AutoFit.Check(mesh,p.Files[key].Read(),p.Files.ContainsKey(key[..^7]+".ubulk"));
                        }catch(Exception ex){issues[path]=ex is InvalidDataException?ex.Message:"Unsupported mesh layout";}
                        parts[path]=part;
                        if(targets.Contains(path)||definitions.Any(d=>d.module==module&&(d.female!=""||d.male!="")))continue;
                        string id="mesh-"+Convert.ToHexString(SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(set.Key+"|"+path)))[..24];
                        details[id]=report;
                        rows.Add(new(module,id,name,part.Slot,stock==null?"Armour rig":"Game mesh","",sex=='M'?"":id,sex=='M'?id:"",false));
                        if(issues.TryGetValue(path,out var why))Reasons[id]=why;
                        found.Add((id,[part]));
                    }catch(Exception){continue;}
                }
                foreach(var row in definitions){
                    if(row.slotSource is "Slot conflict" or "Unknown item slot"||row.slot=="Cape")continue;
                    bool infer=row.slotSource is "Unknown slot" or "Row hint";
                    var selected=new List<AutoFit.Piece>();
                    foreach(var (link,sex) in new[]{(row.female,'F'),(row.male,'M')}){
                        if(link.Length==0)continue;
                        if(!linked.TryGetValue(link,out var path)||!parts.TryGetValue(path,out var part))continue;
                        if(issues.TryGetValue(path,out var why)){Reasons[row.id]=why;continue;}
                        if((!infer&&part.Slot!=row.slot)||part.Sex!=sex){Reasons[row.id]="Slot or body mismatch";continue;}
                        selected.Add(part);
                    }
                    if(selected.Count>0&&selected.Count==new[]{row.female,row.male}.Count(s=>s!="")&&selected.All(p=>p.Slot==selected[0].Slot)){
                        if(infer){
                            int i=rows.FindIndex(r=>r.id==row.id);
                            rows[i]=row with {slot=selected[0].Slot,slotSource="Armour rig"};
                        }
                        found.Add((row.id,selected.ToArray()));
                    }
                }
                if(!definitions.Any(d=>d.module==module&&(d.female!=""||d.male!=""))){
                    var pairedSingles=new HashSet<string>();
                    foreach(string key in mounted.Files.Keys.Where(k=>k.EndsWith(".uasset")&&k.StartsWith("RSDragonwilds/Content/")&&Path.GetFileName(k).StartsWith("ITEM_",StringComparison.OrdinalIgnoreCase)&&!k.Contains("MeshData",StringComparison.OrdinalIgnoreCase)).Take(256)){
                        if(!Owned(key))continue;
                        try{
                            foreach(var item in p.LoadPackage(key[..^7]).GetExports().Where(x=>x.ExportType=="WearableEquipmentData")){
                                var tag=item.Properties.SingleOrDefault(pr=>pr.Name.Text=="Slot");
                                string rawSlot=tag==null?"Head":(tag.Tag?.GenericValue?.ToString()??"");
                                if(rawSlot.StartsWith("ELoadoutSlotStrategy::",StringComparison.Ordinal))rawSlot=rawSlot["ELoadoutSlotStrategy::".Length..];
                                string? slot=rawSlot switch{"Body"=>"Torso","Legs"=>"Legs","Head"=>"Head",_=>null};
                                if(slot==null)continue;
                                var selected=new List<AutoFit.Piece>();
                                string fPath="",mPath="";
                                string? why=null;
                                foreach(var (field,sex) in new[]{("FemaleMeshData",'F'),("MaleMeshData",'M')}){
                                    var wd=item.GetOrDefault<FPackageIndex>(field)?.ResolvedObject?.Object?.Value;
                                    if(wd?.ExportType!="WearableEquipmentMeshData")continue;
                                    var meshRef=wd.GetOrDefault<FSoftObjectPath>("SoftSkeletalMesh").AssetPathName.Text;
                                    if(string.IsNullOrEmpty(meshRef)||!meshRef.StartsWith("/Game/"))continue;
                                    var mp=meshRef.Split('.')[0];
                                    if(!parts.TryGetValue(mp,out var part))continue;
                                    if(issues.TryGetValue(mp,out var err))why??=err;
                                    if(part.Sex!=sex||part.Slot!=slot)why??="Slot or body mismatch";
                                    if(sex=='F')fPath=mp;else mPath=mp;
                                    selected.Add(part);
                                }
                                if(selected.Count==0)continue;
                                string itemId=item.GetPathName();
                                if(rows.Any(r=>r.id==itemId))continue;
                                string label=item.GetOrDefault<FText>("Name")?.Text??"";
                                if(string.IsNullOrWhiteSpace(label))label=item.Name;
                                foreach(var mp in new[]{fPath,mPath}.Where(s=>s.Length>0)){
                                    string singleId="mesh-"+Convert.ToHexString(SHA256.HashData(System.Text.Encoding.UTF8.GetBytes(set.Key+"|"+mp)))[..24];
                                    if(details.TryGetValue(singleId,out var rep))details[mp]=rep;
                                    pairedSingles.Add(singleId);
                                }
                                rows.Add(new(module,itemId,label,slot,"Cooked item","",fPath,mPath,false));
                                if(why!=null)Reasons[itemId]=why;
                                found.Add((itemId,selected.ToArray()));
                            }
                        }catch(Exception){continue;}
                    }
                    if(pairedSingles.Count>0){
                        rows.RemoveAll(r=>pairedSingles.Contains(r.id));
                        found.RemoveAll(f=>pairedSingles.Contains(f.id));
                    }
                }
                set.Inspection=parts.Count==0?"No readable armour meshes":$"{parts.Count} armour meshes";
            }catch(Exception){set.Inspection="Cannot read this IoStore container";}
        }
        Reconcile(definitions,rows,found);
        PairLooseMeshes(rows,found,details);
        if(!automatic)return;
        var conflicts=found.SelectMany(f=>f.parts).GroupBy(p=>p.Path,StringComparer.OrdinalIgnoreCase)
            .Where(g=>g.Select(p=>p.Stem).Distinct().Count()>1).Select(g=>g.Key).ToHashSet(StringComparer.OrdinalIgnoreCase);
        foreach(var (id,parts) in found){
            if(rows.Count(r=>r.id==id)!=1||found.Count(x=>x.id==id)!=1||parts.Any(p=>conflicts.Contains(p.Path))||
                found.Any(other=>!parts.SequenceEqual(other.parts)&&parts.Intersect(other.parts).Any())){
                Reasons[id]="Ambiguous or partially shared mesh";continue;
            }
            if(!Reasons.ContainsKey(id))Plans[id]=parts;
        }
        for(int i=0;i<rows.Count;i++)rows[i]=rows[i] with {convert=Plans.ContainsKey(rows[i].id)};
    }
}
