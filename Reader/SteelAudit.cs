using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using Newtonsoft.Json;
using System.Numerics;
using CUE4Parse.UE4.Objects.Core.Math;
using static Program;

static class SteelAudit {
    public static void Verify(DefaultFileProvider p,string stem,string proofPath,string label){
        using var proof=new SteelProof(proofPath);
        var files=p.MountedVfs.Single(v=>v.Name.EndsWith("JACSteel_P.utoc")).Files;
        var keys=files.Keys.Where(k=>k.EndsWith(".uasset")).Order().ToArray();
        Require(keys.Length==29,"Unexpected package count");
        string Text(string name)=>keys.Single(k=>k.EndsWith("/"+name+".uasset"))[..^7];
        var properties=new Dictionary<string,string>();
        var packages=new HashSet<string>();
        if(label.EndsWith("-JBM")){
            int extras=p.MountedVfs.Count(x=>x.Name.EndsWith(".utoc")&&Path.GetFileName(x.Name).StartsWith("JBM"));
            Require(extras>=18,"Missing installed JBM or JBMRBBB containers");
            foreach(var other in p.MountedVfs.Where(x=>x.Files!=files))
                Require(!keys.Any(k=>other.Files.ContainsKey(k)),"Conflicting asset in "+other.Name);
        }
        int imports=0,links=0;
        foreach(var k in keys){
            var package=(IoPackage)p.LoadPackage(k[..^7]);
            var name=Path.GetFileNameWithoutExtension(k);
            var obj=((IPackage)package).GetExports().Single(o=>o.Name==name);
            packages.Add(package.Name);
            foreach(var import in package.ImportedPackages.Value){
                Require(import!=null,"Missing package import for "+k);
                imports++;
            }
            foreach(var link in package.ImportMap.Where(x=>x.IsPackageImport)){
                var pair=link.AsPackageImportRef;
                var target=package.ImportedPackages.Value[pair.ImportedPackageIndex];
                ulong hash=package.ImportedPublicExportHashes![pair.ImportedPublicExportHashIndex];
                Require(target!.ExportMap.Any(x=>x.PublicExportHash==hash),"Unresolved public export in "+target.Name);
                links++;
            }
            if(name.StartsWith("DA_")||name.StartsWith("ITEM_")||name.StartsWith("MI_")){
                var fields=JsonConvert.SerializeObject(obj.Properties.ToDictionary(x=>x.Name.Text,x=>x.Tag));
                properties[name]=fields;
                Require(!fields.Contains("/RBBB/"),"Stale reference "+name);
            }
            if(obj is UTexture2D tex){
                var mip=tex.GetFirstMip()!;
                Require(mip.BulkData!.Data!.Length>0,"Missing mip "+name);
                if(name=="T_JBM_JACS_F_SteelArmour_Body_BM"){
                    var bc=mip.BulkData!.Data!;
                    Require(mip.SizeX==1024 && mip.SizeY==1024 && tex.Format.ToString()=="PF_DXT1" && bc.Length==524288,"Mask format");
                    for(int i=0;i<proof.mask.Length;i++){
                        int x=i%1024,y=i/1024,block=(y/4*256+x/4)*8;
                        int index=bc[block+4+y%4]>>(2*(x%4))&3;
                        Require(BitConverter.ToUInt16(bc,block)==65535 && BitConverter.ToUInt16(bc,block+2)==0 &&
                            index==(proof.mask[i]==0?1:0),"Mask mismatch");
                    }
                }
            }
        }
        var folder=Path.GetDirectoryName(stem)!;
        var job=Path.GetFullPath(Path.Combine(folder,"../../../.."));
        File.WriteAllText(Path.Combine(job,label+"-fields.json"),JsonConvert.SerializeObject(properties,Formatting.Indented));
        Console.WriteLine($"{packages.Count} packages, {imports} resolved dependencies, {links} public exports");
        string item=properties[SteelPackage.Item];
        Require(item.Contains(SteelPackage.Persistence)&&item.Contains(SteelPackage.Internal)&&item.Contains("Steel Body (JACS)"),"Item identity");
        var comparisons=new List<object>();
        foreach(var sex in new[]{"Female","Male"}){
            string da="DA_JBM_JACS_SteelArmour_Body_"+sex;
            string meshName="SK_JBM_JACS_"+sex[0]+"_SteelArmour_Body";
            var mesh=p.LoadPackageObject<USkeletalMesh>(Text(meshName));
            Require(item.Contains(da) && properties[da].Contains(meshName) && properties[da].Contains("T_JBM_JACS_"+sex[0]+"_SteelArmour_Body_BM"),"Equipment links");
            Require(mesh.Skeleton?.ResolvedObject?.Name.Text=="M255_SKEL_JBM_JACS_"+sex[0],"Skeleton");
            var slots=mesh.SkeletalMaterials.Select(m=>m.MaterialInterface!.ResolvedObject!.Name.Text).ToArray();
            Require(slots.SequenceEqual(Enumerable.Range(0,7).Select(i=>"MI_JBM_JACS_34_0"+i)),"Material slots");
            foreach(string slot in slots)Require(properties[slot].Contains("M_JBM_JACS"),"Material parent");
            Require(mesh.LODModels!.Length==4,"Missing LODs");
            comparisons.Add(new {sex,converted=MeshReport.Describe(mesh)});
            if(sex=="Male")continue;
            string[] names=mesh.MorphTargets!.Select(x=>x.ResolvedObject!.Name.Text).ToArray();
            Require(names.Order().SequenceEqual(proof.names.Order()),"Active morphs");
            var bones=mesh.ReferenceSkeleton.FinalRefBoneInfo.Select(x=>x.Name.Text).ToArray();
            var deltas=names.Select(proof.Delta).ToArray();
            float worst=0;
            foreach(var l in mesh.LODModels!){
                Console.WriteLine($"Read: {l.NumVertices} n={l.Indices?.Length} sec={l.Sections?.Length} bones={l.RequiredBones?.Length} tex={l.NumTexCoords} skipped={l.SkipLod} {l.Size}");
                Require(l.NumVertices==83215&&l.Indices!.Length==proof.indices.Length && l.Sections!.Length==7,"Render shape");
                for(int i=0;i<proof.indices.Length;i++)Require(l.Indices![i]==proof.indices[i],"Wrong index");
                var v=l.VertexBufferGPUSkin.VertsFloat!;
                Require(v.Length==SteelProof.N,"Unexpected vertex buffer");
                for(int i=0;i<proof.points.Length;i++){
                    var a=v[i];var q=proof.points[i];var s=proof.skin[i];
                    Require(a.Pos.X==q.X&&a.Pos.Y==q.Y&&a.Pos.Z==q.Z,"Wrong position");
                    Require((float)a.UVs[0].U==(float)(Half)proof.uv[i].X && (float)a.UVs[0].V==(float)(Half)proof.uv[i].Y,"UV mismatch");
                    var tangent=(FVector4)a.Normal[0];var normal=(FVector4)a.Normal[2];
                    // Undo CUE4Parse's unsigned display transform to check UE5 signed 8-bit components.
                    static Vector3 Signed(FVector4 a)=>(new Vector3(a.X,a.Y,a.Z)*127.5f-new Vector3(.5f))/127f;
                    var t=Signed(tangent);var n=Signed(normal);
                    if(!(Math.Abs(t.Length()-1)<.01 && Math.Abs(n.Length()-1)<.01 && Math.Abs(Vector3.Dot(t,n))<.02))throw new InvalidDataException($"Invalid tangent frame {i} {t} {n}");
                    var section=l.Sections![proof.section[i]];
                    var source=proof.segments[proof.section[i]];
                    Require(section.MaterialIndex==proof.section[i] && section.NumTriangles==source.size &&
                        section.BaseIndex==source.start && section.BaseVertexIndex==source.first && section.NumVertices==source.vertices,"Section");
                    for(int j=0;j<4;j++){
                        var wt=a.Infs!.BoneWeight![j];
                        Require(wt==s[2*j+1]*(a.Infs.bUse16BitBoneWeight?257:1),"Wrong skin weights "+wt+" expected "+s[2*j+1]);
                        if(wt!=0)Require(bones[section.BoneMap[a.Infs.BoneIndex![j]]]==proof.bones[s[2*j]],"Weight mapping");
                    }
                }
                var gpu=l.MorphTargetVertexInfoBuffers!;
                Require(gpu.BatchesPerMorph.Length==names.Length&&gpu.BatchesPerMorph.All(n=>n>0),"GPU morph tables");
                for(int m=0;m<names.Length;m++){
                    var actual=new Vector3[SteelProof.N];
                    int last=-1;
                    for(int j=0;j<gpu.BatchesPerMorph[m];j++){
                        var batch=gpu.MorphData[gpu.BatchStartOffsetPerMorph[m]+j];
                        foreach(var d in batch.QuantizedDelta){
                            Require(d.Index>last&&d.Index<actual.Length,"GPU vertex order");
                            last=(int)d.Index;

                            actual[last]=new Vector3(d.Position.X+batch.PositionMin.X,d.Position.Y+batch.PositionMin.Y,d.Position.Z+batch.PositionMin.Z)*gpu.PositionPrecision;
                        }
                    }
                    float max=0;int ix=0;
                    for(int i=0;i<actual.Length;i++){float e=Vector3.Distance(actual[i],deltas[m][i]);if(e>max){max=e;ix=i;}}
                    if(max>worst){if(max>=.0002f)Console.WriteLine($"{m} {names[m]} {ix} {max} {actual[ix]} vs {deltas[m][ix]}");worst=max;}
                }
                Console.WriteLine($"Packed LOD: {l.NumVertices} vertices, {gpu.NumTotalBatches} batches, worst {worst} cm");
                Require(worst<.0002f,"Wrong morph delta");
            }
            Require(packages.Count==29&&links==51&&imports==49,"Dependency inventory drift");
            var report=new {label,imports,links,packages=packages.Order(),names,slots,vertices=SteelProof.N,triangles=proof.indices.Length/3,
                maxMorphErrorCm=worst,gameLaunched=false,installed=false};
            File.WriteAllText(Path.Combine(job,label+".json"),System.Text.Json.JsonSerializer.Serialize(report,new System.Text.Json.JsonSerializerOptions{WriteIndented=true}));
        }
        if((label=="Steam"||label=="GamePass"&&Environment.GetEnvironmentVariable("JAC_PLATFORMS")=="GamePass"))MeshReport.Save(job,comparisons);
    }
}
