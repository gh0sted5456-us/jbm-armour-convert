using CUE4Parse.UE4.Assets.Exports.SkeletalMesh;
using V = System.Numerics.Vector3;

// M429/M435/M438 bone-weight bleed isolation and radial thickness boosts.
// Applied once per vertex using the armour mesh's own cooked skin weights.
static class MorphRules {
    static readonly HashSet<string> ArmBones = new(StringComparer.OrdinalIgnoreCase) {
        "hand_l", "hand_r",
        "lowerarm_l", "lowerarm_r",
        "lowerarm_twist_01_l", "lowerarm_twist_01_r",
        "lowerarm_twist_02_l", "lowerarm_twist_02_r",
        "upperarm_l", "upperarm_r",
        "upperarm_twist_01_l", "upperarm_twist_01_r",
        "upperarm_twist_02_l", "upperarm_twist_02_r",
    };
    static readonly HashSet<string> UpperArmBones = new(StringComparer.OrdinalIgnoreCase) {
        "upperarm_l", "upperarm_r",
        "upperarm_twist_01_l", "upperarm_twist_01_r",
        "upperarm_twist_02_l", "upperarm_twist_02_r",
    };
    static readonly HashSet<string> ClavBones = new(StringComparer.OrdinalIgnoreCase) {
        "clavicle_l", "clavicle_r",
    };
    static readonly HashSet<string> TorsoBones = new(StringComparer.OrdinalIgnoreCase) {
        "pelvis", "spine_01", "spine_02", "spine_03", "spine_04", "spine_05",
    };

    static readonly HashSet<string> TorsoNoArm = new(StringComparer.Ordinal) {
        "GB_ChestDay",
        "JBBB_RibcageDepth",
        "JBBB_RibcageWidth",
        "JBBB_UpperBackThickness",
        "JBM_F_ChestDay",
        "JBM_S_Hunchback",
        "JBM_S_UpperBackFat",
    };
    static readonly HashSet<string> ArmNoTorso = new(StringComparer.Ordinal) {
        "GB_Biceps",
        "JBBB_Triceps",
        "JBM_F_Biceps",
    };
    static readonly HashSet<string> DeltMask = new(StringComparer.Ordinal) {
        "GB_DeltGains",
        "JBM_F_DeltGains",
        "JBM_S_FrontDelts",
        "JBM_S_RearDelts",
    };

    static readonly Dictionary<string, double> BoostMale = new(StringComparer.Ordinal) {
        ["JBBB_FingerThickness"] = 3.5,
        ["JBBB_AnkleWidth"] = 2.6,
        ["JBBB_KneeWidth"] = 2.2,
        ["JBBB_PalmThickness"] = 2.0,
        ["JBBB_PalmWidth"] = 1.8,
        ["JBBB_ForefootWidth"] = 1.6,
        ["JBBB_ShoulderSpan"] = 2.0,
    };
    static readonly Dictionary<string, double> BoostFemale = new(StringComparer.Ordinal) {
        ["JBBB_FingerThickness"] = 3.5,
        ["JBBB_AnkleWidth"] = 2.6,
        ["JBBB_KneeWidth"] = 2.2,
        ["JBBB_PalmThickness"] = 2.0,
        ["JBBB_PalmWidth"] = 1.8,
        ["JBBB_ForefootWidth"] = 1.6,
        ["JBBB_ShoulderSpan"] = 2.0,
        ["JBBB_Triceps"] = 1.75,
    };

    public readonly record struct RegionWeights(double Arm, double UpperArm, double Clav, double Torso);

    static double Smooth(double a, double b, double x) {
        double t = Math.Clamp((x - a) / (b - a), 0.0, 1.0);
        return t * t * (3.0 - 2.0 * t);
    }

    public static RegionWeights[] Sample(USkeletalMesh mesh, FStaticLODModel lod) {
        var bones = mesh.ReferenceSkeleton.FinalRefBoneInfo;
        var flags = new RegionWeights[bones.Length];
        for (int b = 0; b < bones.Length; b++) {
            string n = bones[b].Name.Text;
            flags[b] = new(
                ArmBones.Contains(n) ? 1.0 : 0.0,
                UpperArmBones.Contains(n) ? 1.0 : 0.0,
                ClavBones.Contains(n) ? 1.0 : 0.0,
                TorsoBones.Contains(n) ? 1.0 : 0.0
            );
        }
        var weights = new RegionWeights[lod.NumVertices];
        foreach (var s in lod.Sections!) {
            for (int v = (int)s.BaseVertexIndex; v < s.BaseVertexIndex + s.NumVertices; v++) {
                var inf = lod.VertexBufferGPUSkin.VertsFloat?[v].Infs ?? lod.VertexBufferGPUSkin.VertsHalf![v].Infs!;
                double arm = 0, upper = 0, clav = 0, torso = 0;
                double denom = inf.bUse16BitBoneWeight ? 65535.0 : 255.0;
                for (int k = 0; k < inf.BoneWeight!.Length; k++) {
                    if (inf.BoneWeight[k] == 0) continue;
                    int boneIdx = s.BoneMap[inf.BoneIndex![k]];
                    if ((uint)boneIdx >= (uint)flags.Length) continue;
                    double w = inf.BoneWeight[k] / denom;
                    var f = flags[boneIdx];
                    arm += f.Arm * w;
                    upper += f.UpperArm * w;
                    clav += f.Clav * w;
                    torso += f.Torso * w;
                }
                weights[v] = new(arm, upper, clav, torso);
            }
        }
        return weights;
    }

    public static void Apply(string morphName, char sex, RegionWeights[] weights, V[] movement) {
        bool chest = TorsoNoArm.Contains(morphName);
        bool arm = ArmNoTorso.Contains(morphName);
        bool delt = DeltMask.Contains(morphName);
        var boosts = sex == 'M' ? BoostMale : BoostFemale;
        bool hasGain = boosts.TryGetValue(morphName, out double gain);
        if (!hasGain) gain = 1.0;
        if (!chest && !arm && !delt && !hasGain) return;
        for (int i = 0; i < movement.Length; i++) {
            double scale = gain;
            if (chest) scale *= 1.0 - Smooth(0.06, 0.28, weights[i].Arm);
            else if (arm) scale *= Smooth(0.18, 0.48, weights[i].UpperArm);
            else if (delt) scale *= Smooth(0.15, 0.45, weights[i].UpperArm + 0.72 * weights[i].Clav);
            if (Math.Abs(scale - 1.0) > 1e-4 && movement[i].LengthSquared() > 1e-10f)
                movement[i] *= (float)scale;
        }
    }
}
