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
        "JBM_S_FlatChestLeft",
        "JBM_S_FlatChestRight",
        "JBM_S_Hunchback",
        "JBM_S_MaleBreastsLeft",
        "JBM_S_MaleBreastsRight",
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

    // M465 cross-body chest & groin additive SculptControls morph specs (UE axis: +X=Left, -X=Right, +Y=Front, +Z=Up).
    // Uses Gaussian KNN + bounding-box isolation + linear distance taper (5.5..maxDist cm) + 0.015 cm drop threshold,
    // gracefully pruning all-zero garments (e.g. FallenHoplite / NecromancerRobes legs).
    public readonly record struct M465Spec(
        char Sex,
        float Sigma,
        float MaxDist,
        int KMax,
        float ZLo,
        float ZHi,
        float XHi,
        float YLo,
        float AncZLo,
        float AncZHi,
        float AncXHi,
        float AncYLo);

    const float M465TaperStart = 5.5f;
    const float M465DropSq = 0.015f * 0.015f; // 0.000225 cm^2

    static readonly Dictionary<string, M465Spec> M465Specs = new(StringComparer.Ordinal) {
        ["JBM_S_FlatChestLeft"]    = new('F', 2.5f, 12.0f, 10, 121.0f, 153.0f, 20.5f,  0.0f, 122.0f, 152.0f, 20.0f,  0.5f),
        ["JBM_S_FlatChestRight"]   = new('F', 2.5f, 12.0f, 10, 121.0f, 153.0f, 20.5f,  0.0f, 122.0f, 152.0f, 20.0f,  0.5f),
        ["JBM_S_MaleBreastsLeft"]  = new('M', 2.5f, 12.0f, 10, 121.0f, 153.0f, 20.5f,  0.0f, 122.0f, 152.0f, 20.0f,  0.5f),
        ["JBM_S_MaleBreastsRight"] = new('M', 2.5f, 12.0f, 10, 121.0f, 153.0f, 20.5f,  0.0f, 122.0f, 152.0f, 20.0f,  0.5f),
        ["JBM_S_MaleFlatGroin"]    = new('M', 2.6f, 15.0f, 10,  74.0f, 108.0f, 16.0f, -3.0f,  78.0f, 106.0f, 14.0f, -1.5f),
        ["JBM_S_FemaleGroin"]      = new('F', 2.6f, 15.0f, 10,  74.0f, 108.0f, 16.0f, -3.0f,  78.0f, 106.0f, 14.0f, -1.5f),
    };

    public static bool IsM465Morph(string morphName) => M465Specs.ContainsKey(morphName);

    public static bool TryTransferM465(
        string morphName,
        char sex,
        V[] refPoints,
        V[] refField,
        V[] targetPoints,
        RegionWeights[]? regions,
        out V[] movement) {
        movement = [];
        if (!M465Specs.TryGetValue(morphName, out var sp) || sp.Sex != sex) return false;
        if (refPoints.Length != refField.Length || targetPoints.Length == 0) return false;

        // Deduplicate coincident render-mesh seam vertices so k_max=10 matches unique 5,110-vert body topology 1:1.
        var dedup = new Dictionary<(int, int, int), (V pos, V delta, int count)>();
        for (int i = 0; i < refPoints.Length; i++) {
            var p = refPoints[i];
            if (p.Y <= sp.AncYLo || p.Z < sp.AncZLo || p.Z > sp.AncZHi || MathF.Abs(p.X) > sp.AncXHi) continue;
            var key = ((int)MathF.Round(p.X * 100f), (int)MathF.Round(p.Y * 100f), (int)MathF.Round(p.Z * 100f));
            if (dedup.TryGetValue(key, out var cur))
                dedup[key] = (cur.pos + p, cur.delta + refField[i], cur.count + 1);
            else
                dedup[key] = (p, refField[i], 1);
        }
        if (dedup.Count == 0) return false;

        var ancPos = new V[dedup.Count];
        var ancDel = new V[dedup.Count];
        int ai = 0;
        bool anyActive = false;
        foreach (var entry in dedup.Values) {
            float inv = 1f / entry.count;
            ancPos[ai] = entry.pos * inv;
            ancDel[ai] = entry.delta * inv;
            if (ancDel[ai].LengthSquared() > M465DropSq) anyActive = true;
            ai++;
        }
        if (!anyActive) return false;

        var result = new V[targetPoints.Length];
        float md2 = sp.MaxDist * sp.MaxDist;
        float inv2s2 = 1f / (2f * sp.Sigma * sp.Sigma);
        float taperDenom = MathF.Max(1e-4f, sp.MaxDist - M465TaperStart);
        int kMax = sp.KMax;
        int nonZero = 0;

        Parallel.For(0, targetPoints.Length, () => 0, (i, _, localNz) => {
            var tp = targetPoints[i];
            if (tp.Y < sp.YLo || tp.Z < sp.ZLo || tp.Z > sp.ZHi || MathF.Abs(tp.X) > sp.XHi) return localNz;

            Span<float> bestD2 = stackalloc float[10];
            Span<int> bestIdx = stackalloc int[10];
            int found = 0;
            float worstD2 = md2;
            int worstSlot = 0;

            for (int a = 0; a < ancPos.Length; a++) {
                float d2 = V.DistanceSquared(tp, ancPos[a]);
                if (d2 > md2) continue;
                if (found < kMax) {
                    bestD2[found] = d2;
                    bestIdx[found] = a;
                    found++;
                    if (found == kMax) {
                        worstD2 = bestD2[0];
                        worstSlot = 0;
                        for (int j = 1; j < kMax; j++) {
                            if (bestD2[j] > worstD2) { worstD2 = bestD2[j]; worstSlot = j; }
                        }
                    }
                } else if (d2 < worstD2) {
                    bestD2[worstSlot] = d2;
                    bestIdx[worstSlot] = a;
                    worstD2 = bestD2[0];
                    worstSlot = 0;
                    for (int j = 1; j < kMax; j++) {
                        if (bestD2[j] > worstD2) { worstD2 = bestD2[j]; worstSlot = j; }
                    }
                }
            }
            if (found == 0) return localNz;

            float minD2 = bestD2[0];
            for (int j = 1; j < found; j++) if (bestD2[j] < minD2) minD2 = bestD2[j];
            float minD = MathF.Sqrt(minD2);
            float taper = minD <= M465TaperStart ? 1f : MathF.Max(0f, 1f - (minD - M465TaperStart) / taperDenom);
            if (taper <= 0f) return localNz;

            double wsum = 0.0, vx = 0.0, vy = 0.0, vz = 0.0;
            for (int j = 0; j < found; j++) {
                double w = Math.Exp(-bestD2[j] * inv2s2);
                wsum += w;
                var d = ancDel[bestIdx[j]];
                vx += w * d.X;
                vy += w * d.Y;
                vz += w * d.Z;
            }
            if (wsum <= 1e-8) return localNz;
            double s = taper / wsum;
            var outV = new V((float)(vx * s), (float)(vy * s), (float)(vz * s));
            if (outV.LengthSquared() > M465DropSq) {
                result[i] = outV;
                return localNz + 1;
            }
            return localNz;
        }, localNz => Interlocked.Add(ref nonZero, localNz));

        if (nonZero == 0) return false;
        if (regions != null) {
            Apply(morphName, sex, regions, result);
            int after = 0;
            for (int i = 0; i < result.Length; i++) {
                if (result[i].LengthSquared() <= M465DropSq) result[i] = V.Zero;
                else after++;
            }
            if (after == 0) return false;
        }
        movement = result;
        return true;
    }
}
