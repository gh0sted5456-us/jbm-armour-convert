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
        "JBM_S_NoBstFull_L",
        "JBM_S_NoBstFull_R",
        "JBM_S_NoBstLift_L",
        "JBM_S_NoBstLift_R",
        "JBM_S_NoBstProj_L",
        "JBM_S_NoBstProj_R",
        "JBM_S_NoBstSpc_L",
        "JBM_S_NoBstSpc_R",
        "JBM_S_NoBstVol_L",
        "JBM_S_NoBstVol_R",
        "JBM_S_NoBstWid_L",
        "JBM_S_NoBstWid_R",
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

    static readonly HashSet<string> MaleBreastMorphs = new(StringComparer.Ordinal) {
        "JBM_F_BreastVolume",
        "JBM_F_BreastWidth",
        "JBM_F_BreastProjection",
        "JBM_F_BreastLift",
        "JBM_F_BreastSpacing",
        "JBM_F_BreastFullness",
        "JBBB_BreastFacingAngle",
        "JBBB_BreastVolumeBalance",
        "JBBB_BreastLiftBalance",
    };

    static readonly HashSet<string> CancelMorphs = new(StringComparer.Ordinal) {
        "JBM_S_NoBstVol_L", "JBM_S_NoBstVol_R",
        "JBM_S_NoBstWid_L", "JBM_S_NoBstWid_R",
        "JBM_S_NoBstProj_L", "JBM_S_NoBstProj_R",
        "JBM_S_NoBstLift_L", "JBM_S_NoBstLift_R",
        "JBM_S_NoBstSpc_L", "JBM_S_NoBstSpc_R",
        "JBM_S_NoBstFull_L", "JBM_S_NoBstFull_R",
    };

    public static void Apply(string morphName, char sex, RegionWeights[] weights, V[] movement) {
        bool chest = TorsoNoArm.Contains(morphName) || (sex == 'M' && MaleBreastMorphs.Contains(morphName));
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

    // M465/M470/M478/M480 cross-body chest, per-side breast cancel, male true-breast, and groin SculptControls morph specs
    // (UE axis: +X=Left, -X=Right, +Y=Front, +Z=Up).
    // - FlatChestLeft/Right (F): M478 V4b (sigma=2.0, flat_y_ceiling envelope, side-boob pull-in, hard +0.95cm zero-bleed clearance floor).
    // - MaleBreastsLeft/Right + 9 JBM breast morphs + 12 NoBst* cancels (M): M480 (sigma=2.4, hard male breast zero-bleed clearance floor).
    // - FemaleGroin + Female GB_Bulge (F): M480 (sigma=2.5, maxDist=14.0, hard female pelvis/bulge zero-bleed clearance floor).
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
        float AncYLo,
        float DropSq);

    const float M465TaperStart = 5.5f;
    const float M478DropSq = 0.012f * 0.012f; // 0.000144 cm^2

    static readonly (float Z, float Val)[] V4bKnots = [
        (122.0f, 10.15f), (125.0f, 9.85f), (128.5f, 9.25f), (132.5f, 8.65f), (136.5f, 8.15f),
        (140.5f,  7.60f), (144.0f, 6.85f), (147.5f, 5.70f), (150.5f, 4.45f), (152.5f, 3.10f),
    ];
    static readonly (float Z, float Val)[] V4bWKnots = [
        (122.0f, 12.4f), (127.0f, 12.7f), (132.0f, 13.0f), (137.5f, 13.4f),
        (142.5f, 13.8f), (146.5f, 13.7f), (150.0f, 13.4f), (152.5f, 13.0f),
    ];

    static float SmoothF(float e0, float e1, float x) {
        float t = Math.Clamp((x - e0) / (e1 - e0), 0f, 1f);
        return t * t * (3f - 2f * t);
    }

    static float InterpTable((float Z, float Val)[] tbl, float z) {
        if (z <= tbl[0].Z) return tbl[0].Val;
        if (z >= tbl[^1].Z) return tbl[^1].Val;
        for (int i = 0; i < tbl.Length - 1; i++) {
            if (tbl[i].Z <= z && z <= tbl[i + 1].Z) {
                float t = (z - tbl[i].Z) / (tbl[i + 1].Z - tbl[i].Z);
                return tbl[i].Val + t * (tbl[i + 1].Val - tbl[i].Val);
            }
        }
        return tbl[^1].Val;
    }

    static float SideWeight(float x, bool isPosX) {
        float s = SmoothF(-1.8f, 1.8f, x);
        return isPosX ? s : (1f - s);
    }

    static float V4bArmorRegionWeight(float x, float y, float z) {
        float ax = MathF.Abs(x);
        if (z < 122.0f || z > 151.5f || y < 0.0f || ax > 17.5f) return 0f;
        if (ax > 15.0f && z < 143.0f) return 0f;
        float wzLo = SmoothF(122.0f, 126.5f, z);
        float wzHi = 1f - SmoothF(147.0f, 151.5f, z);
        float wy = SmoothF(0.0f, 2.2f, y);
        float wx = 1f - SmoothF(12.2f, 16.8f, ax);
        return wzLo * wzHi * wy * wx;
    }

    static float V4bFlatYCeiling(float x, float z, float clothMargin) {
        float yc = InterpTable(V4bKnots, z) + clothMargin;
        float xr = InterpTable(V4bWKnots, z) + clothMargin * 0.85f;
        float u = MathF.Min(1f, MathF.Abs(x) / MathF.Max(xr, 1f));
        return yc * MathF.Pow(MathF.Max(0f, 1f - u * u * u), 0.46f);
    }

    static float V4bMeasureClothMargin(V[] pts) {
        var ys = new List<float>();
        for (int i = 0; i < pts.Length; i++) {
            var p = pts[i];
            if (p.Z >= 120.5f && p.Z <= 124.5f && MathF.Abs(p.X) <= 8.5f && p.Y > 4.0f)
                ys.Add(p.Y);
        }
        if (ys.Count < 4) return 1.05f;
        ys.Sort();
        float med = ys[(int)(ys.Count * 0.65f)];
        return Math.Clamp(med - 10.10f, 0.95f, 2.80f);
    }

    static float M480MeasureMaleClothMargin(V[] pts) {
        var ys = new List<float>();
        for (int i = 0; i < pts.Length; i++) {
            var p = pts[i];
            if (p.Z >= 120.5f && p.Z <= 125.0f && MathF.Abs(p.X) <= 9.0f && p.Y > 4.0f)
                ys.Add(p.Y);
        }
        if (ys.Count < 4) return 1.05f;
        ys.Sort();
        float med = ys[(int)(ys.Count * 0.65f)];
        return Math.Clamp(med - 11.40f, 0.95f, 2.60f);
    }

    static float M480MeasureFemPelvisMargin(V[] pts) {
        var ys = new List<float>();
        for (int i = 0; i < pts.Length; i++) {
            var p = pts[i];
            if (p.Z >= 96.0f && p.Z <= 102.0f && MathF.Abs(p.X) <= 6.5f && p.Y > 2.0f)
                ys.Add(p.Y);
        }
        if (ys.Count < 4) return 0.95f;
        ys.Sort();
        float med = ys[(int)(ys.Count * 0.65f)];
        return Math.Clamp(med - 6.80f, 0.90f, 2.40f);
    }

    static float MaxSurfaceY(V[] pts, float qx, float qz, float radius) {
        float best = -999f;
        float r2 = radius * radius;
        for (int i = 0; i < pts.Length; i++) {
            float dx = qx - pts[i].X, dz = qz - pts[i].Z;
            if (dx * dx + dz * dz <= r2 && pts[i].Y > best)
                best = pts[i].Y;
        }
        return best;
    }

    static readonly M465Spec FlatChestSpec    = new('F', 2.0f, 11.5f, 10, 120.5f, 153.5f, 19.5f, -0.5f, 121.0f, 152.5f, 17.5f, -0.5f, M478DropSq);
    static readonly M465Spec FemaleCancelSpec = new('F', 2.2f, 11.0f, 10, 122.0f, 152.5f, 19.0f, -0.5f, 124.0f, 151.0f, 17.5f,  0.0f, M478DropSq);
    static readonly M465Spec MaleChestSpec    = new('M', 2.4f, 12.0f, 10, 119.5f, 154.5f, 19.5f, -0.5f, 120.0f, 154.0f, 18.0f,  0.0f, M478DropSq);
    static readonly M465Spec FemaleGroinSpec  = new('F', 2.5f, 14.0f, 10,  74.0f, 108.0f, 16.0f, -3.0f,  76.0f, 106.0f, 15.0f, -2.0f, M478DropSq);
    static readonly M465Spec MaleGroinSpec    = new('M', 2.6f, 15.0f, 10,  74.0f, 108.0f, 16.0f, -3.0f,  76.0f, 106.0f, 15.0f, -2.0f, M478DropSq);

    public static bool TryGetM465Spec(string morphName, char sex, out M465Spec spec) {
        if (sex == 'F') {
            if (morphName is "JBM_S_FlatChestLeft" or "JBM_S_FlatChestRight") { spec = FlatChestSpec; return true; }
            if (morphName is "JBM_S_FemaleGroin" or "GB_Bulge") { spec = FemaleGroinSpec; return true; }
            if (CancelMorphs.Contains(morphName)) { spec = FemaleCancelSpec; return true; }
        } else if (sex == 'M') {
            if (morphName is "JBM_S_MaleBreastsLeft" or "JBM_S_MaleBreastsRight" || MaleBreastMorphs.Contains(morphName) || CancelMorphs.Contains(morphName)) {
                spec = MaleChestSpec;
                return true;
            }
            if (morphName == "JBM_S_MaleFlatGroin") { spec = MaleGroinSpec; return true; }
        }
        spec = default;
        return false;
    }

    public static bool IsM465Morph(string morphName, char sex) => TryGetM465Spec(morphName, sex, out _);

    public static bool TryTransferM465(
        string morphName,
        char sex,
        V[] refPoints,
        V[] refField,
        V[] targetPoints,
        RegionWeights[]? regions,
        out V[] movement,
        IReadOnlyDictionary<string, V[]>? allMorphs = null) {
        movement = [];
        if (!TryGetM465Spec(morphName, sex, out var sp)) return false;
        if (refPoints.Length != refField.Length || targetPoints.Length == 0) return false;

        bool isFlatChest = sex == 'F' && morphName is "JBM_S_FlatChestLeft" or "JBM_S_FlatChestRight";
        bool isLeftSide = morphName == "JBM_S_FlatChestLeft";
        bool isMaleBreasts = sex == 'M' && morphName is "JBM_S_MaleBreastsLeft" or "JBM_S_MaleBreastsRight";
        bool isMaleLeft = morphName == "JBM_S_MaleBreastsLeft";
        bool isFemGroin = sex == 'F' && morphName == "JBM_S_FemaleGroin";
        bool isFemBulge = sex == 'F' && morphName == "GB_Bulge";

        // Paired morph lookup for M478 FlatChest V4b, M480 MaleBreasts clearance, and M480 Female GB_Bulge clearance
        V[]? pairedField = null;
        if (allMorphs != null) {
            string? pairName = isFlatChest ? (isLeftSide ? "JBM_S_FlatChestRight" : "JBM_S_FlatChestLeft")
                : isMaleBreasts ? (isMaleLeft ? "JBM_S_MaleBreastsRight" : "JBM_S_MaleBreastsLeft")
                : isFemBulge ? "JBM_S_FemaleGroin"
                : null;
            if (pairName != null && allMorphs.TryGetValue(pairName, out var ob) && ob.Length == refPoints.Length)
                pairedField = ob;
        }

        // Deduplicate coincident render-mesh seam vertices so k_max=10 matches unique 5,110-vert body topology 1:1.
        var dedup = new Dictionary<(int, int, int), (V pos, V delta, V pair, int count)>();
        var bareV4List = isFlatChest ? new List<V>() : null;
        var bareMaleList = isMaleBreasts ? new List<V>() : null;
        var bareFGroinList = (isFemGroin || isFemBulge) ? new List<V>() : null;
        var bareFBulgeList = isFemBulge ? new List<V>() : null;
        for (int i = 0; i < refPoints.Length; i++) {
            var p = refPoints[i];
            var pairV = pairedField != null ? pairedField[i] : V.Zero;
            var primaryD = isFlatChest ? (refField[i] + pairV) : refField[i];
            if (isFlatChest) {
                var q = p + primaryD;
                if (q.Y > 0.0f && q.Z >= 120.0f && q.Z <= 154.0f && MathF.Abs(q.X) <= 18.0f)
                    bareV4List!.Add(q);
            } else if (isMaleBreasts) {
                var q = p + refField[i] + pairV;
                if (q.Y > 1.0f && q.Z >= 121.0f && q.Z <= 154.0f && MathF.Abs(q.X) <= 18.0f)
                    bareMaleList!.Add(q);
            } else if (isFemGroin || isFemBulge) {
                if (p.Y > 0.0f && p.Z >= 78.0f && p.Z <= 104.0f && MathF.Abs(p.X) <= 12.0f) {
                    var fg = isFemGroin ? refField[i] : pairV;
                    bareFGroinList!.Add(p + fg);
                    if (isFemBulge) bareFBulgeList!.Add(p + fg + refField[i]);
                }
            }
            if (p.Y <= sp.AncYLo || p.Z < sp.AncZLo || p.Z > sp.AncZHi || MathF.Abs(p.X) > sp.AncXHi) continue;
            var key = ((int)MathF.Round(p.X * 100f), (int)MathF.Round(p.Y * 100f), (int)MathF.Round(p.Z * 100f));
            if (dedup.TryGetValue(key, out var cur))
                dedup[key] = (cur.pos + p, cur.delta + primaryD, cur.pair + pairV, cur.count + 1);
            else
                dedup[key] = (p, primaryD, pairV, 1);
        }
        if (dedup.Count == 0) return false;

        var ancPos = new V[dedup.Count];
        var ancDel = new V[dedup.Count];
        var ancPair = (isMaleBreasts || isFemBulge) ? new V[dedup.Count] : null;
        int ai = 0;
        bool anyActive = false;
        foreach (var entry in dedup.Values) {
            float inv = 1f / entry.count;
            ancPos[ai] = entry.pos * inv;
            ancDel[ai] = entry.delta * inv;
            if (ancPair != null) ancPair[ai] = entry.pair * inv;
            if (ancDel[ai].LengthSquared() > sp.DropSq) anyActive = true;
            ai++;
        }
        if (!anyActive) return false;

        var bareV4 = bareV4List?.ToArray();
        var bareMale = bareMaleList?.ToArray();
        var bareFGroin = bareFGroinList?.ToArray();
        var bareFBulge = bareFBulgeList?.ToArray();
        float minClear = isFlatChest ? MathF.Max(0.95f, V4bMeasureClothMargin(targetPoints)) : 0f;
        float maleMargin = isMaleBreasts ? M480MeasureMaleClothMargin(targetPoints) : 0f;
        float femPelvisMargin = (isFemGroin || isFemBulge) ? M480MeasureFemPelvisMargin(targetPoints) : 0f;

        var result = new V[targetPoints.Length];
        float md2 = sp.MaxDist * sp.MaxDist;
        float inv2s2 = 1f / (2f * sp.Sigma * sp.Sigma);
        float taperDenom = MathF.Max(1e-4f, sp.MaxDist - M465TaperStart);
        int kMax = sp.KMax;
        float dropSq = sp.DropSq;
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
            double px = 0.0, py = 0.0, pz = 0.0;
            for (int j = 0; j < found; j++) {
                double w = Math.Exp(-bestD2[j] * inv2s2);
                wsum += w;
                int bi = bestIdx[j];
                var d = ancDel[bi];
                vx += w * d.X;
                vy += w * d.Y;
                vz += w * d.Z;
                if (ancPair != null) {
                    var pd = ancPair[bi];
                    px += w * pd.X;
                    py += w * pd.Y;
                    pz += w * pd.Z;
                }
            }
            if (wsum <= 1e-8) return localNz;
            double s = taper / wsum;
            float bx = (float)(vx * s), by = (float)(vy * s), bz = (float)(vz * s);

            if (isFlatChest) {
                float aw = V4bArmorRegionWeight(tp.X, tp.Y, tp.Z);
                if (aw > 0.02f) {
                    float qx = tp.X + bx, qy = tp.Y + by, qz = tp.Z + bz;
                    float sbZ = SmoothF(128.0f, 133.5f, tp.Z) * (1f - SmoothF(143.5f, 147.5f, tp.Z));
                    float sbX = SmoothF(8.0f, 11.5f, MathF.Abs(tp.X)) * (1f - SmoothF(15.2f, 17.2f, MathF.Abs(tp.X)));
                    if (sbZ * sbX > 0.01f)
                        qx = (MathF.Abs(qx) - 0.85f * sbZ * sbX * aw) * (tp.X >= 0f ? 1f : -1f);
                    float yCeil = V4bFlatYCeiling(qx, qz, minClear);
                    if (qy > yCeil)
                        qy += MathF.Min(1f, aw * 1.35f) * (yCeil - qy);
                    // Hard post-V4 bare-body clearance floor (>= +0.95cm zero-bleed guarantee!)
                    if (bareV4 != null && bareV4.Length > 0) {
                        float bareY = MaxSurfaceY(bareV4, qx, qz, 2.6f);
                        if (bareY > 0f && tp.Y > bareY) {
                            float yFloor = bareY + minClear;
                            if (qy < yFloor) qy = yFloor;
                        }
                    }
                    bx = qx - tp.X; by = qy - tp.Y; bz = qz - tp.Z;
                }
                float sw = SideWeight(tp.X, isLeftSide);
                bx *= sw; by *= sw; bz *= sw;
            } else if (isMaleBreasts && bareMale != null && bareMale.Length > 0 &&
                       tp.Y > 4.0f && tp.Z >= 126.0f && tp.Z <= 149.0f && MathF.Abs(tp.X) <= 15.0f) {
                // M480 hard zero-bleed clearance floor over true sculpted male breasts
                float ox = (float)(px * s), oy = (float)(py * s), oz = (float)(pz * s);
                float sumY = by + oy;
                if (sumY > 0.25f) {
                    float bareY = MaxSurfaceY(bareMale, tp.X + bx + ox, tp.Z + bz + oz, 2.5f);
                    if (bareY > -900f) {
                        float floorY = bareY + maleMargin;
                        if (tp.Y + sumY < floorY) {
                            float boost = floorY - (tp.Y + sumY);
                            float wl = SmoothF(-1.6f, 1.6f, tp.X);
                            by += boost * (isMaleLeft ? wl : (1f - wl));
                        }
                    }
                }
            } else if ((isFemGroin || isFemBulge) &&
                       tp.Y > 1.5f && tp.Z >= 80.0f && tp.Z <= 101.0f && MathF.Abs(tp.X) <= 10.0f) {
                // M480 hard zero-bleed clearance floor over FemaleGroin & Female GB_Bulge
                if (isFemGroin && by > 0.15f && bareFGroin != null && bareFGroin.Length > 0) {
                    float byG = MaxSurfaceY(bareFGroin, tp.X + bx, tp.Z + bz, 2.2f);
                    if (byG > -900f && tp.Y + by < byG + femPelvisMargin)
                        by = (byG + femPelvisMargin) - tp.Y;
                } else if (isFemBulge && by > 0.15f && bareFBulge != null && bareFBulge.Length > 0) {
                    float dgx = (float)(px * s), dgy = (float)(py * s), dgz = (float)(pz * s);
                    if (dgy > 0.15f && bareFGroin != null && bareFGroin.Length > 0) {
                        float byG = MaxSurfaceY(bareFGroin, tp.X + dgx, tp.Z + dgz, 2.2f);
                        if (byG > -900f && tp.Y + dgy < byG + femPelvisMargin)
                            dgy = (byG + femPelvisMargin) - tp.Y;
                    }
                    float byB = MaxSurfaceY(bareFBulge, tp.X + dgx + bx, tp.Z + dgz + bz, 2.2f);
                    if (byB > -900f && tp.Y + dgy + by < byB + femPelvisMargin)
                        by = (byB + femPelvisMargin) - (tp.Y + dgy);
                }
            }

            var outV = new V(bx, by, bz);
            if (outV.LengthSquared() > dropSq) {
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
                if (result[i].LengthSquared() <= dropSq) result[i] = V.Zero;
                else after++;
            }
            if (after == 0) return false;
        }
        movement = result;
        return true;
    }
}
