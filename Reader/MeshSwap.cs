using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using static Program;

// UE 5.6 inline Tiko mesh packages only. Reuse the existing package, export
// identity and texture/material/skeleton imports. No new package IDs.
static class MeshSwap {
    internal sealed class Zen(byte[] bytes) {
        public int At(int index)=>BitConverter.ToInt32(bytes,4*index);
        public int Count=>At(15);
        public int NamesEnd=>76+10*Count+At(16);
        public int Length(int index)=>System.Buffers.Binary.BinaryPrimitives.ReadUInt16BigEndian(
            bytes.AsSpan(76+Count*8+2*index));
        public int Tail=>NamesEnd-Length(Count-1)-Length(Count-2);
        public void Validate(){
            int gap=At(6)-((NamesEnd+7)&~7);
            Require(At(0)==0 && Count is >2 and <1024 && At(2)==Count-1 && At(1)<bytes.Length &&
                At(13)==At(9)&&At(14)==At(9)&&gap>=16&&(gap-16)%32==0&&
                BitConverter.ToInt64(bytes,At(6)-(gap-8))==gap-16 &&
                Enumerable.Range(0,Count).All(i=>Length(i) is >0 and <256) &&
                Enumerable.Range(0,Count).Sum(Length)==At(16),"Unsupported Zen mesh header");
        }
    }
    internal static byte[] PatchZen(byte[] original,byte[] nameDonor,byte[][] morphPayloads,byte[] newSkelMeshBytes,string name,string path){
        var a=new Zen(original);var b=new Zen(nameDonor);
        a.Validate();b.Validate();
        int origExpBytes=a.At(9)-a.At(8),donorExpBytes=b.At(9)-b.At(8);
        int mCount=morphPayloads.Length;
        Require(origExpBytes>=72&&origExpBytes%72==0&&mCount>0&&donorExpBytes==(mCount+1)*72,"Incompatible Zen export table "+path);
        int k=origExpBytes/72-1;
        long skelOff=BitConverter.ToInt64(original,a.At(8)+k*72),skelSz=BitConverter.ToInt64(original,a.At(8)+k*72+8);
        Require(BitConverter.ToInt64(original,a.At(8)+k*72+16)==a.Count-2&&BitConverter.ToInt64(original,a.At(8)+k*72+24)==-1&&
            skelOff>=0&&skelSz>0&&skelOff+skelSz==original.Length-a.At(1)-4,"Expected SkeletalMesh as final export "+path);
        Require(original.AsSpan(a.Tail,a.NamesEnd-a.Tail).SequenceEqual(Encoding.ASCII.GetBytes(name+path)) &&
            original.AsSpan(76+10*a.Count,a.Tail-76-10*a.Count).SequenceEqual(
                nameDonor.AsSpan(76+10*b.Count,a.Tail-76-10*a.Count)),"Incompatible morph donor "+path);
        int aGap=a.At(6)-((a.NamesEnd+7)&~7);
        using var stream=new MemoryStream();
        using var w=new BinaryWriter(stream);
        int chars=b.At(16)+(a.NamesEnd-a.Tail)-(b.NamesEnd-b.Tail);
        w.Write(original,0,60);w.Write(b.Count);w.Write(chars);w.Write(nameDonor,68,8);
        w.Write(nameDonor,76,(b.Count-2)*8);w.Write(original,76+(a.Count-2)*8,16);
        w.Write(nameDonor,76+b.Count*8,(b.Count-2)*2);w.Write(original,76+a.Count*10-4,4);
        w.Write(nameDonor,76+b.Count*10,b.Tail-76-b.Count*10);w.Write(original,a.Tail,a.NamesEnd-a.Tail);
        int pad=(int)((8-stream.Position%8)%8);
        w.Write((long)pad);w.Write(new byte[pad]);
        long bulkPos=stream.Position;
        w.Write(original,a.At(6)-(aGap-8),aGap-8);
        if(aGap==48&&BitConverter.ToInt64(original,a.At(6)-40)==32&&BitConverter.ToInt64(original,a.At(6)-16)==0){
            long saved=stream.Position;
            stream.Position=bulkPos+8;
            w.Write(BitConverter.ToInt64(original,a.At(6)-32)+(newSkelMeshBytes.Length-skelSz));
            stream.Position=saved;
        }
        int newAt6=checked((int)stream.Position);
        w.Write(original,a.At(6),a.At(7)-a.At(6));
        int newAt7=checked((int)stream.Position);
        int origImpCount=(a.At(8)-a.At(7))/8;
        var existingImp=new HashSet<ulong>();
        for(int i=0;i<origImpCount;i++)existingImp.Add(BitConverter.ToUInt64(original,a.At(7)+i*8));
        w.Write(original,a.At(7),a.At(8)-a.At(7));
        ulong morphCls=BitConverter.ToUInt64(nameDonor,b.At(8)+32);
        ulong morphTmpl=BitConverter.ToUInt64(nameDonor,b.At(8)+48);
        if(existingImp.Add(morphCls))w.Write(morphCls);
        if(existingImp.Add(morphTmpl))w.Write(morphTmpl);
        int newAt8=checked((int)stream.Position);
        var entry=new byte[72];
        for(int e=0;e<k;e++){
            Buffer.BlockCopy(original,a.At(8)+e*72,entry,0,72);
            if(BitConverter.ToInt64(entry,24)==k)BitConverter.TryWriteBytes(entry.AsSpan(24),(long)(k+mCount));
            w.Write(entry);
        }
        long curOff=skelOff;
        for(int m=0;m<mCount;m++){
            w.Write(curOff);
            w.Write((long)morphPayloads[m].Length);
            w.Write(nameDonor,b.At(8)+m*72+16,8);
            w.Write((long)(k+mCount));
            w.Write(morphCls);
            w.Write(-1L);
            w.Write(morphTmpl);
            w.Write(0UL);
            w.Write(2U);
            w.Write(0U);
            curOff+=morphPayloads[m].Length;
        }
        Buffer.BlockCopy(original,a.At(8)+k*72,entry,0,72);
        BitConverter.TryWriteBytes(entry.AsSpan(0),curOff);
        BitConverter.TryWriteBytes(entry.AsSpan(8),(long)newSkelMeshBytes.Length);
        BitConverter.TryWriteBytes(entry.AsSpan(16),(long)(b.Count-2));
        w.Write(entry);
        int newAt9=checked((int)stream.Position);
        int origBundles=(a.At(10)-a.At(9))/8;
        Require((a.At(10)-a.At(9))%8==0,"Unsupported Zen export bundle table "+path);
        bool insertedCreates=false;int emitted=0;
        for(int i=0;i<origBundles;i++){
            int expIdx=BitConverter.ToInt32(original,a.At(9)+i*8);
            int cmd=BitConverter.ToInt32(original,a.At(9)+i*8+4);
            w.Write(expIdx==k?k+mCount:expIdx);w.Write(cmd);emitted++;
            if(expIdx==k&&cmd==0){
                Require(!insertedCreates,"Duplicate SkeletalMesh create command "+path);
                insertedCreates=true;
                for(int m=0;m<mCount;m++){w.Write(k+m);w.Write(0);emitted++;}
            }
        }
        Require(insertedCreates,"Missing SkeletalMesh create command "+path);
        for(int m=0;m<mCount;m++){w.Write(k+m);w.Write(1);emitted++;}
        Require(emitted==2*(k+mCount+1),"Unexpected Zen export bundle count "+path);
        int newAt10=checked((int)stream.Position);
        Require(a.At(11)-a.At(10)==(k+1)*20,"Unsupported Zen dependency header table "+path);
        int origDepBase=a.At(11);
        int origDepCount=(a.At(12)-a.At(11))/4;
        var depEntries=new List<int>(origDepCount+2*mCount);
        int RemapDep(int d)=>d==k+1?k+mCount+1:d;
        for(int e=0;e<k;e++){
            int o=a.At(10)+e*20;
            int first=BitConverter.ToInt32(original,o);
            int c0=BitConverter.ToInt32(original,o+4),c1=BitConverter.ToInt32(original,o+8);
            int c2=BitConverter.ToInt32(original,o+12),c3=BitConverter.ToInt32(original,o+16);
            int tot=c0+c1+c2+c3;
            Require(first>=0&&first+tot<=origDepCount,"Corrupt sub-export dependencies "+path);
            w.Write(depEntries.Count);w.Write(c0);w.Write(c1);w.Write(c2);w.Write(c3);
            for(int j=0;j<tot;j++)depEntries.Add(RemapDep(BitConverter.ToInt32(original,origDepBase+(first+j)*4)));
        }
        for(int m=0;m<mCount;m++){
            w.Write(depEntries.Count);w.Write(1);w.Write(0);w.Write(0);w.Write(0);
            depEntries.Add(k+mCount+1);
        }
        {
            int o=a.At(10)+k*20;
            int first=BitConverter.ToInt32(original,o);
            int c0=BitConverter.ToInt32(original,o+4),c1=BitConverter.ToInt32(original,o+8);
            int c2=BitConverter.ToInt32(original,o+12),c3=BitConverter.ToInt32(original,o+16);
            int tot=c0+c1+c2+c3;
            Require(first>=0&&first+tot<=origDepCount,"Corrupt SkeletalMesh dependencies "+path);
            w.Write(depEntries.Count);w.Write(c0);w.Write(c1);w.Write(c2+mCount);w.Write(c3);
            int beforeC3=c0+c1+c2;
            for(int j=0;j<beforeC3;j++)depEntries.Add(RemapDep(BitConverter.ToInt32(original,origDepBase+(first+j)*4)));
            for(int m=0;m<mCount;m++)depEntries.Add(k+1+m);
            for(int j=beforeC3;j<tot;j++)depEntries.Add(RemapDep(BitConverter.ToInt32(original,origDepBase+(first+j)*4)));
        }
        int newAt11=checked((int)stream.Position);
        foreach(int d in depEntries)w.Write(d);
        int newAt12=checked((int)stream.Position);
        w.Write(original,a.At(12),a.At(1)-a.At(12));
        int newHeader=checked((int)stream.Position);
        if(skelOff>0)w.Write(original,a.At(1),checked((int)skelOff));
        foreach(var mp in morphPayloads)w.Write(mp);
        w.Write(newSkelMeshBytes);
        w.Write(original,original.Length-4,4);
        void PatchInt(int idx,int val){stream.Position=4*idx;w.Write(val);}
        PatchInt(1,newHeader);PatchInt(2,b.Count-1);PatchInt(5,a.At(5)+(newHeader-a.At(1)));
        PatchInt(6,newAt6);PatchInt(7,newAt7);PatchInt(8,newAt8);PatchInt(9,newAt9);
        PatchInt(10,newAt10);PatchInt(11,newAt11);PatchInt(12,newAt12);PatchInt(13,newAt9);PatchInt(14,newAt9);
        var result=stream.ToArray();new Zen(result).Validate();
        Fighter.ValidateMorphOwners(result,mCount,path,k);
        Require(result.AsSpan().IndexOf("/Game/JBM/"u8)<0,"Unexpected external JBM reference");
        return result;
    }
    internal static byte[] Replace(byte[] original,byte[] converted,string name,string path){
        var a=new Zen(original);var b=new Zen(converted);
        a.Validate();b.Validate();
        Require(a.At(9)-a.At(8)==72 && b.At(9)-b.At(8)>72 && (b.At(9)-b.At(8))%72==0 &&
            b.At(8)-b.At(6)==a.At(8)-a.At(6)+16 &&
            original.AsSpan(a.Tail,a.NamesEnd-a.Tail).SequenceEqual(Encoding.ASCII.GetBytes(name+path)) &&
            original.AsSpan(76+10*a.Count,a.Tail-76-10*a.Count).SequenceEqual(
                converted.AsSpan(76+10*b.Count,a.Tail-76-10*a.Count)),"Incompatible morph donor "+path);
        // Keep all indices of the donor. Its final two names are the mesh and package.
        using var stream=new MemoryStream();
        using var w=new BinaryWriter(stream);
        int chars=b.At(16)+a.NamesEnd-a.Tail-(b.NamesEnd-b.Tail);
        w.Write(converted,0,64);w.Write(chars);w.Write(converted,68,8);
        w.Write(converted,76,(b.Count-2)*8);w.Write(original,76+(a.Count-2)*8,16);
        w.Write(converted,76+b.Count*8,(b.Count-2)*2);w.Write(original,76+a.Count*10-4,4);
        w.Write(converted,76+b.Count*10,b.Tail-76-b.Count*10);w.Write(original,a.Tail,a.NamesEnd-a.Tail);
        int pad=(int)((8-stream.Position%8)%8);
        w.Write((long)pad);w.Write(new byte[pad]);
        w.Write(converted,b.At(6)-40,40);
        int shift=(int)stream.Position-b.At(6);
        // Original import indices followed by the two MorphTarget script imports.
        w.Write(original,a.At(6),a.At(8)-a.At(6));
        w.Write(converted,b.At(8)-16,b.At(12)-b.At(8)+16);
        w.Write(original,a.At(12),a.At(1)-a.At(12));
        int header=(int)stream.Position;
        w.Write(converted,b.At(1),converted.Length-b.At(1));
        stream.Position=4;w.Write(header);
        for(int i=6;i<=14;i++){stream.Position=4*i;w.Write(b.At(i)+shift);}
        stream.Position=b.At(9)+shift-16;
        w.Write(original,a.At(9)-16,16); // public export hash, flags, filter
        var result=stream.ToArray();new Zen(result).Validate();
        Fighter.ValidateMorphOwners(result,(b.At(9)-b.At(8))/72-1,path);
        Require(result.AsSpan().IndexOf("/Game/JBM/"u8)<0,"Unexpected external JBM reference");
        return result;
    }
    public static void Run(string work,string code,DefaultFileProvider src,DefaultFileProvider donor,DefaultFileProvider? output,string? toc){
        var raw=Path.Combine(work,"raw");
        using var manifest=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(raw,"manifest.json")));
        var chunks=manifest.RootElement.GetProperty("chunk_paths").EnumerateObject().ToDictionary(e=>e.Value.GetString()!,e=>e.Name);
        Dictionary<string,string> pairs=new();
        if(code=="FighterTorso"){
            foreach(var body in new[]{"Female","Male"}){
                char s=body[0];
                pairs[$"/Game/Mods/TikoOSRS/Armour/FighterTorso/{s}_MED/SK_{s}_MED_BODY_FighterTorso"]=
                    $"/Game/JBM/Providers/v1/{body}/Armor/JACFighter/v1/SK_{s}_MED_BODY_JACFighter";
            }
        }else{
            using var info=JsonDocument.Parse(File.ReadAllBytes(Path.Combine(work,"assets.json")));
            pairs=info.RootElement.GetProperty("meshes").Deserialize<Dictionary<string,string>>()!;
        }
        Require(pairs.Count>=2 && pairs.Count%2==0 && pairs.Count<=(code=="FighterTorso"?2:code=="Ahrims"?12:code=="MetalArmour"||code=="DragonArmour"?6:4),"Incomplete replacement map");
        var policies=new List<MaterialFit.Policy>();
        var hideFile=Path.Combine(work,"hide-hair.json");
        var hide=File.Exists(hideFile)?JsonSerializer.Deserialize<string[]>(File.ReadAllText(hideFile))!:Array.Empty<string>();
        Require(hide.All(pairs.ContainsKey),"Invalid hair selection");
        var comparisons=new List<object>();
        foreach(var (key,value) in pairs){
            Require(Regex.IsMatch(key,@"^/Game/Mods/TikoOSRS/Armour/\w+/[FM]_MED/SK_[FM]_MED_(BODY|LEGS|HEAD)_\w+$") &&
                value.StartsWith("/Game/JBM/Providers/v1/"),"Invalid replacement path");
            string k="RSDragonwilds/Content/"+key[6..],d="RSDragonwilds/Content/"+value[6..];
            string chunk=chunks["../../../"+k+".uasset"];
            Require(Regex.IsMatch(chunk,"^[a-f0-9]{16}00000001$"),"Invalid mesh chunk");
            var path=Path.Combine(raw,"chunks",chunk);
            var original=src.Files[k+".uasset"].Read();
            var converted=donor.Files[d+".uasset"].Read();
            var patched=Replace(original,converted,Path.GetFileName(key),key);
            if(output==null){
                Require(File.ReadAllBytes(path).SequenceEqual(original),"Unexpected source mesh bytes");
                File.WriteAllBytes(path,patched);
                continue;
            }
            Require(output.Files[k+".uasset"].Read().SequenceEqual(patched),"Incorrect replacement bytes");
            var old=src.LoadPackageObject<USkeletalMesh>(k);
            var actual=output.LoadPackageObject<USkeletalMesh>(k);
            var target=donor.LoadPackageObject<USkeletalMesh>(d);
            var policy=MaterialFit.Analyze(old,hide.Contains(key));
            policies.Add(policy);
            comparisons.Add(new {policy,original=MeshReport.Describe(old),converted=MeshReport.Describe(actual)});
            var pkg=(IoPackage)output.LoadPackage(k);
            Require(pkg.Name==key && actual.Name==old.Name && actual.Skeleton!.ResolvedObject!.GetPathName()==old.Skeleton!.ResolvedObject!.GetPathName(),"Wrong mesh identity or skeleton");
            string[] Slots(USkeletalMesh mesh)=>mesh.SkeletalMaterials.Select(m=>m.MaterialInterface!.ResolvedObject!.GetPathName()).ToArray();
            Require(Slots(actual).SequenceEqual(Slots(old)),"Material binding changed "+key);
            var lod=actual.LODModels!.Single();
            Require(Proof.Points(lod).SequenceEqual(Proof.Points(target.LODModels!.Single()))&&
                Proof.Faces(lod).SequenceEqual(Proof.Faces(old.LODModels!.Single())),"Neutral geometry changed");
            string[] Targets(USkeletalMesh m)=>m.MorphTargets!.Select(x=>x.ResolvedObject!.Name.Text).ToArray();
            var targets=Targets(actual);
            Require(targets.Length>0&&targets.SequenceEqual(Targets(target))&&
                lod.MorphTargetVertexInfoBuffers!.BatchesPerMorph.SequenceEqual(target.LODModels!.Single().MorphTargetVertexInfoBuffers!.BatchesPerMorph),"Morph mismatch");
            var joints=target.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text).Where(n=>n.StartsWith("JBBB_")).ToArray();
            Require(actual.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text).SequenceEqual(target.ReferenceSkeleton.FinalRefBoneInfo.Select(b=>b.Name.Text)),"Changed bone list");
            if(joints.Length>0)Require(ArmourMotion.Weights(actual,joints).SequenceEqual(ArmourMotion.Weights(target,joints)),"Motion binding mismatch");
            foreach(var entry in pkg.ImportMap.Where(e=>e.IsPackageImport)){
                var link=entry.AsPackageImportRef;
                var dep=pkg.ImportedPackages.Value[link.ImportedPackageIndex];
                Require(dep!=null&&dep.ExportMap.Any(x=>x.PublicExportHash==pkg.ImportedPublicExportHashes![link.ImportedPublicExportHashIndex]),"Import failed "+key);
            }
        }
        if(output!=null)MaterialFit.Write(Path.ChangeExtension(toc!,".jbmfit"),toc!,policies);
        if(output!=null)MeshReport.Save(work,comparisons,"replacement.json");
        Console.WriteLine($"{code} — {pairs.Count} mesh replacements "+(output==null?"prepared":"verified"));
    }
}
