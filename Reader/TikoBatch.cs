using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using System.IO.Compression;
using System.Text.Json;
using System.Text.RegularExpressions;
using V=System.Numerics.Vector3;
using static Program;

static class TikoBatch {
    const string Original="/Game/Mods/TikoOSRS/";
    static readonly string[] Modules=["Bandos","DragonArmour","MetalArmour","Ahrims","HelmOfNeitiznot","SlayerHelmet","FighterTorso"];
    internal sealed record Item(string module,string id,string name,string slot,string slotSource,string clone,string female,string male,bool convert){
        public string Internal {get;init;}="";
        public string Persistent {get;init;}="";
    }
    static IEnumerable<Item> ReadItems(EquipmentSlots? index,string module,Stream stream) {
        using var doc=JsonDocument.Parse(stream,new JsonDocumentOptions {CommentHandling=JsonCommentHandling.Skip,AllowTrailingCommas=true});
        if(doc.RootElement.ValueKind!=JsonValueKind.Object)yield break;
        foreach(var prop in doc.RootElement.EnumerateObject()){
            var row=prop.Value;
            if(row.ValueKind!=JsonValueKind.Object)continue;
            string Field(string key)=>row.TryGetProperty(key,out var x)&&x.ValueKind==JsonValueKind.String?x.GetString()!:"";
            string f=Field("FemaleMeshData"),m=Field("MaleMeshData");
            string handle=row.TryGetProperty("WearableEquipmentDataTableRowHandle",out var table)&&table.ValueKind==JsonValueKind.Object&&table.TryGetProperty("RowName",out var rn)?rn.ToString():"";
            if(f==""&&m==""&&handle==""&&!row.TryGetProperty("$WearableBridge",out _))continue;
            var match=EquipmentSlots.Resolve(index,row,Field("$Clone"),f,m,handle);
            string slot=match.Slot;
            yield return new(module,prop.Name,Field("Name") is {Length:>0} label?label:prop.Name.Split('.').Last(),slot,match.Source,Field("$Clone"),f,m,
                match.Verified && slot is "Torso" or "Legs" or "Head" && f.StartsWith(Original)&&m.StartsWith(Original)&&Modules.Any(n=>module=="TikoOSRS_"+n)){
                    Internal=Field("InternalName"),Persistent=Field("PersistenceID")
                };
        }
    }
    public static void Scan(string path,EquipmentSlots? index,string? warning,string game,string mapping,string? autoJob=null){
        var modules=new SortedSet<string>();
        var rows=new List<Item>();
        int budget=16*1024*1024,visited=0;
        int malformed=0;
        bool folder=Directory.Exists(path);
        bool isTrio=!folder&&File.Exists(path)&&Path.GetExtension(path).ToLowerInvariant() is ".pak" or ".utoc" or ".ucas";
        using var archive=(folder||isTrio)?null:ZipFile.OpenRead(path);
        var trios=new TrioIndex();
        var origins=new Dictionary<string,HashSet<string>>();
        var containers=new MeshReport.Containers();
        void Visit(string name,long length,Func<Stream> open){
            Require(++visited<=20000,"Too many files in this mod.");
            name=name.Replace('\\','/');
            trios.Visit((folder||isTrio)?name:name[4..],length,open);
            containers.Visit("/"+name,length,open);
            var hit=Regex.Match(name,@"(?:^|/)([^/]+)/(mod\.json|assets/.+\.jsonc?)$",RegexOptions.IgnoreCase|RegexOptions.NonBacktracking);
            if(!hit.Success)return;
            string module=hit.Groups[1].Value;
            modules.Add(module);
            if(!origins.TryGetValue(module,out var paths))origins[module]=paths=new();
            paths.Add(name[..hit.Groups[2].Index]);
            if(hit.Groups[2].Value.Equals("mod.json",StringComparison.OrdinalIgnoreCase))return;
            Require(length<=budget,"Oversized asset definitions.");
            budget-=(int)length;
            using var stream=open();
            var bytes=new byte[(int)length];
            stream.ReadExactly(bytes);
            Require(stream.ReadByte()==-1,"Definition size mismatch");
            try{
                var found=ReadItems(index,module,new MemoryStream(bytes)).ToArray();
                Require(rows.Count+found.Length<=3000,"Too many wearable definitions.");
                rows.AddRange(found);
            }catch(JsonException){malformed++;}
        }
        if(isTrio){
            string stem=Path.ChangeExtension(Path.GetFullPath(path),null)!;
            foreach(string ext in new[]{".pak",".utoc",".ucas"}){
                string f=stem+ext;
                Require(File.Exists(f)&&new FileInfo(f).Length>0,$"Missing or empty {Path.GetFileName(f)}. Keep all three trio files together.");
                Visit(Path.GetFileName(f),new FileInfo(f).Length,()=>File.OpenRead(f));
            }
        }else if(folder){
            var dir=new DirectoryInfo(path);
            var opts=new EnumerationOptions{RecurseSubdirectories=true,MaxRecursionDepth=9,AttributesToSkip=FileAttributes.ReparsePoint,IgnoreInaccessible=false};
            foreach(var f in dir.EnumerateFiles("*",opts))
                Visit(dir.Name+"/"+Path.GetRelativePath(path,f.FullName),f.Length,f.OpenRead);
        }else{
            foreach(var entry in archive!.Entries.Where(e=>e.Name.Length!=0))Visit("ZIP/"+entry.FullName,entry.Length,entry.Open);
        }
        var roots=archive==null?new Dictionary<string,string>():trios.VerifiedRoots(archive);
        foreach(var (module,root) in roots.ToArray())
            if(!origins.TryGetValue(module,out var paths)||!paths.SetEquals(["ZIP/"+root]))roots.Remove(module);
        for(int i=0;i<rows.Count;i++)
            if(!roots.ContainsKey(rows[i].module))rows[i]=rows[i] with {convert=false};
        bool supported=index!=null&&rows.Any(x=>x.convert);
        var details=new Dictionary<string,object>();
        bool unresolved=false;
        var known=rows.Select(x=>x.module).Distinct().Where(containers.Has).ToArray();
        var refs=rows.SelectMany(x=>new[]{x.female,x.male}).Where(s=>s.Length>0).Distinct().ToArray();
        if(index!=null&&(known.Length>0||refs.Any(index.HasWearable))){
            var mounted=new HashSet<string>();
            using var provider=Open(game,mapping,register:p=>{
                foreach(string module in known)if(containers.Register(p,module))mounted.Add(module);
            });
            var allowed=rows.Where(x=>mounted.Contains(x.module)).SelectMany(x=>new[]{x.female,x.male}).ToHashSet();
            foreach(var asset in refs){
                if(!index.HasWearable(asset)&&!(allowed.Contains(asset)&&asset.StartsWith(Original,StringComparison.Ordinal)
                    &&asset.Length<512&&Regex.IsMatch(asset,@"^/[a-zA-Z0-9_/]+\.[a-zA-Z0-9_]+$")))continue;
                try{details[asset]=MeshReport.Inspect(provider,asset);}
                catch(Exception){unresolved=true;details[asset]=new{error="Cannot resolve this wearable's skeletal mesh."};}
            }
        }
        if(folder&&index!=null){
            var targets=rows.Where(x=>x.slot is "Torso" or "Legs" or "Head"&&containers.CanPreview(x.module))
                .SelectMany(x=>new[]{(x.module,asset:x.female),(x.module,asset:x.male)}).Distinct().ToArray();
            var distinct=targets.GroupBy(x=>x.asset).Where(g=>g.Count()==1).Select(g=>g.Single());
            foreach(var group in distinct.GroupBy(x=>x.module).Take(8))
                containers.Preview(game,mapping,group.Key,group.Select(x=>x.asset),details);
        }
        bool automatic=false;
        bool mixed=trios.HasExtra(modules)||rows.Any(r=>!containers.Has(r.module)&&!roots.ContainsKey(r.module)&&r.slot is "Torso" or "Legs" or "Head");
        if(index!=null&&(!supported||mixed)){
            trios.Inspect(game,mapping,index,rows,details,true);
            supported=automatic=trios.Plans.Count>0;
            modules.UnionWith(rows.Select(x=>x.module));
        }
        if(supported&&!automatic&&(unresolved||rows.Any(r=>r.convert&&(!details.ContainsKey(r.female)||!details.ContainsKey(r.male))))){
            warning="A required mesh reference could not be checked.";
            supported=false;
        }
        string? sourceDigest=null;
        if(supported){
            if(archive!=null)sourceDigest=Hash(path);
            else if(isTrio)sourceDigest=Hash(Path.ChangeExtension(Path.GetFullPath(path),".utoc")!);
            else{
                using var h=System.Security.Cryptography.IncrementalHash.CreateHash(System.Security.Cryptography.HashAlgorithmName.SHA256);
                foreach(var utoc in Directory.EnumerateFiles(path,"*.utoc",SearchOption.AllDirectories).Order(StringComparer.OrdinalIgnoreCase))
                    h.AppendData(System.Text.Encoding.UTF8.GetBytes(Hash(utoc)));
                sourceDigest=Convert.ToHexString(h.GetHashAndReset());
            }
        }
        if(autoJob!=null){
            Require(automatic&&supported,"No compatible JBM meshes. Rescan this mod or pak trio.");
            AutoPack.Run(autoJob,game,mapping,path,archive,trios,sourceDigest!);
            return;
        }
        // The nine metal colourways share one physical mesh pair per slot in this pinned build.
        Console.WriteLine(JsonSerializer.Serialize(new {supported,automatic,roots,sourceHash=sourceDigest,trios=trios.Summary(),warning,details,modules=modules.Count,wearables=rows.Count,malformed,
            eligible=supported?rows.Count(x=>x.convert):0,items=rows.Select(x=>new{x.module,x.id,x.name,x.slot,x.slotSource,x.clone,x.female,x.male,
                shared=automatic?trios.Shared(x.id):supported&&x.convert&&x.module=="TikoOSRS_MetalArmour"?x.module+"/"+x.slot:null,
                reason=trios.Reasons.TryGetValue(x.id,out var why)?why:x.slotSource is "Slot conflict" or "Unknown item slot" or "Unknown slot" or "Row hint"?x.slotSource:x.slot=="Cape"?"No body morphs":!supported?"Unverified source":!x.convert?"No supported mesh pair":"",
                convert=supported&&x.convert})}));
    }

