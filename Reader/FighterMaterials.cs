using CUE4Parse.FileProvider;
using CUE4Parse.UE4.Assets;
using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using CUE4Parse.UE4.Assets.Exports.Texture;
using static Program;

static class FighterMaterials {
    // Always read from the supplied pair. A private fixture must never mask a missing runtime dependency.
    public static bool Check(DefaultFileProvider p) {
        const string root="RSDragonwilds/Content/";
        const string tiko=root+"Mods/TikoOSRS/";
        const string armor=tiko+"Armour/FighterTorso/";
        const string parent="M_TikoArmour";
        string[] parts=["Torso","BGloves"];
        var candidate=p.MountedVfs.Single(x=>Path.GetFileName(x.Name)=="JACFighter_P.utoc").Files;
        var original=p.MountedVfs.Single(x=>Path.GetFileName(x.Name)=="TikoOSRS_FighterTorso.utoc").Files;
        Require(candidate.Count(k=>k.Key.EndsWith(".uasset"))==4,"Expected two wearable records and two meshes.");
        Require(!original.Keys.Any(candidate.ContainsKey),"The conversion overrides an original asset.");

        void Texture(string key){
            Require(original.ContainsKey(key+".uasset"),"Missing original texture "+key);
            var mip=p.LoadPackageObject<UTexture2D>(key).GetFirstMip();
            Require(mip?.BulkData?.Data?.Length>0,"Unreadable top mip "+key);
        }
        Texture(tiko+"Icons/T_Icon_TikoOSRS_FighterTorso");
        foreach(string body in new[]{"Female","Male"}){
            char sex=body[0];
            var path=root+$"JBM/Providers/v1/{body}/Armor/JACFighter/v1/SK_{sex}_MED_BODY_JACFighter";
            Require(candidate.ContainsKey(path+".uasset"),"Missing converted mesh "+path);
            var mesh=p.LoadPackageObject<USkeletalMesh>(path);
            var src=p.LoadPackageObject<USkeletalMesh>(armor+$"{sex}_MED/SK_{sex}_MED_BODY_FighterTorso");
            string[] Slots(USkeletalMesh sk)=>sk.SkeletalMaterials.Select(m=>m.MaterialInterface?.ResolvedObject?.GetPathName()??"").ToArray();
            Require(Slots(mesh).SequenceEqual(Slots(src))&&Slots(mesh).SequenceEqual(parts.Select(s=>
                $"/Game/Mods/TikoOSRS/Armour/FighterTorso/Materials/MI_FighterTorso_{s}.MI_FighterTorso_{s}")),
                "Torso or glove material changed or unresolved.");
            Texture(armor+$"{sex}_MED/T_{sex}_BODY_FighterTorso_BM");
        }
        foreach(var part in parts){
            var key=armor+"Materials/MI_FighterTorso_"+part;
            Require(original.ContainsKey(key+".uasset"),"Missing material instance "+key);
            var package=(IoPackage)p.LoadPackage(key);
            var links=package.ImportedPackages.Value.Select(x=>x?.Name).ToHashSet();
            Require(links.Contains("/Game/Mods/TikoOSRS/Materials/"+parent),"Missing Tiko armour parent");
            foreach(var channel in new[]{"D","N","ORM"}){
                var texture="Armour/FighterTorso/Textures/T_FighterTorso_"+part+"_"+channel;
                Require(links.Contains("/Game/Mods/TikoOSRS/"+texture),"Missing texture link "+texture);
                Texture(tiko+texture);
            }
        }
        var material=p.LoadPackage(tiko+"Materials/"+parent).GetExports().Single(o=>o.Name==parent);
        bool usage=material.Properties.Any(t=>t.Name.Text=="bUsedWithMorphTargets");
        Console.WriteLine("Both original material slots, parent, six texture maps, two masks and icon resolved.");
        if(!usage)Console.WriteLine("Warning: M_TikoArmour has no explicit morph usage. Test for material fallback in game.");
        return usage;
    }
}
