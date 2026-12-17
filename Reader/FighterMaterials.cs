using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using static Program;

static class FighterMaterials {
    // Always read from the supplied pair. A private fixture must never mask a missing runtime dependency.
    public static bool Check(DefaultFileProvider p,bool standalone=false,DefaultFileProvider? baseline=null) {
        const string root="RSDragonwilds/Content/";
        string tiko=root+Fighter.Assets(standalone);
        string game="/Game/"+Fighter.Assets(standalone);
        string armor=tiko+"Armour/FighterTorso/";
        const string parent="M_TikoArmour";
        string[] parts=["Torso","BGloves"];
        string name=standalone?"JACFighterStandalone_P.utoc":"JACFighter_P.utoc";
        var candidate=p.MountedVfs.Single(x=>Path.GetFileName(x.Name)==name).Files;
        var assets=standalone?candidate:p.MountedVfs.Single(x=>Path.GetFileName(x.Name)=="TikoOSRS_FighterTorso.utoc").Files;
        Require(candidate.Count(k=>k.Key.EndsWith(".uasset"))==(standalone?17:4),"Unexpected Fighter package inventory.");
        if(standalone){
            Require(!p.Files.ContainsKey(root+Fighter.Original+"Materials/"+parent+".uasset"),"Original Fighter package present in standalone test");
            var relocated=candidate.Keys.Where(k=>k.StartsWith(tiko)).ToArray();
            Require(relocated.Count(k=>k.EndsWith(".uasset"))==13&&relocated.Count(k=>k.EndsWith(".ubulk"))==8,"Incomplete local material set");
            foreach(var path in candidate.Keys.Where(k=>k.EndsWith(".uasset"))){
                var data=candidate[path].Read();
                Require(data.AsSpan().IndexOf("/Game/Mods/TikoOSRS/"u8)<0,"Stale original path in "+path);
            }
            if(baseline!=null){
                // Only headers and package references may differ. Preserve all cooked mip,
                // shader and material payloads, including external bulk data.
                foreach(var path in relocated){
                    var src=baseline.Files[path.Replace(tiko,root+Fighter.Original)].Read();
                    var dst=candidate[path].Read();
                    bool header=path.EndsWith(".uasset");
                    Require(src.AsSpan(header?BitConverter.ToInt32(src,4):0).SequenceEqual(
                        dst.AsSpan(header?BitConverter.ToInt32(dst,4):0)),"Changed cooked payload "+path);
                }
                Console.WriteLine("Standalone only. All 13 original asset payloads and 8 bulk streams match.");
            }
        }else Require(!assets.Keys.Any(candidate.ContainsKey),"The conversion overrides an original asset.");

        void Texture(string key){
            Require(assets.ContainsKey(key+".uasset"),"Missing original texture "+key);
            var mip=p.LoadPackageObject<UTexture2D>(key).GetFirstMip();
            Require(mip?.BulkData?.Data?.Length>0,"Unreadable top mip "+key);
        }
        Texture(tiko+"Icons/T_Icon_TikoOSRS_FighterTorso");
        foreach(string body in new[]{"Female","Male"}){
            char sex=body[0];
            var path=root+$"JBM/Providers/v1/{body}/Armor/JACFighter/v1/SK_{sex}_MED_BODY_JACFighter";
            Require(candidate.ContainsKey(path+".uasset"),"Missing converted mesh "+path);
            var mesh=p.LoadPackageObject<USkeletalMesh>(path);

            string[] Slots(USkeletalMesh sk)=>sk.SkeletalMaterials.Select(m=>m.MaterialInterface?.ResolvedObject?.GetPathName()??"").ToArray();
            Require(Slots(mesh).SequenceEqual(parts.Select(s=>
                $"{game}Armour/FighterTorso/Materials/MI_FighterTorso_{s}.MI_FighterTorso_{s}")),
                "Torso or glove material changed or unresolved.");
            Texture(armor+$"{sex}_MED/T_{sex}_BODY_FighterTorso_BM");
        }
        foreach(var part in parts){
            var key=armor+"Materials/MI_FighterTorso_"+part;
            Require(assets.ContainsKey(key+".uasset"),"Missing material instance "+key);
            var package=(IoPackage)p.LoadPackage(key);
            var links=package.ImportedPackages.Value.Select(x=>x?.Name).ToHashSet();
            Require(links.Contains(game+"Materials/"+parent),"Missing Tiko armour parent");
            foreach(var channel in new[]{"D","N","ORM"}){
                var texture="Armour/FighterTorso/Textures/T_FighterTorso_"+part+"_"+channel;
                Require(links.Contains(game+texture),"Missing texture link "+texture);
                Texture(tiko+texture);
            }
        }
        Texture(tiko+"Materials/T_TikoDefault_ORM");
        var material=p.LoadPackage(tiko+"Materials/"+parent).GetExports().Single(o=>o.Name==parent);
        bool usage=material.Properties.Any(t=>t.Name.Text=="bUsedWithMorphTargets");
        Console.WriteLine("Both original material slots, parent, six texture maps, two masks and icon resolved.");
        if(!usage)Console.WriteLine("Warning: M_TikoArmour has no explicit morph usage. Test for material fallback in game.");
        return usage;
    }
}