    static string Key(string path)=>"RSDragonwilds/Content/"+path[6..];
    static string[] Slots(USkeletalMesh mesh)=>mesh.SkeletalMaterials.Select(x=>x.MaterialInterface!.ResolvedObject!.GetPathName().Split('.')[0]).ToArray();
    static (string[] names,byte[] bytes) Read(DefaultFileProvider p,string path){
        var zen=p.Files[Key(path)+".uasset"].Read();
        return Fighter.Read(zen,BitConverter.ToInt32(zen,60)-2);
    }
    static void Imports(DefaultFileProvider p,string path){
        var package=(IoPackage)p.LoadPackage(Key(path));
        foreach(var link in package.ImportMap.Where(x=>x.IsPackageImport)){
            var pair=link.AsPackageImportRef;
            var dep=package.ImportedPackages.Value[pair.ImportedPackageIndex];
            ulong hash=package.ImportedPublicExportHashes![pair.ImportedPublicExportHashIndex];
            Require(dep!=null&&dep.ExportMap.Any(e=>e.PublicExportHash==hash),"Missing dependency in "+path);
        }
    }
    public static void Run(EquipmentSlots equipment,DefaultFileProvider src,DefaultFileProvider? runtime,USkeletalMesh vanilla,string input,string job,string stem,string label){
        string module=Path.GetFileName(stem),code=module["TikoOSRS_".Length..];
        int index=Array.IndexOf(Modules,code);
        Require(index is >=0 and <6,"Unsupported batch module");
        string work=Path.Combine(job,code),tree=Path.Combine(work,"tree");
        string local=$"JBM/JACB{index:D2}/v1/",prefix="/Game/"+local;
        string Remap(string x)=>x.Replace(Original,prefix);
        using var items=File.OpenRead(Path.Combine(work,"items.jsonc"));
        var rows=ReadItems(equipment,module,items).Where(i=>i.convert).ToArray();
        Require(rows.Length==new[]{2,3,27,6,1,1}[index],"Wrong item count");
        var choices=JsonSerializer.Deserialize<string[]>(File.ReadAllText(Path.Combine(work,"selected.json")))!;
        rows=rows.Where(row=>choices.Contains(row.id,StringComparer.Ordinal)).ToArray();
        Require(rows.Length>0 && rows.Length==choices.Length,"Selection changed or unavailable");
        var rigid=JsonSerializer.Deserialize<string[]>(File.ReadAllText(Path.Combine(work,"rigid.json")))!;
        Require(rows.Count(r=>r.slot!="Head"&&rigid.Contains(r.id))==rigid.Length,"Invalid rigid armour list");
        var motionByMesh=new Dictionary<string,bool>();
        var meshes=new Dictionary<string,string>();
        var materials=new SortedSet<string>(StringComparer.Ordinal);
        var results=new List<object>();
        var comparisons=new List<object>();
        foreach(var body in new[]{"Female","Male"}){
            char sex=body[0];
            var reference=new Reference(input,sex=='M');
            var surface=new Surface(reference.Points,reference.Faces);
            foreach(var item in rows){
                string asset=(sex=='F'?item.female:item.male).Split('.')[0];
                var (links,fields)=Read(src,asset);
                string part=item.slot=="Torso"?"BODY":item.slot=="Head"?"HEAD":"LEGS";
                var sourceWearable=(IoPackage)src.LoadPackage(Key(asset));
                var meshData=((IPackage)sourceWearable).GetExports().Single();
                string mesh=EquipmentSlots.SoftLink(meshData,"SoftSkeletalMesh");
                string mask=EquipmentSlots.SoftLink(meshData,"OpacityMask");
                Require(mesh.StartsWith(Original)&&mask.StartsWith(Original)&&links.Contains(mesh)&&links.Contains(mask),
                    "Unexpected mesh or mask reference for "+asset);
                string dest=$"/Game/JBM/Providers/v1/{body}/Armor/JAC{code}/v1/"+Path.GetFileName(mesh);
                // Helmet hair cards and masked materials must retain their original parents.
                string Material(string x)=>part=="HEAD"?x:Remap(x);
                string MapLink(string x)=>x==mesh?dest:part!="HEAD"&&x.StartsWith(Original)&&x.Contains("/MI_")?Remap(x):x;
                if(part!="HEAD")foreach(var path in links.Where(x=>x.StartsWith(Original)&&x.Contains("/MI_")))materials.Add(path);
                var predicate=sourceWearable.ImportedPackages.Value.Single()!.Name;
                if(runtime==null){
                    Fighter.Wearable(tree,Remap(asset),dest,links.Select(MapLink).ToArray(),fields,false,true,Path.GetFileName(predicate));
                }else{
                    Imports(runtime,Remap(asset));
                    var outputWearable=(IoPackage)runtime.LoadPackage(Key(Remap(asset)));
                    Require(outputWearable.ImportedPackages.Value.Single()!.Name==predicate,"Expected predicate "+predicate);
                    string Props(IPackage pkg)=>Newtonsoft.Json.JsonConvert.SerializeObject(pkg.GetExports().Single().Properties.ToDictionary(x=>x.Name.Text,x=>x.Tag));
                    string expected=Props(sourceWearable);
                    foreach(var name in links)expected=expected.Replace(name,MapLink(name));
                    Require(expected==Props(outputWearable),"Wearable properties changed "+asset);
                    var (outLinks,outFields)=Read(runtime,Remap(asset));
                    Require(outFields.SequenceEqual(fields)&&outLinks.SequenceEqual(links.Select(MapLink)),"Changed wearable "+asset);
                    Require(runtime.LoadPackageObject<UTexture2D>(Key(mask)).GetFirstMip()!=null,"Missing mask "+mask);
                    foreach(string abp in links.Where(x=>x.StartsWith("/Game/Art/")))Require(runtime.Files.ContainsKey(Key(abp)+".uasset"),"Missing animation "+abp);
                    Require(runtime.Files.ContainsKey(Key(dest)+".uasset"),"Missing converted mesh");
                }
                bool withMotion=part!="HEAD"&&!rigid.Contains(item.id);
                Require(motionByMesh.TryAdd(mesh,withMotion)||motionByMesh[mesh]==withMotion,"Conflicting motion for shared mesh "+mesh);
                if(!meshes.TryAdd(mesh,dest))continue;
                var original=src.LoadPackageObject<USkeletalMesh>(Key(mesh));
                var lod=original.LODModels!.Single();
                var xyz=Proof.Points(lod);var faces=Proof.Faces(lod);
                var slots=Slots(original);
                string rig=original.Skeleton!.ResolvedObject!.GetPathName().Split('.')[0];
                string family=part=="HEAD"&&code=="MetalArmour"?"SteelArmour_01":"IronArmour_01";
                Require(rig==$"/Game/Art/Skeleton/Armour/{sex}_MED/{family}/SKEL_{sex}_MED_{part}_{family}"&&slots.All(x=>x.StartsWith(Original)&&x.Contains("/MI_")),"Unknown rig or embedded body slot");
                var sections=new int[xyz.Length];
                for(int i=0;i<lod.Sections!.Length;i++){
                    var section=lod.Sections[i];
                    Require(section.CorrespondClothAssetIndex<0,"Chaos section requires cloth-aware conversion");
                    Array.Fill(sections,i,(int)section.BaseVertexIndex,(int)section.NumVertices);
                }
                if(part!="HEAD")foreach(var path in slots)materials.Add(path);
                var overrides=FitOverrides.Load();
                var (names,data)=Read(src,mesh);
                V[][] lodPts=[xyz];
                Triangle[][] lodFcs=[faces];
                bool neutralEdited=overrides.ApplyNeutral(mesh,data,original,lodPts,lodFcs);
                var deltas=new Dictionary<string,V[]>();
                var fitted=xyz;
                if(sex=='F'){
                    var correction=Fighter.Standard(xyz,vanilla.LODModels![0],input,reference,xyz.Length);
                    if(correction.Any(v=>v.LengthSquared()>1e-6f)){
                        deltas["JBM_F_StandardShape"]=correction;
                        fitted=xyz.Zip(correction,V.Add).ToArray();
                    }
                }
                var hits=fitted.Select(surface.Near).ToArray();
                var regions=MorphRules.Sample(original,lod);
                foreach(var (name,field) in reference.Morphs){
                    if(MorphRules.IsM465Morph(name,sex)){
                        if(MorphRules.TryTransferM465(name,sex,reference.Points,field,fitted,regions,out var m465,reference.Morphs))
                            deltas.Add(name,m465);
                        continue;
                    }
                    var movement=hits.Select(h=>h.Face.Blend(field,h.Weights)).ToArray();
                    MorphRules.Apply(name,sex,regions,movement);
                    if(movement.Any(x=>x.LengthSquared()>1e-6f))deltas.Add(name,movement);
                }
                overrides.ApplyMorphs(mesh,lodPts,lodFcs,[deltas]);
                Require(deltas.Count>0,"No morph influence on "+mesh);
                ArmourMotion.Binding? motion=null;
                if(withMotion)
                    (names,data,motion)=ArmourMotion.Extend(input,sex,part=="LEGS",names,data,hits,lod);
                if(runtime==null){
                    Fighter.Mesh(tree,dest,sex,names,data,xyz,faces,sections,deltas,false,slots.Select(Material).ToArray(),rig);
                    Console.WriteLine($"{original.Name}: {xyz.Length} vertices, {deltas.Count} morphs");
                }else{
                    Imports(runtime,dest);
                    var actual=runtime.LoadPackageObject<USkeletalMesh>(Key(dest));
                    var result=actual.LODModels!.Single();
                    var actualPts=Proof.Points(result);
                    bool ptsOk=neutralEdited?actualPts.Length==xyz.Length&&actualPts.Zip(xyz,V.Distance).Max()<1e-4f:actualPts.SequenceEqual(xyz);
                    Require(ptsOk&&Proof.Faces(result).SequenceEqual(faces),"Neutral geometry changed");
                    Require(actual.Skeleton!.ResolvedObject!.GetPathName().Split('.')[0]==rig&&Slots(actual).SequenceEqual(slots.Select(Material)),"Skeleton or materials changed");
                    var raw=runtime.Files[Key(dest)+".uasset"].Read();
                    Fighter.ValidateMorphOwners(raw,deltas.Count,dest);
                    int size=Fighter.SizeOffset(data);
                    Require(raw.AsSpan().IndexOf(data.AsSpan(147,size-147))>=0 && raw.AsSpan().IndexOf(data.AsSpan(size+4,data.Length-114-size-4))>=0,"Rig or render buffers changed");
                    motion?.Check(actual);
                    Require(actual.ReferenceSkeleton.FinalRefBoneInfo.Length==original.ReferenceSkeleton.FinalRefBoneInfo.Length+(motion?.Names.Length??0),"Unexpected motion bones");
                    var ordered=actual.MorphTargets!.Select(x=>x.ResolvedObject!.Name.Text).ToArray();
                    Require(ordered.SequenceEqual(deltas.Keys),"Morph export list mismatch");
                    var gpu=result.MorphTargetVertexInfoBuffers!;
                    Require(gpu.BatchesPerMorph.Length==ordered.Length&&gpu.BatchesPerMorph.All(n=>n>0),"Missing morph buffers");
                    float error=0;
                    for(int i=0;i<ordered.Length;i++){
                        var decoded=new V[xyz.Length];
                        for(int j=0;j<gpu.BatchesPerMorph[i];j++){
                            var batch=gpu.MorphData[gpu.BatchStartOffsetPerMorph[i]+j];
                            foreach(var d in batch.QuantizedDelta)
                                decoded[d.Index]=new V(d.Position.X+batch.PositionMin.X,d.Position.Y+batch.PositionMin.Y,d.Position.Z+batch.PositionMin.Z)*gpu.PositionPrecision;
                        }
                        error=Math.Max(error,decoded.Zip(deltas[ordered[i]],V.Distance).Max());
                    }
                    Require(error<.00018f,"GPU morph error "+error);
                    comparisons.Add(new {original=MeshReport.Describe(original),converted=MeshReport.Describe(actual)});
                    results.Add(new {dest,vertices=xyz.Length,morphs=ordered.Length,motionVertices=motion?.Vertices??0,chest=part=="BODY"?motion?.Vertices??0:0,error});
                }
            }
        }
        var parents=new Dictionary<string,string>{{"M_TikoArmour","M_JACMorph01"},{"M_TikoArmourTint","M_JACMorphTint01"},{"M_TikoGhost","M_JACGhost1"}};
        var used=new HashSet<string>();
        foreach(string path in materials){
            var pkg=(IoPackage)src.LoadPackage(Key(path));
            var parent=pkg.ImportedPackages.Value.Single(p=>p?.Name.StartsWith(Original+"Materials/M_")==true)!.Name;
            Require(parents.ContainsKey(Path.GetFileName(parent)),"Unsupported material "+parent);
            string mapped=parents[Path.GetFileName(parent)];
            used.Add(mapped);
            if(runtime==null)continue;
            Imports(runtime,Remap(path));
            var result=(IoPackage)runtime.LoadPackage(Key(Remap(path)));
            Require(result.ImportedPackages.Value.Any(p=>p?.Name==prefix+"Materials/"+mapped),"Missing shader parent "+path);
            var a=src.Files[Key(path)+".uasset"].Read();var b=runtime.Files[Key(Remap(path))+".uasset"].Read();
            Require(a.AsSpan(BitConverter.ToInt32(a,4)).SequenceEqual(b.AsSpan(BitConverter.ToInt32(b,4))),"Changed material parameters");
        }
        foreach(var parent in used){
            if(runtime==null)FighterMaterials.WriteParent(input,tree,local,parent,parent.Contains("Tint")?"TintColor":"Tint");
            else{
                string path=prefix+"Materials/"+parent;
                Imports(runtime,path);
                Require(runtime.LoadPackage(Key(path)).GetExports().Single().Properties.Any(t=>t.Name.Text=="bUsedWithMorphTargets"),"Missing material usage");
            }
        }
        if(runtime!=null&&(label=="Steam"||label=="GamePass"&&Environment.GetEnvironmentVariable("JAC_PLATFORMS")=="GamePass"))MeshReport.Save(work,comparisons);
        if(runtime==null)
            File.WriteAllText(Path.Combine(work,"assets.json"),JsonSerializer.Serialize(new{local,materials,parents,meshes}));
        else
            File.WriteAllText(Path.Combine(work,label+".json"),JsonSerializer.Serialize(new{code,label,items=rows.Length,results,materials=materials.Count,liveTested=false}));
    }
}
