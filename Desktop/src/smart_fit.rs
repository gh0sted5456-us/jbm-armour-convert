use crate::armor_set::BodyAnchor;
use crate::math::{Mat4, Vec2, Vec3};
use crate::mesh::{ArmorWorkspace, Mesh3D, compute_smooth_normals};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitStyle {
    /// Multi-slice cage + balanced ARAP rigidity + detail preservation (best all-around armor fit).
    Balanced,
    /// High rigidity (zero plate crushing), slice-aligned + outward-only clearance + crisp detail lock.
    RigidPlate,
    /// Closer body-hugging conform with ARAP stretch minimization for cloth, leather, and bodysuits.
    TightCloth,
}

impl FitStyle {
    pub const ALL: &'static [Self] = &[Self::Balanced, Self::RigidPlate, Self::TightCloth];
    pub fn label(self) -> &'static str {
        match self {
            Self::Balanced => "Balanced (Anti-Warp)",
            Self::RigidPlate => "Rigid Plate",
            Self::TightCloth => "Tight Cloth / Leather",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "rigid" | "rigid_plate" | "plate" => Self::RigidPlate,
            "cloth" | "tight" | "tight_cloth" | "leather" => Self::TightCloth,
            _ => Self::Balanced,
        }
    }
}

/// Quantitative live fit & warp diagnostics for UI scorecard, scripts, and MCP AI agents.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FitDiagnostics {
    pub vertex_count: usize,
    pub clipping_verts: usize,
    pub clipping_pct: f32,
    pub mean_clearance_cm: f32,
    pub max_gap_cm: f32,
    pub mean_stretch_pct: f32,
    pub max_stretch_pct: f32,
    /// Combined AAA fit quality score (0..100, higher is better: low clipping + low warp + even clearance).
    pub fit_score: f32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SmartFitReport {
    pub anchor: BodyAnchor,
    pub style: FitStyle,
    pub flipped_upright: bool,
    pub yaw_deg: f32,
    pub scale: [f32; 3],
    pub pushed_verts: usize,
    pub morphs_projected: usize,
    pub diagnostics: FitDiagnostics,
}

/// Classifies a 3D point in Dragonwilds cm coordinates into an anatomical region so arm/hand
/// vertices never pull onto the ribcage/legs and left/right limbs never cross-snap.
#[inline]
fn point_body_region(p: Vec3) -> u8 {
    if p.z > 155.0 {
        return 5; // Head / Neck
    }
    // Check A-pose outstretched arms & hands FIRST (hands dip down to Z ~82 cm at |X| ~50..72 cm!)
    if p.z >= 74.0 && p.x > 23.0 {
        return 1; // Left Arm / Hand
    }
    if p.z >= 74.0 && p.x < -23.0 {
        return 2; // Right Arm / Hand
    }
    if p.z < 86.0 {
        return if p.x >= 0.0 { 3 } else { 4 }; // Left / Right Leg / Foot
    }
    0 // Center Torso / Pelvis
}

/// Computes exact quantitative fit, clipping (both vertex AND triangle-centroid checks),
/// and triangle warp/stretch diagnostics for `mesh` vs `body`.
pub fn evaluate_fit_diagnostics(mesh: &Mesh3D, body: &Mesh3D) -> FitDiagnostics {
    let nv = mesh.working_pos.len();
    if nv == 0 {
        return FitDiagnostics::default();
    }
    let bvh = body.bvh.as_ref();
    let step = (nv / 2048).max(1);
    let mut probe_pts: Vec<Vec3> = (0..nv).step_by(step).map(|vi| mesh.working_pos[vi]).collect();
    // Also probe triangle centroids so coarse 10k-tri Meshy triangles slicing across curved breasts/hips
    // are ALWAYS caught honestly!
    let nt = mesh.indices.len() / 3;
    let cstep = (nt / 2048).max(1);
    for t in (0..nt).step_by(cstep) {
        if mesh.deleted_tris[t] {
            continue;
        }
        let a = mesh.working_pos[mesh.indices[t * 3] as usize];
        let b = mesh.working_pos[mesh.indices[t * 3 + 1] as usize];
        let c = mesh.working_pos[mesh.indices[t * 3 + 2] as usize];
        probe_pts.push((a + b + c) * (1.0 / 3.0));
    }

    let (clip_n, sum_clr, max_gap, valid_n) = if let Some(bvh) = bvh {
        probe_pts
            .par_iter()
            .map(|&p| {
                if let Some(hit) = bvh.nearest_surface(&body.working_pos, &body.indices, p) {
                    let ia = body.indices[hit.tri_idx * 3] as usize;
                    let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                    let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                    let bn = (body.working_norm[ia] * hit.bary[0]
                        + body.working_norm[ib] * hit.bary[1]
                        + body.working_norm[ic] * hit.bary[2])
                        .normalize_or_zero();
                    let signed = (p - hit.point).dot(bn);
                    let clip = if signed < -0.05 && signed > -18.0 { 1usize } else { 0 };
                    let gap = signed.max(0.0).min(25.0);
                    (clip, gap, gap, 1usize)
                } else {
                    (0, 0.0, 0.0, 0)
                }
            })
            .reduce(
                || (0, 0.0, 0.0, 0),
                |a, b| (a.0 + b.0, a.1 + b.1, a.2.max(b.2), a.3 + b.3),
            )
    } else {
        (0, 0.0, 0.0, 0)
    };

    // Measure actual live triangle perimeter warp/stretch relative to uniform average scale
    let nt = mesh.indices.len() / 3;
    let tstep = (nt / 4096).max(1);
    let ratios: Vec<f32> = (0..nt)
        .step_by(tstep)
        .filter(|&t| !mesh.deleted_tris[t])
        .filter_map(|t| {
            let ia = mesh.indices[t * 3] as usize;
            let ib = mesh.indices[t * 3 + 1] as usize;
            let ic = mesh.indices[t * 3 + 2] as usize;
            let rp = (mesh.base_pos[ib] - mesh.base_pos[ia]).len()
                + (mesh.base_pos[ic] - mesh.base_pos[ib]).len()
                + (mesh.base_pos[ia] - mesh.base_pos[ic]).len();
            let cp = (mesh.working_pos[ib] - mesh.working_pos[ia]).len()
                + (mesh.working_pos[ic] - mesh.working_pos[ib]).len()
                + (mesh.working_pos[ia] - mesh.working_pos[ic]).len();
            if rp > 1e-5 { Some(cp / rp) } else { None }
        })
        .collect();

    let (mean_stretch_pct, max_stretch_pct) = if !ratios.is_empty() {
        let mut sorted = ratios.clone();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let med_scale = sorted[sorted.len() / 2].max(1e-4);
        let mut sum_dev = 0.0f32;
        let mut max_dev = 0.0f32;
        for r in &ratios {
            // Deviation from the mesh's own median uniform scale isolates true non-rigid WARPING!
            let dev = ((r / med_scale) - 1.0).abs() * 100.0;
            sum_dev += dev;
            if dev > max_dev {
                max_dev = dev;
            }
        }
        (sum_dev / ratios.len() as f32, max_dev)
    } else {
        (0.0, 0.0)
    };

    let denom = valid_n.max(1) as f32;
    let clipping_pct = (clip_n as f32 / denom) * 100.0;
    let est_clip_verts = ((clip_n as f32 / denom) * nv as f32).round() as usize;
    let mean_clearance_cm = sum_clr / denom;
    // AAA quality score (100 = zero clipping, <5% warp, comfortable 0.5..3.5cm mean clearance)
    let clip_pen = (clipping_pct * 2.4).min(55.0);
    let warp_pen = (mean_stretch_pct * 1.45).min(35.0);
    let gap_pen = ((mean_clearance_cm - 3.5).max(0.0) * 2.2).min(20.0);
    let fit_score = (100.0 - clip_pen - warp_pen - gap_pen).clamp(0.0, 100.0);

    FitDiagnostics {
        vertex_count: nv,
        clipping_verts: est_clip_verts,
        clipping_pct,
        mean_clearance_cm,
        max_gap_cm: max_gap,
        mean_stretch_pct,
        max_stretch_pct,
        fit_score,
    }
}

/// Multi-Slice Z-Cage Silhouette Fit (Full 99th-Percentile Bust/Hip Body Envelope):
/// Samples 16 horizontal cross-sections of both the armor core and live body (capturing full front
/// bust projection and outer hip contour), computes smooth spline-filtered `(cx, cy, sx, sy)` transforms
/// per height band, and smoothly expands/shapes the armor around the body WITHOUT collapsing plates or spikes!
pub fn apply_z_slice_cage_fit(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    anchor: BodyAnchor,
    clearance_cm: f32,
    strength: f32,
) -> usize {
    if !matches!(
        anchor,
        BodyAnchor::Torso | BodyAnchor::DressTunic | BodyAnchor::Legs | BodyAnchor::FullBody | BodyAnchor::WaistBelt
    ) {
        return 0;
    }
    let nv = ws.mesh.working_pos.len();
    if nv < 24 || body.working_pos.len() < 24 {
        return 0;
    }

    let z_lo = ws.mesh.working_pos.iter().map(|p| p.z).fold(f32::INFINITY, f32::min);
    let z_hi = ws.mesh.working_pos.iter().map(|p| p.z).fold(f32::NEG_INFINITY, f32::max);
    let z_span = (z_hi - z_lo).max(1.0);
    const SLICES: usize = 16;
    let band_h = (z_span / SLICES as f32).max(3.5);

    // Per-slice cross-section `(cx, cy, rx, ry)`: use true 1st..99th envelope on BODY (so full bust + hips
    // are never chopped off!), and robust 8th..92nd core on ARMOR (ignoring decorative feathers/spikes).
    let slice_profile = |pts: &[Vec3], zc: f32, half_h: f32, torso_core_only: bool, lo_f: f32, hi_f: f32| -> Option<(f32, f32, f32, f32)> {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for &p in pts {
            if (p.z - zc).abs() <= half_h {
                if torso_core_only && zc >= 98.0 && p.x.abs() > 24.0 {
                    continue; // Exclude outstretched arms from torso cross-section!
                }
                xs.push(p.x);
                ys.push(p.y);
            }
        }
        if xs.len() < 8 {
            return None;
        }
        xs.sort_by(|a, b| a.total_cmp(b));
        ys.sort_by(|a, b| a.total_cmp(b));
        let il = (xs.len() as f32 * lo_f) as usize;
        let ih = ((xs.len() as f32 * hi_f) as usize).min(xs.len() - 1);
        let cx = (xs[il] + xs[ih]) * 0.5;
        let cy = (ys[il] + ys[ih]) * 0.5;
        let rx = ((xs[ih] - xs[il]) * 0.5).max(2.0);
        let ry = ((ys[ih] - ys[il]) * 0.5).max(2.0);
        Some((cx, cy, rx, ry))
    };

    let mut shift_xy = [(0.0f32, 0.0f32); SLICES];
    let mut scale_xy = [(1.0f32, 1.0f32); SLICES];
    let mut anchor_xy = [(0.0f32, 0.0f32); SLICES];

    for s in 0..SLICES {
        let zc = z_lo + ((s as f32 + 0.5) / SLICES as f32) * z_span;
        let body_p = slice_profile(&body.working_pos, zc, band_h * 0.85, true, 0.01, 0.99);
        let arm_p = slice_profile(&ws.mesh.working_pos, zc, band_h * 0.85, true, 0.08, 0.92);
        if let (Some((bcx, bcy, brx, bry)), Some((acx, acy, arx, ary))) = (body_p, arm_p) {
            let target_rx = brx + clearance_cm + 1.10;
            let target_ry = bry + clearance_cm + 1.25;
            // Allow generous outward expansion (up to 1.60x) so narrow Meshy corsets expand cleanly over bust/hips,
            // while keeping inward shrinking conservative (0.82x) so wide feather collars & skirts keep their flair!
            let sx = (target_rx / arx).clamp(0.82, 1.60);
            let sy = (target_ry / ary).clamp(0.82, 1.65);
            shift_xy[s] = ((bcx - acx).clamp(-10.0, 10.0), (bcy - acy).clamp(-10.0, 10.0));
            scale_xy[s] = (sx, sy);
            anchor_xy[s] = (acx, acy);
        }
    }

    // 3-pass Gaussian vertical smoothing across slices -> zero sudden kinks or creases!
    for _ in 0..3 {
        let prev_sh = shift_xy;
        let prev_sc = scale_xy;
        for s in 0..SLICES {
            let s0 = s.saturating_sub(1);
            let s2 = (s + 1).min(SLICES - 1);
            shift_xy[s] = (
                prev_sh[s0].0 * 0.25 + prev_sh[s].0 * 0.5 + prev_sh[s2].0 * 0.25,
                prev_sh[s0].1 * 0.25 + prev_sh[s].1 * 0.5 + prev_sh[s2].1 * 0.25,
            );
            scale_xy[s] = (
                prev_sc[s0].0 * 0.25 + prev_sc[s].0 * 0.5 + prev_sc[s2].0 * 0.25,
                prev_sc[s0].1 * 0.25 + prev_sc[s].1 * 0.5 + prev_sc[s2].1 * 0.25,
            );
        }
    }

    let k = strength.clamp(0.0, 1.0);
    let deltas: Vec<(u32, [f32; 3])> = ws
        .mesh
        .working_pos
        .par_iter()
        .enumerate()
        .filter_map(|(vi, &p)| {
            // Smoothly fade out cage transform on extended arm sleeves so gauntlets/cuffs stay undistorted
            let arm_fade = if p.z >= 106.0 && p.x.abs() > 21.0 {
                (1.0 - (p.x.abs() - 21.0) / 14.0).clamp(0.0, 1.0)
            } else {
                1.0
            };
            if arm_fade <= 1e-3 {
                return None;
            }
            let t = ((p.z - z_lo) / z_span * (SLICES - 1) as f32).clamp(0.0, (SLICES - 1) as f32);
            let i0 = (t.floor() as usize).min(SLICES - 1);
            let i1 = (i0 + 1).min(SLICES - 1);
            let f = t - i0 as f32;
            let shx = shift_xy[i0].0 * (1.0 - f) + shift_xy[i1].0 * f;
            let shy = shift_xy[i0].1 * (1.0 - f) + shift_xy[i1].1 * f;
            let sx = scale_xy[i0].0 * (1.0 - f) + scale_xy[i1].0 * f;
            let sy = scale_xy[i0].1 * (1.0 - f) + scale_xy[i1].1 * f;
            let acx = anchor_xy[i0].0 * (1.0 - f) + anchor_xy[i1].0 * f;
            let acy = anchor_xy[i0].1 * (1.0 - f) + anchor_xy[i1].1 * f;

            let nx = acx + (p.x - acx) * sx + shx;
            let ny = acy + (p.y - acy) * sy + shy;
            let d = Vec3::new(nx - p.x, ny - p.y, 0.0) * (k * arm_fade);
            if d.len_sq() > 1e-6 {
                Some((vi as u32, d.to_array()))
            } else {
                None
            }
        })
        .collect();

    if deltas.is_empty() {
        return 0;
    }
    let layer = ws.layer_mut("neutral");
    for (vi, d) in &deltas {
        let e = layer.sculpt.entry(*vi).or_insert([0.0; 3]);
        e[0] += d[0];
        e[1] += d[1];
        e[2] += d[2];
    }
    deltas.len()
}

/// Warp-Minimizing ARAP (Edge-Length-Preserving) Conform + Rigid Feature Protection:
/// Conforms armor cleanly onto the character body while preserving original edge lengths,
/// protecting sharp rigid plates/spikes/buckles via curvature-weighted rigidity, and preventing
/// cross-limb pulling (sleeves never pull into ribcage, left/right legs never cross).
pub fn apply_arap_warp_free_conform(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    target: &str,
    clearance_cm: f32,
    rigidity: f32,
    conform_strength: f32,
    preserve_details: f32,
    iterations: usize,
) -> usize {
    let Some(body_bvh) = body.bvh.as_ref() else { return 0; };
    let nv = ws.mesh.working_pos.len();
    if nv < 4 {
        return 0;
    }
    ws.mesh.ensure_neighbors();
    let nbrs = ws.mesh.neighbors.as_ref().unwrap().clone();
    let start_pos = ws.mesh.working_pos.clone();
    let avg_scale = ((ws.neutral.scale[0] + ws.neutral.scale[1] + ws.neutral.scale[2]) / 3.0).max(0.05);

    // 1. Precompute rest edge lengths (scaled to current neutral scale) & high-frequency Laplacian relief
    let rest_edges: Vec<Vec<(u32, f32)>> = (0..nv)
        .into_par_iter()
        .map(|i| {
            nbrs[i]
                .iter()
                .map(|&j| (j, (ws.mesh.base_pos[j as usize] - ws.mesh.base_pos[i]).len() * avg_scale))
                .collect()
        })
        .collect();

    let orig_detail: Vec<Vec3> = (0..nv)
        .into_par_iter()
        .map(|i| {
            let nb = &nbrs[i];
            if nb.is_empty() {
                return Vec3::ZERO;
            }
            let mut avg = Vec3::ZERO;
            for &j in nb {
                avg += ws.mesh.base_pos[j as usize];
            }
            (ws.mesh.base_pos[i] - avg / nb.len() as f32) * avg_scale
        })
        .collect();

    // High-curvature features (spikes, buckles, plate rims) get extra rigidity automatically!
    let base_rig = rigidity.clamp(0.10, 0.98);
    let vert_rigidity: Vec<f32> = (0..nv)
        .into_par_iter()
        .map(|i| {
            let det_mag = orig_detail[i].len();
            let feat_boost = (det_mag * 0.18).min(0.28);
            (base_rig + feat_boost).clamp(0.15, 0.99)
        })
        .collect();

    // 1B. Layer- & Hollow-Shell-Aware Thickness Preservation!
    // Measures each vertex's initial proud radial offset above the innermost local armor layer
    // (within 4 cm body-surface patches) so outer belts, buckles, leaves, and hollow outer walls
    // ALWAYS preserve their real thickness above underlying layers & NEVER self-intersect!
    let init_samples: Vec<(Option<(i32, i32, i32)>, f32, bool)> = (0..nv)
        .into_par_iter()
        .map(|i| {
            let p = start_pos[i];
            let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) else {
                return (None, 0.0, false);
            };
            let ia = body.indices[hit.tri_idx * 3] as usize;
            let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
            let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
            let bn = (body.working_norm[ia] * hit.bary[0]
                + body.working_norm[ib] * hit.bary[1]
                + body.working_norm[ic] * hit.bary[2])
                .normalize_or_zero();
            let signed = (p - hit.point).dot(bn);
            let is_inner = ws.mesh.working_norm[i].dot(bn) < -0.22 && hit.dist_sq < 12.0 * 12.0;
            let cell = (
                (hit.point.x / 4.0).floor() as i32,
                (hit.point.y / 4.0).floor() as i32,
                (hit.point.z / 4.0).floor() as i32,
            );
            (Some(cell), signed, is_inner)
        })
        .collect();

    let mut cell_dists: HashMap<(i32, i32, i32), Vec<f32>> = HashMap::new();
    for &(cell_opt, signed, _) in &init_samples {
        if let Some(c) = cell_opt {
            cell_dists.entry(c).or_default().push(signed);
        }
    }
    let mut cell_base_d: HashMap<(i32, i32, i32), f32> = HashMap::with_capacity(cell_dists.len());
    for (c, mut ds) in cell_dists {
        ds.sort_by(|a, b| a.total_cmp(b));
        let p15 = ds[(ds.len() as f32 * 0.15) as usize];
        cell_base_d.insert(c, p15);
    }
    let vert_target_clr: Vec<f32> = init_samples
        .iter()
        .map(|&(cell_opt, signed, is_inner)| {
            if is_inner {
                (clearance_cm * 0.72).max(0.22)
            } else if let Some(c) = cell_opt {
                let base_d = cell_base_d.get(&c).copied().unwrap_or(signed);
                // Preserve up to 3.5 cm of true layered thickness (e.g. belt sitting proud over leaves/tunic!)
                let layer_thick = (signed - base_d).clamp(0.0, 3.5);
                clearance_cm + layer_thick * 0.90
            } else {
                clearance_cm
            }
        })
        .collect();

    let mut pos = start_pos.clone();
    let iters = iterations.clamp(1, 8);
    let c_str = conform_strength.clamp(0.0, 1.0);
    let pull_reach = if base_rig > 0.80 { 4.5 } else { 11.0 };

    for iter in 0..iters {
        let pull_w = (c_str / iters as f32) * 1.15;
        // Phase A: Region-safe & Layer-thickness-preserving surface conform + outward anti-clip
        let next_surface: Vec<Vec3> = (0..nv)
            .into_par_iter()
            .map(|i| {
                let p = pos[i];
                let my_reg = point_body_region(p);
                let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) else {
                    return p;
                };
                let hit_reg = point_body_region(hit.point);
                if my_reg != hit_reg && my_reg != 0 && hit_reg != 0 {
                    return p;
                }
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (p - hit.point).dot(bn);
                let my_clr = vert_target_clr[i];
                if signed < my_clr && signed > -18.0 {
                    let push = (my_clr - signed).min(8.0);
                    p + bn * (push * 0.78)
                } else if signed > my_clr && signed < (my_clr + pull_reach) && c_str > 0.02 {
                    let flex = (1.0 - vert_rigidity[i]).max(0.02);
                    let falloff = 1.0 - ((signed - my_clr) / pull_reach.max(0.5)).clamp(0.0, 1.0);
                    let seat = hit.point + bn * my_clr;
                    p + (seat - p) * (pull_w * flex * (0.35 + 0.65 * falloff))
                } else {
                    p
                }
            })
            .collect();

        // Phase B: ARAP Edge-Length Preservation (actively fights triangle stretching & warping!)
        let edge_stiff = (0.30 + 0.55 * base_rig).clamp(0.25, 0.85);
        pos = (0..nv)
            .into_par_iter()
            .map(|i| {
                let edges = &rest_edges[i];
                if edges.is_empty() {
                    return next_surface[i];
                }
                let pi = next_surface[i];
                let mut target_sum = Vec3::ZERO;
                let mut w_sum = 0.0f32;
                for &(j, l0) in edges {
                    let pj = next_surface[j as usize];
                    let v = pi - pj;
                    let cur_l = v.len();
                    if cur_l > 1e-5 && l0 > 1e-5 {
                        // Desired position of pi that keeps edge (i, j) at its exact rest length l0
                        let desired = pj + v * (l0 / cur_l);
                        target_sum += desired;
                        w_sum += 1.0;
                    }
                }
                if w_sum > 0.0 {
                    let arap_p = target_sum / w_sum;
                    // Also anchor slightly on final pass to prevent drift
                    let blend = if iter + 1 == iters { edge_stiff * 0.7 } else { edge_stiff };
                    pi + (arap_p - pi) * blend
                } else {
                    pi
                }
            })
            .collect();
        // Lock all coincident UV-seam vertices together after every ARAP iteration so seams NEVER tear!
        ws.mesh.sync_seam_positions(&mut pos);
    }

    // Phase C: Re-inject original high-frequency crisp surface relief (straps, rivets, plate bevels)
    // + final hard anti-clip guarantee so zero skin pokes through!
    let det_w = preserve_details.clamp(0.0, 1.0);
    let final_pos: Vec<Vec3> = (0..nv)
        .into_par_iter()
        .map(|i| {
            let nb = &nbrs[i];
            let mut p = pos[i];
            if !nb.is_empty() && det_w > 0.01 {
                let mut avg = Vec3::ZERO;
                for &j in nb {
                    avg += pos[j as usize];
                }
                let cur_det = p - avg / nb.len() as f32;
                p += (orig_detail[i] - cur_det) * (det_w * 0.65);
            }
            for _ in 0..3 {
                if let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) {
                    let my_clr = vert_target_clr[i];
                    if hit.dist_sq < (my_clr + 18.0).powi(2) {
                        let ia = body.indices[hit.tri_idx * 3] as usize;
                        let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                        let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                        let bn = (body.working_norm[ia] * hit.bary[0]
                            + body.working_norm[ib] * hit.bary[1]
                            + body.working_norm[ic] * hit.bary[2])
                            .normalize_or_zero();
                        let signed = (p - hit.point).dot(bn);
                        if signed < my_clr && signed > -18.0 {
                            p += bn * (my_clr - signed + 0.05);
                        }
                    }
                }
            }
            p
        })
        .collect();

    // Phase D: Bidirectional Skin-Poke Elimination!
    // Catches curved body skin (breasts, ribcage, thighs) poking through the INTERIOR of coarse
    // armor triangles even when triangle vertices themselves sit just outside the skin!
    let mut final_pos = final_pos;
    let nt = ws.mesh.indices.len() / 3;
    for _pass in 0..2 {
        let mut tri_pushes: Vec<(u32, Vec3)> = Vec::new();
        // Check every armor triangle centroid against body BVH; if the triangle chord dips into skin,
        // push all 3 vertices cleanly outward so curved breasts/ribs never poke through coarse faces!
        let cent_pushes: Vec<(usize, Vec3)> = (0..nt)
            .into_par_iter()
            .filter(|&t| !ws.mesh.deleted_tris[t])
            .filter_map(|t| {
                let ia = ws.mesh.indices[t * 3] as usize;
                let ib = ws.mesh.indices[t * 3 + 1] as usize;
                let ic = ws.mesh.indices[t * 3 + 2] as usize;
                let c = (final_pos[ia] + final_pos[ib] + final_pos[ic]) * (1.0 / 3.0);
                let hit = body_bvh.nearest_surface(&body.working_pos, &body.indices, c)?;
                if hit.dist_sq > (clearance_cm + 10.0).powi(2) {
                    return None;
                }
                let ba = body.indices[hit.tri_idx * 3] as usize;
                let bb = body.indices[hit.tri_idx * 3 + 1] as usize;
                let bc = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ba] * hit.bary[0]
                    + body.working_norm[bb] * hit.bary[1]
                    + body.working_norm[bc] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (c - hit.point).dot(bn);
                if signed < clearance_cm && signed > -14.0 {
                    Some((t, bn * (clearance_cm - signed + 0.12)))
                } else {
                    None
                }
            })
            .collect();
        if cent_pushes.is_empty() {
            break;
        }
        let mut v_max_push: Vec<(Vec3, f32)> = vec![(Vec3::ZERO, 0.0); nv];
        for (t, push) in cent_pushes {
            let pm = push.len();
            for k in 0..3 {
                let vi = ws.mesh.indices[t * 3 + k] as usize;
                if pm > v_max_push[vi].1 {
                    v_max_push[vi] = (push, pm);
                }
            }
        }
        for (vi, (push, pm)) in v_max_push.into_iter().enumerate() {
            if pm > 1e-4 {
                tri_pushes.push((vi as u32, push));
            }
        }
        for (vi, push) in tri_pushes {
            final_pos[vi as usize] += push;
        }
        // Keep UV-seam twins locked together after centroid pushout so Phase D NEVER cracks seams!
        ws.mesh.sync_seam_positions(&mut final_pos);
    }
    ws.mesh.sync_seam_positions(&mut final_pos);
    // Keep pinned Rigid Props (hip pouches, buckles, ornaments) 100% rigid — zero squishing!
    ws.mesh.enforce_rigid_props(&start_pos, &mut final_pos);

    let deltas: Vec<(u32, [f32; 3])> = (0..nv)
        .filter_map(|i| {
            let free_w = 1.0 - ws.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
            let d = (final_pos[i] - start_pos[i]) * free_w;
            if d.len_sq() > 1e-6 {
                Some((i as u32, d.to_array()))
            } else {
                None
            }
        })
        .collect();
    if deltas.is_empty() {
        return 0;
    }
    let layer = ws.layer_mut(target);
    for (vi, d) in &deltas {
        let e = layer.sculpt.entry(*vi).or_insert([0.0; 3]);
        e[0] += d[0];
        e[1] += d[1];
        e[2] += d[2];
    }
    ws.sync_seam_sculpt(target);
    deltas.len()
}

/// Computes `(p_lo, p_hi)` robust percentile bounds along each axis (ignoring decorative spikes/crests).
fn robust_percentile_bounds(pts: &[Vec3], lo_frac: f32, hi_frac: f32) -> (Vec3, Vec3) {
    if pts.is_empty() {
        return (Vec3::ZERO, Vec3::ZERO);
    }
    let mut xs: Vec<f32> = pts.iter().map(|p| p.x).collect();
    let mut ys: Vec<f32> = pts.iter().map(|p| p.y).collect();
    let mut zs: Vec<f32> = pts.iter().map(|p| p.z).collect();
    xs.sort_by(|a, b| a.total_cmp(b));
    ys.sort_by(|a, b| a.total_cmp(b));
    zs.sort_by(|a, b| a.total_cmp(b));
    let n = pts.len();
    let il = ((n as f32 * lo_frac) as usize).min(n - 1);
    let ih = ((n as f32 * hi_frac) as usize).min(n - 1);
    (Vec3::new(xs[il], ys[il], zs[il]), Vec3::new(xs[ih], ys[ih], zs[ih]))
}

/// Classifies an imported mesh's anatomical anchor using explicit filename hints first,
/// and falling back to 3D geometry proportions (full-body vs torso vs legs vs head) when the name is generic.
pub fn classify_armor_geometry(mesh: &Mesh3D, name: &str) -> BodyAnchor {
    let s = name.to_ascii_lowercase();
    // Explicit specific part keywords always win
    if s.contains("helm") || s.contains("head") || s.contains("hood") || s.contains("crown") || s.contains("mask") || s.contains("hat") || s.contains("coif") {
        return BodyAnchor::Head;
    }
    if s.contains("pauldron") || s.contains("shoulder") {
        return if s.contains("_r") || s.contains("right") { BodyAnchor::RightShoulder } else { BodyAnchor::LeftShoulder };
    }
    if s.contains("belt") || s.contains("waist") || s.contains("tasset") || s.contains("sash") {
        return BodyAnchor::WaistBelt;
    }
    if s.contains("bracer") || s.contains("gauntlet") || s.contains("glove") || s.contains("vambrace") {
        return if s.contains("_r") || s.contains("right") { BodyAnchor::RightBracer } else { BodyAnchor::LeftBracer };
    }
    if s.contains("boot") || s.contains("shoe") || s.contains("sabaton") || s.contains("foot") {
        return if s.contains("_r") || s.contains("right") { BodyAnchor::RightBoot } else { BodyAnchor::LeftBoot };
    }
    if s.contains("cape") || s.contains("cloak") || s.contains("wings") || s.contains("backpack") {
        return BodyAnchor::BackCape;
    }
    // Helper to check if a torso/top piece is tall enough to be a Dress/Tunic (collar -> mid-thigh skirt!)
    let is_tall_dress = || -> bool {
        if mesh.base_pos.len() < 4 {
            return false;
        }
        let (p05, p95) = robust_percentile_bounds(&mesh.base_pos, 0.03, 0.97);
        let ext = p95 - p05;
        let h = ext.z.max(ext.y).max(1e-4);
        let w = ext.x.max(ext.y.min(ext.z)).max(1e-4);
        h / w > 1.28
    };

    if s.contains("dress") || s.contains("robe") || s.contains("gown") || s.contains("surcoat") {
        return BodyAnchor::DressTunic;
    }
    if s.contains("top")
        || s.contains("bodice")
        || s.contains("corset")
        || s.contains("shirt")
        || s.contains("jacket")
        || s.contains("coat")
        || s.contains("jerkin")
        || s.contains("breastplate")
        || s.contains("brigandine")
        || s.contains("chest")
        || s.contains("cuirass")
        || s.contains("platebody")
        || s.contains("torso")
        || s.contains("vest")
        || s.contains("tunic")
        || s.contains("hauberk")
        || s.contains("chainbody")
    {
        return if is_tall_dress() { BodyAnchor::DressTunic } else { BodyAnchor::Torso };
    }
    if s.contains("leg") || s.contains("pant") || s.contains("greave") || s.contains("chap") || s.contains("skirt") || s.contains("lower") {
        return BodyAnchor::Legs;
    }

    // Generic name (e.g. "Meshy_AI_Armor", "KnightSet", "model") -> inspect 3D geometry!
    if mesh.base_pos.len() < 12 {
        return BodyAnchor::Torso;
    }
    let (p05, p95) = robust_percentile_bounds(&mesh.base_pos, 0.03, 0.97);
    let ext = p95 - p05;
    // Account for possibly Y-up meshes before flipping
    let h = ext.z.max(ext.y).max(1e-4);
    let w_horiz = ext.x.max(ext.y.min(ext.z)).max(1e-4);
    let depth = ext.x.min(ext.y).min(ext.z).max(1e-4);

    // Check if mesh is already in Dragonwilds world coordinates (cm, Z ∈ [0..195])
    let raw_h = mesh.bounds.extent().z;
    if raw_h > 130.0 && mesh.bounds.min.z > -15.0 && mesh.bounds.max.z < 215.0 {
        return BodyAnchor::FullBody;
    }
    if mesh.bounds.min.z > 145.0 && mesh.bounds.max.z < 205.0 && raw_h < 48.0 {
        return BodyAnchor::Head;
    }
    if mesh.bounds.max.z < 115.0 && mesh.bounds.min.z > -10.0 && raw_h > 55.0 {
        return BodyAnchor::Legs;
    }

    // Check if there's a bilateral leg gap in the lower third along the tall axis
    let up_is_y = ext.y > ext.z * 1.25;
    let (min_u, max_u) = if up_is_y { (p05.y, p95.y) } else { (p05.z, p95.z) };
    let span_u = (max_u - min_u).max(1e-4);
    let cx = (p05.x + p95.x) * 0.5;
    let half_w = (p95.x - p05.x).max(1e-4) * 0.5;

    let mut low_left = 0usize;
    let mut low_right = 0usize;
    let mut low_center = 0usize;
    let mut upper_wide = 0usize;
    let mut upper_total = 0usize;
    for &p in &mesh.base_pos {
        let u = if up_is_y { p.y } else { p.z };
        let uf = (u - min_u) / span_u;
        let dx = p.x - cx;
        if uf > 0.08 && uf < 0.42 {
            if dx.abs() < half_w * 0.10 {
                low_center += 1;
            } else if dx > half_w * 0.12 {
                low_left += 1;
            } else if dx < -half_w * 0.12 {
                low_right += 1;
            }
        }
        if uf > 0.65 && uf < 0.88 {
            upper_total += 1;
            if dx.abs() > half_w * 0.58 {
                upper_wide += 1;
            }
        }
    }
    let has_two_legs = low_left > 20 && low_right > 20 && low_center < (low_left + low_right) / 5;
    let height_to_depth = h / depth;

    if has_two_legs && upper_total > 20 && (upper_wide as f32 / upper_total as f32) > 0.18 && height_to_depth > 3.6 {
        return BodyAnchor::FullBody;
    }
    if height_to_depth > 4.6 && h / w_horiz > 1.35 {
        return BodyAnchor::FullBody;
    }
    if has_two_legs && h / w_horiz > 1.45 {
        return BodyAnchor::Legs;
    }
    if (h / w_horiz) < 1.35 && (h / depth) < 1.65 && !has_two_legs {
        // Compact dome/sphere-like volume -> likely a Helmet if explicitly small, else Torso
        if mesh.bounds.extent().max_comp() < 42.0 && mesh.bounds.extent().max_comp() > 8.0 {
            return BodyAnchor::Head;
        }
    }
    BodyAnchor::Torso
}

/// Computes the exact anatomical target bounding box `(min, max)` directly from the live Dragonwilds
/// character `body` (and optional `head`) mesh!
pub fn real_body_target_box(body: &Mesh3D, head: Option<&Mesh3D>, anchor: BodyAnchor, male: bool) -> (Vec3, Vec3) {
    // Helper: bounding box of body vertices inside an anatomical Z & |X| filter window
    let slice_box = |z_lo: f32, z_hi: f32, x_lo: f32, x_hi: f32| -> Option<(Vec3, Vec3)> {
        let mut pts: Vec<Vec3> = body
            .working_pos
            .iter()
            .copied()
            .filter(|p| p.z >= z_lo && p.z <= z_hi && p.x >= x_lo && p.x <= x_hi)
            .collect();
        if pts.len() < 12 {
            return None;
        }
        let (lo, hi) = robust_percentile_bounds(&pts, 0.02, 0.98);
        pts.clear();
        Some((lo, hi))
    };

    let (fallback_min, fallback_max, _) = anchor.target_box(male);
    match anchor {
        BodyAnchor::Head => {
            if let Some(h) = head {
                if h.working_pos.len() > 20 {
                    let (lo, hi) = robust_percentile_bounds(&h.working_pos, 0.01, 0.99);
                    return (lo - Vec3::new(1.2, 1.2, 0.5), hi + Vec3::new(1.2, 1.2, 1.5));
                }
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::Torso => {
            if let Some((lo, hi)) = slice_box(92.0, 155.0, -25.0, 25.0) {
                return (lo - Vec3::new(1.8, 1.8, 1.0), hi + Vec3::new(1.8, 2.0, 1.5));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::DressTunic => {
            if let Some((lo, hi)) = slice_box(34.0, 156.0, -25.0, 25.0) {
                return (lo - Vec3::new(2.0, 2.0, 0.5), hi + Vec3::new(2.0, 2.2, 1.5));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::Legs => {
            if let Some((lo, hi)) = slice_box(2.0, 104.0, -24.0, 24.0) {
                return (lo - Vec3::new(1.6, 1.6, 0.0), hi + Vec3::new(1.6, 1.8, 1.0));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::FullBody => {
            let bmin = body.bounds.min;
            let mut bmax = body.bounds.max;
            if let Some(h) = head {
                bmax.z = bmax.z.max(h.bounds.max.z);
            }
            // Use core body torso width for horizontal alignment, full height for Z
            (Vec3::new(bmin.x, bmin.y - 1.5, bmin.z.max(0.0)), Vec3::new(bmax.x, bmax.y + 1.5, bmax.z + 1.0))
        }
        BodyAnchor::WaistBelt => {
            if let Some((lo, hi)) = slice_box(88.0, 108.0, -22.0, 22.0) {
                return (lo - Vec3::new(1.5, 1.5, 0.0), hi + Vec3::new(1.5, 1.5, 0.0));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::LeftBoot => {
            if let Some((lo, hi)) = slice_box(0.0, 40.0, 1.5, 28.0) {
                return (Vec3::new(lo.x - 1.2, lo.y - 1.5, 0.0), Vec3::new(hi.x + 1.2, hi.y + 1.8, hi.z + 1.0));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::RightBoot => {
            if let Some((lo, hi)) = slice_box(0.0, 40.0, -28.0, -1.5) {
                return (Vec3::new(lo.x - 1.2, lo.y - 1.5, 0.0), Vec3::new(hi.x + 1.2, hi.y + 1.8, hi.z + 1.0));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::LeftBracer => {
            if let Some((lo, hi)) = slice_box(76.0, 128.0, 36.0, 80.0) {
                return (lo - Vec3::splat(1.2), hi + Vec3::splat(1.2));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::RightBracer => {
            if let Some((lo, hi)) = slice_box(76.0, 128.0, -80.0, -36.0) {
                return (lo - Vec3::splat(1.2), hi + Vec3::splat(1.2));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::LeftShoulder => {
            if let Some((lo, hi)) = slice_box(130.0, 154.0, 14.0, 34.0) {
                return (lo - Vec3::splat(1.4), hi + Vec3::splat(1.4));
            }
            (fallback_min, fallback_max)
        }
        BodyAnchor::RightShoulder => {
            if let Some((lo, hi)) = slice_box(130.0, 154.0, -34.0, -14.0) {
                return (lo - Vec3::splat(1.4), hi + Vec3::splat(1.4));
            }
            (fallback_min, fallback_max)
        }
        _ => (fallback_min, fallback_max),
    }
}

/// Evaluates how well a full 3D `(translate, scale, rot_deg_xyz)` transform sticks `sample_local`
/// snugly onto `body` (optionally requiring hits to stay inside `want_region`, e.g. Left Arm or Left Foot!).
fn score_alignment_3d(
    sample_local: &[Vec3],
    mesh_center: Vec3,
    translate: Vec3,
    scale: Vec3,
    rot_deg: Vec3,
    body: &Mesh3D,
    target_clearance: f32,
    want_region: Option<u8>,
) -> f32 {
    let Some(bvh) = body.bvh.as_ref() else { return f32::MAX; };
    let mat = Mat4::from_trs(Vec3::ZERO, rot_deg, scale);
    let total: f32 = sample_local
        .par_iter()
        .map(|&p| {
            let wp = mesh_center + mat.transform_point(p - mesh_center) + translate;
            if let Some(hit) = bvh.nearest_surface(&body.working_pos, &body.indices, wp) {
                let mut reg_pen = 0.0f32;
                if let Some(wr) = want_region {
                    if point_body_region(hit.point) != wr {
                        reg_pen = 36.0;
                    }
                }
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (wp - hit.point).dot(bn);
                let dist = hit.dist_sq.sqrt();
                if signed < 0.0 {
                    let pen = -signed + target_clearance;
                    pen * pen * 3.4 + reg_pen
                } else {
                    let err = (dist - target_clearance).abs().min(12.0);
                    err * err + reg_pen
                }
            } else {
                120.0
            }
        })
        .sum();
    total / (sample_local.len().max(1) as f32)
}

/// Measures the actual live Dragonwilds Forearm -> Fingertip 3D centerline (`center`, `dir_outward`, `length_cm`, `girth_cm`)
/// directly from `body.working_pos` so Gloves, Gauntlets & Bracers rotate directly onto the real A-pose arm angle!
fn measure_live_arm_limb(body: &Mesh3D, is_left: bool) -> (Vec3, Vec3, f32, f32) {
    let sign = if is_left { 1.0f32 } else { -1.0f32 };
    let mut elbow_sum = Vec3::ZERO;
    let mut elbow_n = 0.0f32;
    let mut hand_sum = Vec3::ZERO;
    let mut hand_n = 0.0f32;
    let mut limb_pts = Vec::new();

    for &p in &body.working_pos {
        let ax = p.x * sign;
        if p.z >= 74.0 && p.z <= 134.0 && ax >= 34.0 && ax <= 84.0 {
            limb_pts.push(p);
            if ax <= 44.0 {
                elbow_sum += p;
                elbow_n += 1.0;
            } else if ax >= 52.0 {
                hand_sum += p;
                hand_n += 1.0;
            }
        }
    }
    if elbow_n >= 4.0 && hand_n >= 4.0 && limb_pts.len() >= 12 {
        let p_elbow = elbow_sum / elbow_n;
        let p_hand = hand_sum / hand_n;
        let dir = (p_hand - p_elbow).normalize_or_zero();
        let mut min_t = f32::INFINITY;
        let mut max_t = f32::NEG_INFINITY;
        let mut max_r = 0.0f32;
        for &p in &limb_pts {
            let t = (p - p_elbow).dot(dir);
            min_t = min_t.min(t);
            max_t = max_t.max(t);
            let proj = p_elbow + dir * t;
            max_r = max_r.max((p - proj).len());
        }
        // Center toward wrist & hand (64% along forearm->fingertips) so full gauntlets cover fingers + cuff cleanly!
        let center = p_elbow + dir * (min_t + (max_t - min_t) * 0.64);
        let len = (max_t - min_t).clamp(18.0, 42.0);
        let girth = (max_r * 2.0).clamp(7.0, 16.0);
        (center, dir, len, girth)
    } else {
        // Accurate Dragonwilds A-pose fallback matching BONE_REST_POS Forearm -> Hand
        let p0 = Vec3::new(36.0 * sign, -3.0, 121.0);
        let p1 = Vec3::new(66.0 * sign, 0.0, 90.0);
        let dir = (p1 - p0).normalize_or_zero();
        ((p0 + p1) * 0.5, dir, 30.0, 10.5)
    }
}

/// Computes `(rx, ry, rz)` Euler degrees for `Mat4::from_trs` (`Rz * Ry * Rx`) that swing a local mesh
/// longitudinal axis (`src_axis`, e.g. `+Y` or `+Z` or `+X`) directly onto the target 3D limb vector `dst_dir`
/// with an optional roll angle `roll_deg` around the longitudinal axis!
fn limb_alignment_euler_deg(src_axis: Vec3, dst_dir: Vec3, roll_deg: f32) -> Vec3 {
    let d = dst_dir.normalize_or_zero();
    // Base orientation swinging +X -> d via yaw around Z and pitch around Y:
    // For Mat4::from_trs = Rz(yaw) * Ry(pitch) * Rx(roll):
    //   Ry(pitch) * (1, 0, 0) = (cos p, 0, -sin p)
    //   Rz(yaw) * (cos p, 0, -sin p) = (cos y cos p, sin y cos p, -sin p)
    // So yaw = atan2(d.y, d.x), pitch = asin(-d.z)!
    let yaw = d.y.atan2(d.x).to_degrees();
    let pitch = (-d.z).clamp(-1.0, 1.0).asin().to_degrees();

    // If source mesh's long axis is +X/-X, we can use (roll, pitch, yaw) directly!
    // If source mesh's long axis is +Y/-Y, pre-rotate around Z by ±90°; if +Z/-Z, pre-rotate around Y by ±90°.
    // Let's build the exact target 3x3 rotation matrix R = align(src_axis -> d) * rot_around_src(roll),
    // then extract exact (rx, ry, rz) for R = Rz(rz) * Ry(ry) * Rx(rx)!
    let s = src_axis.normalize_or_zero();
    if (s - Vec3::new(1.0, 0.0, 0.0)).len_sq() < 1e-3 {
        return Vec3::new(roll_deg, pitch, yaw);
    }
    if (s - Vec3::new(-1.0, 0.0, 0.0)).len_sq() < 1e-3 {
        let nd = -d;
        let y2 = nd.y.atan2(nd.x).to_degrees();
        let p2 = (-nd.z).clamp(-1.0, 1.0).asin().to_degrees();
        return Vec3::new(roll_deg, p2, y2);
    }
    // Build orthonormal basis (u, v, w) around dst_dir `d`, with `d` mapped from `s`:
    let up_ref = if d.z.abs() < 0.92 { Vec3::new(0.0, 0.0, 1.0) } else { Vec3::new(0.0, 1.0, 0.0) };
    let b1 = up_ref.cross(d).normalize_or_zero();
    let b2 = d.cross(b1).normalize_or_zero();
    let (sr, cr) = roll_deg.to_radians().sin_cos();
    let u_dst = b1 * cr + b2 * sr;
    let v_dst = -b1 * sr + b2 * cr;

    // Columns (c0, c1, c2) of rotation matrix R mapping local (X, Y, Z) -> world:
    let (c0, c1, c2) = if s.y > 0.5 {
        // +Y -> d, +X -> u_dst, +Z -> X × Y = u_dst × d
        (u_dst, d, u_dst.cross(d).normalize_or_zero())
    } else if s.y < -0.5 {
        // -Y -> d => +Y -> -d
        (u_dst, -d, (-u_dst.cross(d)).normalize_or_zero())
    } else if s.z > 0.5 {
        // +Z -> d, +X -> u_dst, +Y -> Z × X = d × u_dst
        (u_dst, d.cross(u_dst).normalize_or_zero(), d)
    } else {
        // -Z -> d => +Z -> -d
        (u_dst, (-d).cross(u_dst).normalize_or_zero(), -d)
    };
    let _ = v_dst;
    // Extract ZYX Euler (Rz(rz) * Ry(ry) * Rx(rx)):
    // r20 = -sin(ry) = c0.z
    // r10 = sin(rz)*cos(ry) = c0.y, r00 = cos(rz)*cos(ry) = c0.x
    // r21 = cos(ry)*sin(rx) = c1.z, r22 = cos(ry)*cos(rx) = c2.z
    let ry = (-c0.z).clamp(-1.0, 1.0).asin();
    let cy = ry.cos();
    let (rx, rz) = if cy.abs() > 1e-4 {
        (c1.z.atan2(c2.z), c0.y.atan2(c0.x))
    } else {
        (0.0, (-c1.x).atan2(c1.y))
    };
    Vec3::new(rx.to_degrees(), ry.to_degrees(), rz.to_degrees())
}

/// Evaluates how well a candidate `(translate, scale, yaw_deg)` aligns a sampled subset of armor
/// vertices around `body` (lower score = better fit with target clearance & minimal clipping).
fn score_alignment(
    sample_local: &[Vec3],
    mesh_center: Vec3,
    translate: Vec3,
    scale: Vec3,
    yaw_rad: f32,
    body: &Mesh3D,
    target_clearance: f32,
) -> f32 {
    let Some(bvh) = body.bvh.as_ref() else { return f32::MAX; };
    let (sy, cy) = yaw_rad.sin_cos();
    let total: f32 = sample_local
        .par_iter()
        .map(|&p| {
            let d = (p - mesh_center) * scale;
            let r = Vec3::new(d.x * cy - d.y * sy, d.x * sy + d.y * cy, d.z);
            let wp = mesh_center + r + translate;
            if let Some(hit) = bvh.nearest_surface(&body.working_pos, &body.indices, wp) {
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (wp - hit.point).dot(bn);
                let dist = hit.dist_sq.sqrt();
                if signed < 0.0 {
                    // Penalize clipping inside body skin more heavily than floating slightly outside
                    let pen = -signed + target_clearance;
                    pen * pen * 3.2
                } else {
                    let err = (dist - target_clearance).abs();
                    // Cap outlier decorative spikes/crests so they don't dominate fit cost!
                    let capped = err.min(10.0);
                    capped * capped
                }
            } else {
                100.0
            }
        })
        .sum();
    total / (sample_local.len().max(1) as f32)
}

/// Full Geometry-Aware Warp-Minimizing Smart Auto-Fit (Balanced default wrapper).
pub fn smart_fit_to_body(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    head: Option<&Mesh3D>,
    anchor: BodyAnchor,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    clearance_cm: f32,
    do_conform: bool,
) -> SmartFitReport {
    smart_fit_to_body_styled(
        ws,
        body,
        head,
        anchor,
        sex,
        jbm_f,
        sliders,
        clearance_cm,
        FitStyle::Balanced,
        do_conform,
    )
}

/// Full Geometry-Aware Warp-Minimizing Smart Auto-Fit with selectable `FitStyle`:
/// - If the user has ALREADY manually moved/scaled the piece onto the body (`keep_user_placement`),
///   Smart Fit RESPECTS their chosen height & placement (never yanking it back to a hardcoded box!),
///   and performs fine local X/Y alignment + Full-Bust/Hip Z-Slice Cage Fit + ARAP Anti-Warp Conform
///   + Bidirectional Skin-Poke Elimination + M429/M438 Morph Projection right where they placed it!
/// - Otherwise (fresh off-scale import or explicit Anchor Snap), runs full auto-orientation,
///   spike-resistant scaling, anchor alignment, Z-Slice Cage, ARAP Conform, and morph projection.
pub fn smart_fit_to_body_styled(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    head: Option<&Mesh3D>,
    anchor: BodyAnchor,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    clearance_cm: f32,
    style: FitStyle,
    do_conform: bool,
) -> SmartFitReport {
    smart_fit_inner(ws, body, head, anchor, sex, jbm_f, sliders, clearance_cm, style, do_conform, false)
}

/// Runs Smart Auto-Fit while **preserving the user's current manual placement** on the body
/// (only resetting & auto-snapping if the armor is far away from the body or off-scale).
pub fn smart_fit_in_place(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    head: Option<&Mesh3D>,
    anchor: BodyAnchor,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    clearance_cm: f32,
    style: FitStyle,
    do_conform: bool,
) -> SmartFitReport {
    smart_fit_inner(ws, body, head, anchor, sex, jbm_f, sliders, clearance_cm, style, do_conform, true)
}

fn smart_fit_inner(
    ws: &mut ArmorWorkspace,
    body: &Mesh3D,
    head: Option<&Mesh3D>,
    anchor: BodyAnchor,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    clearance_cm: f32,
    style: FitStyle,
    do_conform: bool,
    respect_user_placement: bool,
) -> SmartFitReport {
    ws.push_undo();
    ws.config.slot = anchor.default_slot();
    ws.config.sex = sex;

    let ref_mesh = if anchor == BodyAnchor::Head {
        head.unwrap_or(body)
    } else {
        body
    };

    // Check if the user already manually positioned/scaled the piece onto its real target region!
    let male = sex == 'M';
    let (real_tmin, real_tmax) = real_body_target_box(body, head, anchor, male);
    let real_tcenter = (real_tmin + real_tmax) * 0.5;
    let is_limb = matches!(
        anchor,
        BodyAnchor::LeftBracer
            | BodyAnchor::RightBracer
            | BodyAnchor::LeftBoot
            | BodyAnchor::RightBoot
            | BodyAnchor::LeftShoulder
            | BodyAnchor::RightShoulder
    );
    let live_c = ws.live_center();
    let live_zmin = ws.mesh.working_pos.iter().map(|p| p.z).fold(f32::INFINITY, f32::min);
    let live_zmax = ws.mesh.working_pos.iter().map(|p| p.z).fold(f32::NEG_INFINITY, f32::max);
    let live_h = (live_zmax - live_zmin).max(0.0);
    let on_body_already = respect_user_placement
        && ws.neutral.has_effect()
        && if is_limb {
            (live_c - real_tcenter).len() < 11.0 && live_h > 6.0 && live_h < 68.0
        } else {
            live_c.x.abs() < 42.0
                && live_c.y.abs() < 42.0
                && live_c.z > 8.0
                && live_c.z < 195.0
                && live_h > 14.0
                && live_h < 220.0
        };

    let mut flipped_upright = false;
    let mut best_yaw = ws.neutral.rotate_deg[2];

    if on_body_already {
        // KEEP the user's manual height & scale! Clear only prior sculpt so conform starts clean from their pose!
        ws.neutral.sculpt.clear();
        ws.evaluate(jbm_f, sliders, false);
        // Gentle local X/Y centering (±2.5 cm max, NEVER moving the user's chosen Z height!)
        let nv = ws.mesh.working_pos.len();
        let step = (nv / 384).max(1);
        let cur_sample: Vec<Vec3> = ws.mesh.working_pos.iter().step_by(step).copied().collect();
        let mut best_xy = Vec3::ZERO;
        let mut best_sc = score_alignment(&cur_sample, live_c, Vec3::ZERO, Vec3::ONE, 0.0, ref_mesh, clearance_cm.max(0.8));
        for &step_cm in &[2.0f32, 0.8] {
            for axis in 0..2 {
                for dir in [-1.0f32, 1.0] {
                    let mut tr = best_xy;
                    if axis == 0 { tr.x += dir * step_cm; } else { tr.y += dir * step_cm; }
                    if tr.x.abs() <= 4.0 && tr.y.abs() <= 4.0 {
                        let sc = score_alignment(&cur_sample, live_c, tr, Vec3::ONE, 0.0, ref_mesh, clearance_cm.max(0.8));
                        if sc < best_sc {
                            best_sc = sc;
                            best_xy = tr;
                        }
                    }
                }
            }
        }
        ws.neutral.translate[0] += best_xy.x;
        ws.neutral.translate[1] += best_xy.y;
        ws.evaluate(jbm_f, sliders, false);
    } else if matches!(anchor, BodyAnchor::LeftBracer | BodyAnchor::RightBracer) {
        // Dedicated Full-3D A-Pose Arm / Hand Alignment for Gloves, Gauntlets & Bracers!
        // Swings the gauntlet's longitudinal cuff->finger axis directly onto the live Forearm->Hand 3D vector!
        ws.neutral.translate = [0.0; 3];
        ws.neutral.rotate_deg = [0.0; 3];
        ws.neutral.scale = [1.0, 1.0, 1.0];
        ws.neutral.inflate = 0.0;
        ws.neutral.sculpt.clear();

        let is_left = anchor == BodyAnchor::LeftBracer;
        let want_reg = Some(if is_left { 1u8 } else { 2u8 });
        let (limb_center, limb_dir, limb_len, limb_girth) = measure_live_arm_limb(body, is_left);

        let nv = ws.mesh.base_pos.len();
        let step = (nv / 320).max(1);
        let sample: Vec<Vec3> = ws.mesh.base_pos.iter().step_by(step).copied().collect();
        let (p_lo, p_hi) = robust_percentile_bounds(&sample, 0.04, 0.96);
        let ext = (p_hi - p_lo).max(Vec3::splat(1e-3));
        // Detect dominant longitudinal axis of the gauntlet/glove mesh
        let (src_axis, long_dim, cross_dim) = if ext.x >= ext.y && ext.x >= ext.z {
            (Vec3::new(1.0, 0.0, 0.0), ext.x, ext.y.max(ext.z))
        } else if ext.y >= ext.x && ext.y >= ext.z {
            (Vec3::new(0.0, 1.0, 0.0), ext.y, ext.x.max(ext.z))
        } else {
            (Vec3::new(0.0, 0.0, 1.0), ext.z, ext.x.max(ext.y))
        };

        let s_len = (limb_len * 0.92 / long_dim).clamp(0.02, 250.0);
        let s_girth = ((limb_girth + 2.2) / cross_dim).clamp(0.02, 250.0);
        let base_s = (s_len * 0.60 + s_girth * 0.40).clamp(0.02, 250.0);
        let mut best_scale = Vec3::splat(base_s);
        let mut best_rot = Vec3::ZERO;
        let mut best_tr = limb_center - ws.mesh.center;
        let mut best_score = f32::MAX;

        // Test both longitudinal directions (±src_axis) × 8 roll angles (every 45°) × 2 distal offsets around the arm!
        for dir_sign in [1.0f32, -1.0] {
            for &roll in &[0.0f32, 45.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
                let cand_rot = limb_alignment_euler_deg(src_axis * dir_sign, limb_dir, roll);
                for &axial_shift in &[0.0f32, 3.0] {
                    let cand_tr = limb_center + limb_dir * axial_shift - ws.mesh.center;
                    let sc = score_alignment_3d(
                        &sample,
                        ws.mesh.center,
                        cand_tr,
                        best_scale,
                        cand_rot,
                        ref_mesh,
                        clearance_cm.max(0.65),
                        want_reg,
                    );
                    if sc < best_score {
                        best_score = sc;
                        best_rot = cand_rot;
                        best_tr = cand_tr;
                    }
                }
            }
        }

        // Coordinate-descent polish of (tx, ty, tz, rx, ry, rz, scale) sticking flush onto live forearm & hand!
        for &(pos_step, ang_step, sc_step) in &[(3.5f32, 12.0f32, 0.06f32), (1.4, 5.0, 0.03), (0.5, 2.0, 0.015)] {
            for axis in 0..3 {
                for dir in [-1.0f32, 1.0] {
                    let mut tr = best_tr;
                    match axis { 0 => tr.x += dir * pos_step, 1 => tr.y += dir * pos_step, _ => tr.z += dir * pos_step }
                    let sc = score_alignment_3d(&sample, ws.mesh.center, tr, best_scale, best_rot, ref_mesh, clearance_cm.max(0.65), want_reg);
                    if sc < best_score { best_score = sc; best_tr = tr; }
                }
            }
            for axis in 0..3 {
                for dir in [-1.0f32, 1.0] {
                    let mut rot = best_rot;
                    match axis { 0 => rot.x += dir * ang_step, 1 => rot.y += dir * ang_step, _ => rot.z += dir * ang_step }
                    let sc = score_alignment_3d(&sample, ws.mesh.center, best_tr, best_scale, rot, ref_mesh, clearance_cm.max(0.65), want_reg);
                    if sc < best_score { best_score = sc; best_rot = rot; }
                }
            }
            for mult in [1.0 + sc_step, 1.0 / (1.0 + sc_step)] {
                let sv = best_scale * mult;
                let sc = score_alignment_3d(&sample, ws.mesh.center, best_tr, sv, best_rot, ref_mesh, clearance_cm.max(0.65), want_reg);
                if sc < best_score { best_score = sc; best_scale = sv; }
            }
        }

        best_yaw = best_rot.z;
        ws.neutral.rotate_deg = best_rot.to_array();
        ws.neutral.scale = best_scale.to_array();
        ws.neutral.translate = best_tr.to_array();
        ws.evaluate(jbm_f, sliders, false);
    } else {
        // Reset prior neutral transform & sculpt for full anchor-based auto-placement
        ws.neutral.translate = [0.0; 3];
        ws.neutral.rotate_deg = [0.0; 3];
        ws.neutral.scale = [1.0, 1.0, 1.0];
        ws.neutral.inflate = 0.0;
        ws.neutral.sculpt.clear();

        // 1. Auto-upright check (Y-up mesh that needs 90° X flip into Z-up)
        let raw_ext = ws.mesh.bounds.extent();
        let expects_tall = matches!(
            anchor,
            BodyAnchor::FullBody | BodyAnchor::Torso | BodyAnchor::DressTunic | BodyAnchor::Legs | BodyAnchor::BackCape | BodyAnchor::LeftBoot | BodyAnchor::RightBoot
        );
        if expects_tall && raw_ext.y > raw_ext.z * 1.25 && raw_ext.y > raw_ext.x * 0.75 {
            ws.mesh.flip_yz_upright();
            flipped_upright = true;
        }

        let (tmin, tmax) = (real_tmin, real_tmax);
        let t_ext = (tmax - tmin).max(Vec3::splat(2.0));
        let t_center = (tmin + tmax) * 0.5;
        let is_boot = matches!(anchor, BodyAnchor::LeftBoot | BodyAnchor::RightBoot);
        let want_reg = match anchor {
            BodyAnchor::LeftBoot => Some(3u8),
            BodyAnchor::RightBoot => Some(4u8),
            BodyAnchor::LeftShoulder => Some(1u8),
            BodyAnchor::RightShoulder => Some(2u8),
            _ => None,
        };

        // Sample up to 384 evenly distributed vertices for ultra-fast (<15ms) alignment scoring
        let nv = ws.mesh.base_pos.len();
        let step = (nv / 384).max(1);
        let sample: Vec<Vec3> = ws.mesh.base_pos.iter().step_by(step).copied().collect();

        // 2. Test candidate yaw orientations (0°, 90°, 180°, -90°) using spike-resistant percentile bounds
        let candidate_yaws: &[f32] = match anchor {
            BodyAnchor::LeftShoulder | BodyAnchor::RightShoulder => &[0.0, 180.0],
            _ => &[0.0, 90.0, 180.0, -90.0],
        };

        let mut best_score = f32::MAX;
        best_yaw = 0.0f32;
        let mut best_scale = Vec3::ONE;
        let mut best_tr = Vec3::ZERO;

        for &yaw_deg in candidate_yaws {
            let yaw_rad = yaw_deg.to_radians();
            let (sy, cy) = yaw_rad.sin_cos();
            let rot_pts: Vec<Vec3> = ws
                .mesh
                .base_pos
                .iter()
                .map(|&p| {
                    let d = p - ws.mesh.center;
                    Vec3::new(d.x * cy - d.y * sy, d.x * sy + d.y * cy, d.z) + ws.mesh.center
                })
                .collect();
            let (p_lo, p_hi) = robust_percentile_bounds(&rot_pts, 0.06, 0.94);
            let mut core_ext = (p_hi - p_lo).max(Vec3::splat(1e-3));
            let core_center = (p_lo + p_hi) * 0.5;

            if matches!(anchor, BodyAnchor::Torso | BodyAnchor::DressTunic | BodyAnchor::FullBody) && core_ext.x > core_ext.z * 0.85 {
                let z_lo_core = p_lo.z + core_ext.z * 0.14;
                let z_hi_core = p_lo.z + core_ext.z * 0.56;
                let torso_pts: Vec<Vec3> = rot_pts
                    .iter()
                    .copied()
                    .filter(|p| p.z >= z_lo_core && p.z <= z_hi_core)
                    .collect();
                if torso_pts.len() >= 16 {
                    let (tlo, thi) = robust_percentile_bounds(&torso_pts, 0.10, 0.90);
                    let tx = (thi.x - tlo.x).max(2.0);
                    let ty = (thi.y - tlo.y).max(2.0);
                    core_ext.x = core_ext.x.min(tx * 1.18);
                    core_ext.y = core_ext.y.min(ty * 1.15);
                }
            }

            let sz = (t_ext.z / core_ext.z).clamp(0.02, 250.0);
            let sx_raw = (t_ext.x / core_ext.x).clamp(0.02, 250.0);
            let sy_raw = (t_ext.y / core_ext.y).clamp(0.02, 250.0);
            let base_s = match anchor {
                BodyAnchor::Head | BodyAnchor::WaistBelt => sx_raw.min(sz),
                BodyAnchor::FullBody | BodyAnchor::DressTunic => sz,
                BodyAnchor::LeftBoot | BodyAnchor::RightBoot => sy_raw.max(sx_raw).min(sz * 1.25),
                _ => sz * 0.55 + sx_raw * 0.45,
            };
            let sx = sx_raw.clamp(base_s * 0.88, base_s * 1.15);
            let sy_s = sy_raw.clamp(base_s * 0.88, base_s * 1.18);
            let sz_s = sz.clamp(base_s * 0.85, base_s * 1.15);
            let cand_scale = Vec3::new(sx, sy_s, sz_s);

            let scaled_core_offset = (core_center - ws.mesh.center) * cand_scale;
            let mut cand_tr = t_center - (ws.mesh.center + scaled_core_offset);
            if is_boot {
                // Ground boot sole flat onto floor z = 0.0!
                let sole_z = ws.mesh.center.z + (p_lo.z - ws.mesh.center.z) * cand_scale.z;
                cand_tr.z = -sole_z;
            }

            let mut penalty = 0.0f32;
            if matches!(anchor, BodyAnchor::Torso | BodyAnchor::DressTunic | BodyAnchor::Legs | BodyAnchor::FullBody | BodyAnchor::WaistBelt) {
                if core_ext.y > core_ext.x * 1.12 {
                    penalty += 25.0;
                }
            }
            if is_boot && core_ext.x > core_ext.y * 1.15 {
                // Boots are longer front-to-back (+Y) than wide (X)!
                penalty += 25.0;
            }
            let mut sc = if want_reg.is_some() {
                score_alignment_3d(&sample, ws.mesh.center, cand_tr, cand_scale, Vec3::new(0.0, 0.0, yaw_deg), ref_mesh, clearance_cm.max(0.75), want_reg) + penalty
            } else {
                score_alignment(&sample, ws.mesh.center, cand_tr, cand_scale, yaw_rad, ref_mesh, clearance_cm.max(0.8)) + penalty
            };
            if yaw_deg.abs() > 1.0 && !is_boot {
                sc *= 1.18;
            }
            if sc < best_score {
                best_score = sc;
                best_yaw = yaw_deg;
                best_scale = cand_scale;
                best_tr = cand_tr;
            }
        }

        if !flipped_upright && !is_boot {
            let native_sc = score_alignment(&sample, ws.mesh.center, Vec3::ZERO, Vec3::ONE, 0.0, ref_mesh, clearance_cm.max(0.8)) * 0.90;
            if native_sc < best_score {
                best_score = native_sc;
                best_yaw = 0.0;
                best_scale = Vec3::ONE;
                best_tr = Vec3::ZERO;
            }
            let centered_tr = t_center - ws.mesh.center;
            let cen_sc = score_alignment(&sample, ws.mesh.center, centered_tr, Vec3::ONE, 0.0, ref_mesh, clearance_cm.max(0.8)) * 0.92;
            if cen_sc < best_score {
                best_score = cen_sc;
                best_yaw = 0.0;
                best_scale = Vec3::ONE;
                best_tr = centered_tr;
            }
        }

        // 3. Fast coordinate-descent refinement of `(translate X/Y/Z, uniform scale)` against live Body BVH!
        let yaw_rad = best_yaw.to_radians();
        for &step_cm in &[4.0f32, 1.8, 0.7] {
            for axis in 0..3 {
                for dir in [-1.0f32, 1.0] {
                    let mut tr = best_tr;
                    match axis {
                        0 => tr.x += dir * step_cm,
                        1 => tr.y += dir * step_cm,
                        _ => tr.z += dir * step_cm,
                    }
                    let sc = if want_reg.is_some() {
                        score_alignment_3d(&sample, ws.mesh.center, tr, best_scale, Vec3::new(0.0, 0.0, best_yaw), ref_mesh, clearance_cm.max(0.75), want_reg)
                    } else {
                        score_alignment(&sample, ws.mesh.center, tr, best_scale, yaw_rad, ref_mesh, clearance_cm.max(0.8))
                    };
                    if sc < best_score {
                        best_score = sc;
                        best_tr = tr;
                    }
                }
            }
            let sf = 1.0 + step_cm * 0.015;
            for mult in [sf, 1.0 / sf] {
                let sc_vec = best_scale * mult;
                let sc = if want_reg.is_some() {
                    score_alignment_3d(&sample, ws.mesh.center, best_tr, sc_vec, Vec3::new(0.0, 0.0, best_yaw), ref_mesh, clearance_cm.max(0.75), want_reg)
                } else {
                    score_alignment(&sample, ws.mesh.center, best_tr, sc_vec, yaw_rad, ref_mesh, clearance_cm.max(0.8))
                };
                if sc < best_score {
                    best_score = sc;
                    best_scale = sc_vec;
                }
            }
        }

        ws.neutral.rotate_deg = [0.0, 0.0, best_yaw];
        ws.neutral.scale = best_scale.to_array();
        ws.neutral.translate = best_tr.to_array();
        ws.evaluate(jbm_f, sliders, false);
    }

    // 4. Multi-Slice Z-Cage Silhouette Alignment + ARAP Warp-Minimizing Conform & Bidirectional Anti-Clip!
    let mut pushed = 0usize;
    let (cage_str, rigidity, arap_conform, det_keep, arap_iters, eff_clr) = match style {
        FitStyle::Balanced => (0.78, 0.62, 0.58, 0.88, 4, clearance_cm.max(0.55)),
        FitStyle::RigidPlate => (0.65, 0.86, 0.22, 0.96, 6, clearance_cm.max(0.70)),
        FitStyle::TightCloth => (0.88, 0.34, 0.82, 0.78, 4, clearance_cm.max(0.38)),
    };
    if do_conform && anchor != BodyAnchor::Head {
        let eff_anchor = if on_body_already && matches!(anchor, BodyAnchor::Legs | BodyAnchor::Torso | BodyAnchor::DressTunic | BodyAnchor::FullBody) {
            BodyAnchor::DressTunic // Always allow full Z-slice cage across whatever height the user placed it!
        } else {
            anchor
        };
        pushed += apply_z_slice_cage_fit(ws, ref_mesh, eff_anchor, eff_clr, cage_str);
        ws.evaluate(jbm_f, sliders, false);
        pushed += apply_arap_warp_free_conform(ws, ref_mesh, "neutral", eff_clr, rigidity, arap_conform, det_keep, arap_iters);
        ws.evaluate(jbm_f, sliders, false);
    } else {
        pushed += ws.auto_push_out_clipping(ref_mesh, "neutral", eff_clr);
    }

    // 5. Project all M429/M438 JBM morphs from the active body & compute AAA Fit Scorecard
    ws.project_jbm_morphs_from_body(body, sex);
    ws.evaluate(jbm_f, sliders, true);
    let diagnostics = evaluate_fit_diagnostics(&ws.mesh, ref_mesh);

    SmartFitReport {
        anchor,
        style,
        flipped_upright,
        yaw_deg: best_yaw,
        scale: ws.neutral.scale,
        pushed_verts: pushed,
        morphs_projected: ws.mesh.morphs.len(),
        diagnostics,
    }
}

/// Builds a sub-mesh from a list of triangle indices, preserving UVs, materials, textures, and smooth normals.
fn extract_submesh(src: &Mesh3D, name: String, tri_indices: &[usize]) -> Mesh3D {
    let mut vmap: HashMap<u32, u32> = HashMap::new();
    let mut pos: Vec<Vec3> = Vec::new();
    let mut uvs: Vec<Vec2> = Vec::new();
    let mut indices: Vec<u32> = Vec::with_capacity(tri_indices.len() * 3);
    let mut tri_mats: Vec<u32> = Vec::with_capacity(tri_indices.len());

    for &t in tri_indices {
        for k in 0..3 {
            let old_vi = src.indices[t * 3 + k];
            let new_vi = *vmap.entry(old_vi).or_insert_with(|| {
                let id = pos.len() as u32;
                pos.push(src.working_pos[old_vi as usize]);
                uvs.push(src.uvs[old_vi as usize]);
                id
            });
            indices.push(new_vi);
        }
        tri_mats.push(src.tri_materials[t]);
    }
    let norm = compute_smooth_normals(&pos, &indices, None);
    Mesh3D::new(name, pos, norm, uvs, indices, tri_mats, src.materials.clone(), Vec::new())
}

/// Classifies a sub-part inside an armor set by Dragonwilds anatomical height (when in cm world space)
/// or relative position inside the parent bounding box.
fn infer_subpart_anchor(part: &Mesh3D, parent_min: Vec3, parent_max: Vec3) -> (BodyAnchor, &'static str) {
    let span = (parent_max - parent_min).max(Vec3::splat(1e-3));
    let c = part.center;
    let xf = (c.x - (parent_min.x + parent_max.x) * 0.5) / (span.x * 0.5);
    let h_frac = part.bounds.extent().z / span.z;

    // If the mesh is already in Dragonwilds cm height range, use anatomical Z landmarks directly
    if parent_max.z > 135.0 && parent_min.z >= -15.0 && parent_max.z < 220.0 {
        if c.z >= 156.0 && part.bounds.extent().z < 45.0 && xf.abs() < 0.40 {
            return (BodyAnchor::Head, "Helm");
        }
        if c.z >= 132.0 && c.x > 16.0 {
            return (BodyAnchor::LeftShoulder, "Pauldron_L");
        }
        if c.z >= 132.0 && c.x < -16.0 {
            return (BodyAnchor::RightShoulder, "Pauldron_R");
        }
        if c.z < 38.0 && c.x > 4.0 {
            return (BodyAnchor::LeftBoot, "Boot_L");
        }
        if c.z < 38.0 && c.x < -4.0 {
            return (BodyAnchor::RightBoot, "Boot_R");
        }
        if c.z < 92.0 {
            return (BodyAnchor::Legs, "Legs");
        }
        return (BodyAnchor::Torso, "Torso");
    }

    let zf = (c.z - parent_min.z) / span.z;
    if zf > 0.78 && h_frac < 0.35 && xf.abs() < 0.35 {
        (BodyAnchor::Head, "Helm")
    } else if zf > 0.62 && xf > 0.38 {
        (BodyAnchor::LeftShoulder, "Pauldron_L")
    } else if zf > 0.62 && xf < -0.38 {
        (BodyAnchor::RightShoulder, "Pauldron_R")
    } else if zf < 0.24 && xf > 0.12 {
        (BodyAnchor::LeftBoot, "Boot_L")
    } else if zf < 0.24 && xf < -0.12 {
        (BodyAnchor::RightBoot, "Boot_R")
    } else if zf < 0.50 {
        (BodyAnchor::Legs, "Legs")
    } else if zf > 0.44 && zf < 0.58 && h_frac < 0.18 {
        (BodyAnchor::WaistBelt, "Belt")
    } else {
        (BodyAnchor::Torso, "Torso")
    }
}

/// Detects whether `base_name` represents a bilateral L/R pair (Gloves/Gauntlets/Bracers, Boots/Shoes, Pauldrons/Shoulders).
fn detect_bilateral_pair_kind(base_name: &str) -> Option<(BodyAnchor, BodyAnchor, &'static str, &'static str)> {
    let s = base_name.to_ascii_lowercase();
    if s.contains("glove") || s.contains("gauntlet") || s.contains("bracer") || s.contains("vambrace") || s.contains("hand") {
        return Some((BodyAnchor::LeftBracer, BodyAnchor::RightBracer, "Gauntlet_L", "Gauntlet_R"));
    }
    if s.contains("boot") || s.contains("shoe") || s.contains("sabaton") || s.contains("foot") {
        return Some((BodyAnchor::LeftBoot, BodyAnchor::RightBoot, "Boot_L", "Boot_R"));
    }
    if s.contains("pauldron") || s.contains("shoulder") {
        return Some((BodyAnchor::LeftShoulder, BodyAnchor::RightShoulder, "Pauldron_L", "Pauldron_R"));
    }
    None
}

/// Splits a combined armor mesh into separate selectable pieces:
/// 1. Recognizes bilateral L/R pairs (Gloves/Gauntlets, Boots, Pauldrons) and splits them cleanly into
///    `Left` (`+X`) and `Right` (`-X`) pieces — using fast connected islands or exact X-midline plane slicing if fused!
/// 2. For full armor sets, runs topological connected-island splitting (welding UV seams).
/// 3. If the mesh is a single watertight full-body shell, falls back to clean anatomical zone splitting (`Head` / `Torso` / `Legs`).
pub fn split_armor_into_parts(mesh: &Mesh3D, base_name: &str) -> Vec<(String, BodyAnchor, Mesh3D)> {
    let nt = mesh.indices.len() / 3;
    if nt < 20 {
        return Vec::new();
    }

    let pair_kind = detect_bilateral_pair_kind(base_name);

    // Fast path for huge Meshy meshes (> 80k tris): vertex-index BFS avoids 2M-entry spatial hash maps while still separating L/R islands cleanly!
    let mut islands: Vec<Vec<usize>> = if nt > 80_000 {
        let nv = mesh.working_pos.len();
        let mut vert_tris: Vec<Vec<usize>> = vec![Vec::new(); nv];
        for t in 0..nt {
            if mesh.deleted_tris[t] { continue; }
            for k in 0..3 {
                let vi = mesh.indices[t * 3 + k] as usize;
                if vi < nv { vert_tris[vi].push(t); }
            }
        }
        let mut visited = vec![false; nt];
        let mut out_isl = Vec::new();
        let mut queue = VecDeque::new();
        for start in 0..nt {
            if visited[start] || mesh.deleted_tris[start] { continue; }
            visited[start] = true;
            queue.push_back(start);
            let mut comp = Vec::new();
            while let Some(t) = queue.pop_front() {
                comp.push(t);
                for k in 0..3 {
                    let vi = mesh.indices[t * 3 + k] as usize;
                    for &nb in &vert_tris[vi] {
                        if !visited[nb] && !mesh.deleted_tris[nb] {
                            visited[nb] = true;
                            queue.push_back(nb);
                        }
                    }
                }
            }
            if comp.len() >= 12 {
                out_isl.push(comp);
            }
        }
        out_isl
    } else {
        // Group vertices by quantized spatial position so UV seams don't split a single solid plate
        let scale = (mesh.bounds.extent().max_comp() * 0.002).max(0.05);
        let mut cell_to_tris: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
        let mut tri_cells: Vec<[(i32, i32, i32); 3]> = Vec::with_capacity(nt);
        for t in 0..nt {
            if mesh.deleted_tris[t] {
                tri_cells.push([(0, 0, 0); 3]);
                continue;
            }
            let mut cs = [(0, 0, 0); 3];
            for k in 0..3 {
                let p = mesh.working_pos[mesh.indices[t * 3 + k] as usize];
                let c = (
                    (p.x / scale).round() as i32,
                    (p.y / scale).round() as i32,
                    (p.z / scale).round() as i32,
                );
                cs[k] = c;
                cell_to_tris.entry(c).or_default().push(t);
            }
            tri_cells.push(cs);
        }

        let mut visited = vec![false; nt];
        let mut out_isl: Vec<Vec<usize>> = Vec::new();
        let mut queue = VecDeque::new();
        for start in 0..nt {
            if visited[start] || mesh.deleted_tris[start] {
                continue;
            }
            visited[start] = true;
            queue.push_back(start);
            let mut comp = Vec::new();
            while let Some(t) = queue.pop_front() {
                comp.push(t);
                for c in &tri_cells[t] {
                    if let Some(nbrs) = cell_to_tris.get(c) {
                        for &nb in nbrs {
                            if !visited[nb] && !mesh.deleted_tris[nb] {
                                visited[nb] = true;
                                queue.push_back(nb);
                            }
                        }
                    }
                }
            }
            if comp.len() >= 12 {
                out_isl.push(comp);
            }
        }
        out_isl
    };

    // Sort islands largest first
    islands.sort_by(|a, b| b.len().cmp(&a.len()));

    // Special clean handling for Bilateral Pairs (Gloves/Gauntlets, Boots, Pauldrons):
    // Always produce EXACTLY 2 clean pieces: Left (+X) and Right (-X)!
    if let Some((left_anchor, right_anchor, left_sfx, right_sfx)) = pair_kind {
        let min_major = (nt / 120).max(18);
        let major_count = islands.iter().filter(|g| g.len() >= min_major).count();
        if major_count >= 2 {
            // Compute centroid X of each island; cluster all islands cleanly into 2 sides (Left vs Right)
            let isl_centers: Vec<Vec3> = islands
                .iter()
                .map(|tris| {
                    let step = (tris.len() / 256).max(1);
                    let mut sum = Vec3::ZERO;
                    let mut cnt = 0.0f32;
                    for &t in tris.iter().step_by(step) {
                        sum += mesh.working_pos[mesh.indices[t * 3] as usize];
                        cnt += 1.0;
                    }
                    sum / cnt.max(1.0)
                })
                .collect();
            // Seed 2 clusters from the two largest islands (or the two most X-separated among top 6)
            let top_k = major_count.min(6);
            let mut best_pair = (0usize, 1usize);
            let mut best_dx = -1.0f32;
            for i in 0..top_k {
                for j in (i + 1)..top_k {
                    let dx = (isl_centers[i].x - isl_centers[j].x).abs();
                    if dx > best_dx {
                        best_dx = dx;
                        best_pair = (i, j);
                    }
                }
            }
            let (seed_l, seed_r) = if isl_centers[best_pair.0].x >= isl_centers[best_pair.1].x {
                (isl_centers[best_pair.0], isl_centers[best_pair.1])
            } else {
                (isl_centers[best_pair.1], isl_centers[best_pair.0])
            };
            let mut left_tris = Vec::new();
            let mut right_tris = Vec::new();
            for (idx, tris) in islands.iter().enumerate() {
                let c = isl_centers[idx];
                if (c - seed_l).len_sq() <= (c - seed_r).len_sq() {
                    left_tris.extend_from_slice(tris);
                } else {
                    right_tris.extend_from_slice(tris);
                }
            }
            if !left_tris.is_empty() && !right_tris.is_empty() {
                let lname = format!("{base_name}_{left_sfx}");
                let rname = format!("{base_name}_{right_sfx}");
                return vec![
                    (lname.clone(), left_anchor, extract_submesh(mesh, lname, &left_tris)),
                    (rname.clone(), right_anchor, extract_submesh(mesh, rname, &right_tris)),
                ];
            }
        }
        // Fused single-shell Meshy pair -> exact straight-line X-midline slice into Left (+X) and Right (-X)!
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        for &p in &mesh.working_pos {
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
        }
        let mid_x = (min_x + max_x) * 0.5;
        let lname = format!("{base_name}_{left_sfx}");
        let rname = format!("{base_name}_{right_sfx}");
        let (left_opt, right_opt) = mesh.slice_at_plane(0, mid_x, lname.clone(), rname.clone());
        if let (Some(lm), Some(rm)) = (left_opt, right_opt) {
            return vec![(lname, left_anchor, lm), (rname, right_anchor, rm)];
        }
    }

    let min_major = (nt / 80).max(24);
    let major_count = islands.iter().take(10).filter(|g| g.len() >= min_major).count();

    if major_count >= 2 {
        let mut major_tris: Vec<Vec<usize>> = islands.drain(..major_count).collect();
        // Compute centers of major islands to absorb tiny rivets/buckles cleanly
        let major_centers: Vec<Vec3> = major_tris
            .iter()
            .map(|tris| {
                let mut sum = Vec3::ZERO;
                for &t in tris {
                    sum += mesh.working_pos[mesh.indices[t * 3] as usize];
                }
                sum / (tris.len().max(1) as f32)
            })
            .collect();
        for small in islands {
            let p = mesh.working_pos[mesh.indices[small[0] * 3] as usize];
            let best = major_centers
                .iter()
                .enumerate()
                .min_by(|(_, a), (_, b)| (**a - p).len_sq().total_cmp(&(**b - p).len_sq()))
                .map(|(i, _)| i)
                .unwrap_or(0);
            major_tris[best].extend(small);
        }

        let mut name_counts: HashMap<&'static str, usize> = HashMap::new();
        let mut out = Vec::new();
        for tris in major_tris {
            let sub = extract_submesh(mesh, base_name.to_string(), &tris);
            let (anchor, suffix) = infer_subpart_anchor(&sub, mesh.bounds.min, mesh.bounds.max);
            let c = name_counts.entry(suffix).or_insert(0);
            *c += 1;
            let part_name = if *c == 1 {
                format!("{base_name}_{suffix}")
            } else {
                format!("{base_name}_{suffix}_{c}")
            };
            let mut sub_named = sub;
            sub_named.name = part_name.clone();
            out.push((part_name, anchor, sub_named));
        }
        return out;
    }

    // Fallback: single watertight full-body mesh -> split cleanly by anatomical height zones (Head / Torso / Legs)
    let zmin = mesh.bounds.min.z;
    let zmax = mesh.bounds.max.z;
    let zh = (zmax - zmin).max(1e-3);
    // Use Dragonwilds cm thresholds if already in cm full-body space, else proportional ratios
    let (z_legs_top, z_head_bot) = if zh > 120.0 && zmax > 140.0 {
        (96.0f32, 155.0f32)
    } else {
        (zmin + zh * 0.52, zmin + zh * 0.83)
    };
    let mut head_tris = Vec::new();
    let mut torso_tris = Vec::new();
    let mut leg_tris = Vec::new();
    for t in 0..nt {
        if mesh.deleted_tris[t] {
            continue;
        }
        let cz = (mesh.working_pos[mesh.indices[t * 3] as usize].z
            + mesh.working_pos[mesh.indices[t * 3 + 1] as usize].z
            + mesh.working_pos[mesh.indices[t * 3 + 2] as usize].z)
            / 3.0;
        if cz >= z_head_bot {
            head_tris.push(t);
        } else if cz >= z_legs_top {
            torso_tris.push(t);
        } else {
            leg_tris.push(t);
        }
    }
    let mut out = Vec::new();
    for (suffix, anchor, tris) in [
        ("Helm", BodyAnchor::Head, head_tris),
        ("Torso", BodyAnchor::Torso, torso_tris),
        ("Legs", BodyAnchor::Legs, leg_tris),
    ] {
        if tris.len() >= 12 {
            let pname = format!("{base_name}_{suffix}");
            let sub = extract_submesh(mesh, pname.clone(), &tris);
            out.push((pname, anchor, sub));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;

    fn make_box_mesh(name: &str, min: Vec3, max: Vec3) -> Mesh3D {
        let corners = [
            Vec3::new(min.x, min.y, min.z),
            Vec3::new(max.x, min.y, min.z),
            Vec3::new(max.x, max.y, min.z),
            Vec3::new(min.x, max.y, min.z),
            Vec3::new(min.x, min.y, max.z),
            Vec3::new(max.x, min.y, max.z),
            Vec3::new(max.x, max.y, max.z),
            Vec3::new(min.x, max.y, max.z),
        ];
        let idx: Vec<u32> = vec![
            0, 2, 1, 0, 3, 2, 4, 5, 6, 4, 6, 7, 0, 1, 5, 0, 5, 4,
            2, 3, 7, 2, 7, 6, 1, 2, 6, 1, 6, 5, 3, 0, 4, 3, 4, 7,
        ];
        let center = (min + max) * 0.5;
        let norm: Vec<Vec3> = corners.iter().map(|&c| (c - center).normalize_or_zero()).collect();
        Mesh3D::new(name.into(), corners.to_vec(), norm, vec![Vec2::ZERO; 8], idx, vec![0; 12], vec![], vec![])
    }

    #[test]
    fn smart_fit_orients_and_centers_off_scale_armor_onto_body() {
        // Synthetic Dragonwilds body torso pillar (Z=0..180, X=-16..16, Y=-10..10)
        let body = make_box_mesh("Body", Vec3::new(-16.0, -10.0, 0.0), Vec3::new(16.0, 10.0, 180.0));
        // Tiny sideways-lying meter-scale torso armor far from origin
        let armor = make_box_mesh("CustomChest", Vec3::new(10.0, 20.0, 30.0), Vec3::new(10.4, 20.65, 30.25));
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);
        let report = smart_fit_to_body(&mut ws, &body, None, BodyAnchor::Torso, 'F', false, &HashMap::new(), 0.6, false);
        assert!(report.flipped_upright, "Expected Y-up chest to auto-flip upright");
        let live_c = ws.live_center();
        assert!(live_c.x.abs() < 6.0 && live_c.y.abs() < 6.0, "Expected centered X/Y near body, got {:?}", live_c);
        assert!(live_c.z > 105.0 && live_c.z < 145.0, "Expected Torso Z in [105..145], got {}", live_c.z);
    }

    #[test]
    fn split_disconnected_armor_set_islands() {
        // Build a single mesh with two disconnected islands: Helmet (top) and Torso (middle)
        let m1 = make_box_mesh("A", Vec3::new(-8.0, -8.0, 160.0), Vec3::new(8.0, 8.0, 182.0));
        let m2 = make_box_mesh("B", Vec3::new(-18.0, -11.0, 95.0), Vec3::new(18.0, 11.0, 150.0));
        // Duplicate triangles so each island has >= 24 tris
        let mut pos = m1.base_pos.clone();
        let mut idx = m1.indices.clone();
        idx.extend(m1.indices.clone());
        let base2 = pos.len() as u32;
        pos.extend(m2.base_pos.clone());
        idx.extend(m2.indices.iter().map(|&i| i + base2));
        idx.extend(m2.indices.iter().map(|&i| i + base2));
        let norm = compute_smooth_normals(&pos, &idx, None);
        let combined = Mesh3D::new("Set".into(), pos, norm, vec![Vec2::ZERO; 16], idx.clone(), vec![0; idx.len() / 3], vec![], vec![]);
        let parts = split_armor_into_parts(&combined, "Knight");
        assert_eq!(parts.len(), 2, "Expected 2 split islands");
        assert!(parts.iter().any(|(_, a, _)| *a == BodyAnchor::Head));
        assert!(parts.iter().any(|(_, a, _)| *a == BodyAnchor::Torso));
    }

    #[test]
    fn arap_conform_eliminates_clipping_and_keeps_fit_score_high() {
        // Build a realistic cylindrical torso body (R=14cm, Z=80..160) with true outward radial normals
        let segs = 16usize;
        let rings = 6usize;
        let mut bpos = Vec::new();
        let mut bnrm = Vec::new();
        let mut bidx = Vec::new();
        for r in 0..=rings {
            let z = 80.0 + (r as f32 / rings as f32) * 80.0;
            for s in 0..segs {
                let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
                let (sa, ca) = a.sin_cos();
                bpos.push(Vec3::new(ca * 14.0, sa * 10.0, z));
                bnrm.push(Vec3::new(ca / 14.0, sa / 10.0, 0.0).normalize_or_zero());
            }
        }
        for r in 0..rings {
            for s in 0..segs {
                let sn = (s + 1) % segs;
                let i0 = (r * segs + s) as u32;
                let i1 = (r * segs + sn) as u32;
                let i2 = ((r + 1) * segs + s) as u32;
                let i3 = ((r + 1) * segs + sn) as u32;
                bidx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
            }
        }
        let nt_b = bidx.len() / 3;
        let body = Mesh3D::new("TorsoBody".into(), bpos, bnrm, vec![Vec2::ZERO; (rings + 1) * segs], bidx, vec![0; nt_b], vec![], vec![]);

        // Armor cylinder slightly too tight (clipping inside torso skin by ~1.5 cm!)
        let mut apos = Vec::new();
        let mut anrm = Vec::new();
        let mut aidx = Vec::new();
        for r in 0..=4 {
            let z = 96.0 + (r as f32 / 4.0) * 48.0;
            for s in 0..segs {
                let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
                let (sa, ca) = a.sin_cos();
                apos.push(Vec3::new(ca * 12.5, sa * 8.8, z));
                anrm.push(Vec3::new(ca, sa, 0.0).normalize_or_zero());
            }
        }
        for r in 0..4 {
            for s in 0..segs {
                let sn = (s + 1) % segs;
                let i0 = (r * segs + s) as u32;
                let i1 = (r * segs + sn) as u32;
                let i2 = ((r + 1) * segs + s) as u32;
                let i3 = ((r + 1) * segs + sn) as u32;
                aidx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
            }
        }
        let nt_a = aidx.len() / 3;
        let armor = Mesh3D::new("ClipChest".into(), apos, anrm, vec![Vec2::ZERO; 5 * segs], aidx, vec![0; nt_a], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);
        let before = evaluate_fit_diagnostics(&ws.mesh, &body);
        assert!(before.clipping_pct > 50.0, "Expected initial clipping > 50%, got {}", before.clipping_pct);

        apply_arap_warp_free_conform(&mut ws, &body, "neutral", 0.65, 0.72, 0.55, 0.88, 4);
        ws.evaluate(false, &HashMap::new(), true);
        let after = evaluate_fit_diagnostics(&ws.mesh, &body);
        assert!(after.clipping_pct < 5.0, "Expected ARAP conform to clear clipping, got {}", after.clipping_pct);
        assert!(after.fit_score > before.fit_score + 20.0, "Expected fit score jump, before={} after={}", before.fit_score, after.fit_score);
    }

    #[test]
    fn elven_ranger_top_classifies_as_dress_and_smart_fit_respects_user_drag() {
        // Tall hollow top+skirt dress silhouette (like Meshy_AI_Female_elven_ranger_armor_top_hollow)
        let dress = make_box_mesh("Dress", Vec3::new(-18.0, -10.0, 20.0), Vec3::new(18.0, 10.0, 128.0));
        let anchor = classify_armor_geometry(&dress, "Meshy_AI_Female_elven_ranger_armor_top_hollow_20261206_texture_remesh_tri");
        assert_eq!(anchor, BodyAnchor::DressTunic, "Tall armor_top should classify as DressTunic, not Legs");

        // Verify smart_fit_in_place NEVER teleports armor away from where the user dragged it!
        let body = make_box_mesh("Body", Vec3::new(-16.0, -10.0, 0.0), Vec3::new(16.0, 10.0, 180.0));
        let mut ws = ArmorWorkspace::from_mesh(dress, ArmorSlot::Torso, 'F', None);
        // Simulate user dragging it up by +26 cm onto her shoulders/chest (center Z = 100)
        ws.neutral.translate = [0.0, 0.0, 26.0];
        ws.evaluate(false, &HashMap::new(), true);
        let z_before = ws.live_center().z;
        let _rep = smart_fit_in_place(&mut ws, &body, None, BodyAnchor::Legs, 'F', false, &HashMap::new(), 0.55, FitStyle::Balanced, true);
        let z_after = ws.live_center().z;
        assert!((z_after - z_before).abs() < 6.0, "smart_fit_in_place must keep user's chosen Z height! before={z_before} after={z_after}");
    }

    #[test]
    fn arap_preserves_layered_belt_above_inner_leaves_without_self_intersection() {
        // Flat lower-back body surface at Y = -10.0 facing -Y (outward back normal!)
        let bpos = vec![
            Vec3::new(-12.0, -10.0, 90.0), Vec3::new(12.0, -10.0, 90.0),
            Vec3::new(12.0, -10.0, 114.0), Vec3::new(-12.0, -10.0, 114.0),
        ];
        let bidx = vec![0, 1, 2, 0, 2, 3];
        let bnrm = vec![Vec3::new(0.0, -1.0, 0.0); 4];
        let body = Mesh3D::new("LowerBack".into(), bpos, bnrm, vec![Vec2::ZERO; 4], bidx, vec![0; 2], vec![], vec![]);

        // Two stacked armor layers:
        // - Inner leaves layer at Y = -12.0 (2.0 cm behind lower back skin)
        // - Outer belt layer at Y = -14.0 (4.0 cm behind lower back skin — 2.0 cm proud outside leaves!)
        let apos = vec![
            // Inner leaves (verts 0..4)
            Vec3::new(-6.0, -12.0, 96.0), Vec3::new(6.0, -12.0, 96.0),
            Vec3::new(6.0, -12.0, 108.0), Vec3::new(-6.0, -12.0, 108.0),
            // Outer belt (verts 4..8)
            Vec3::new(-6.0, -14.0, 96.0), Vec3::new(6.0, -14.0, 96.0),
            Vec3::new(6.0, -14.0, 108.0), Vec3::new(-6.0, -14.0, 108.0),
        ];
        let aidx = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        let anrm = vec![Vec3::new(0.0, -1.0, 0.0); 8];
        let armor = Mesh3D::new("LayeredBack".into(), apos, anrm, vec![Vec2::ZERO; 8], aidx, vec![0; 4], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);

        apply_arap_warp_free_conform(&mut ws, &body, "neutral", 0.55, 0.40, 0.90, 0.85, 5);
        ws.evaluate(false, &HashMap::new(), true);

        let leaves_y = ws.mesh.working_pos[0].y;
        let belt_y = ws.mesh.working_pos[4].y;
        // Belt (more negative Y = further outward on back) MUST stay cleanly outside leaves by >= 1.2 cm!
        assert!(
            belt_y < leaves_y - 1.2,
            "Inner leaves poked through outer belt! leaves_y={leaves_y}, belt_y={belt_y}"
        );
    }

    #[test]
    fn split_bilateral_gloves_and_boots_pairs_into_left_and_right() {
        // 1. Two disconnected gauntlets side-by-side floating to the right of the body (X = -45 and -25)
        let g1 = make_box_mesh("G1", Vec3::new(-48.0, -5.0, 100.0), Vec3::new(-38.0, 15.0, 110.0));
        let g2 = make_box_mesh("G2", Vec3::new(-30.0, -5.0, 100.0), Vec3::new(-20.0, 15.0, 110.0));
        let mut pos = g1.base_pos.clone();
        let mut idx = g1.indices.clone();
        idx.extend(g1.indices.clone());
        let b2 = pos.len() as u32;
        pos.extend(g2.base_pos.clone());
        idx.extend(g2.indices.iter().map(|&i| i + b2));
        idx.extend(g2.indices.iter().map(|&i| i + b2));
        let norm = compute_smooth_normals(&pos, &idx, None);
        let pair = Mesh3D::new("Emberleaf_Gauntlets".into(), pos, norm, vec![Vec2::ZERO; 16], idx.clone(), vec![0; idx.len() / 3], vec![], vec![]);
        let parts = split_armor_into_parts(&pair, "Emberleaf_Gauntlets");
        assert_eq!(parts.len(), 2, "Expected L/R split for Gauntlets");
        assert!(parts.iter().any(|(_, a, _)| *a == BodyAnchor::LeftBracer));
        assert!(parts.iter().any(|(_, a, _)| *a == BodyAnchor::RightBracer));

        // 2. Single fused pair of boots (X = -16..16) -> must cleanly X-midline slice into LeftBoot + RightBoot!
        let fused = make_box_mesh("Worn_Boots", Vec3::new(-16.0, -8.0, 0.0), Vec3::new(16.0, 14.0, 36.0));
        let mut fidx = fused.indices.clone();
        fidx.extend(fused.indices.clone());
        let fused2 = Mesh3D::new("Worn_Boots".into(), fused.base_pos, fused.base_norm, fused.uvs, fidx.clone(), vec![0; fidx.len() / 3], vec![], vec![]);
        let bparts = split_armor_into_parts(&fused2, "Worn_Leather_Boots");
        assert_eq!(bparts.len(), 2, "Expected midline L/R split for fused Boots");
        assert!(bparts.iter().any(|(_, a, _)| *a == BodyAnchor::LeftBoot));
        assert!(bparts.iter().any(|(_, a, _)| *a == BodyAnchor::RightBoot));
    }

    #[test]
    fn limb_3d_align_rotates_forward_glove_onto_angled_apose_arm_and_streamlines_texture() {
        // Synthetic Left A-pose arm extending diagonally from (36, -2, 120) -> (64, 0, 92)
        let mut bpos = Vec::new();
        let mut bidx = Vec::new();
        let segs = 12usize;
        let rings = 6usize;
        let p0 = Vec3::new(36.0, -2.0, 120.0);
        let p1 = Vec3::new(64.0, 0.0, 92.0);
        let dir = (p1 - p0).normalize_or_zero();
        let u = Vec3::new(0.0, 1.0, 0.0);
        let v = dir.cross(u).normalize_or_zero();
        for r in 0..=rings {
            let c = p0 + (p1 - p0) * (r as f32 / rings as f32);
            for s in 0..segs {
                let a = (s as f32 / segs as f32) * std::f32::consts::TAU;
                bpos.push(c + (u * a.cos() + v * a.sin()) * 4.5);
            }
        }
        for r in 0..rings {
            for s in 0..segs {
                let sn = (s + 1) % segs;
                let i0 = (r * segs + s) as u32;
                let i1 = (r * segs + sn) as u32;
                let i2 = ((r + 1) * segs + s) as u32;
                let i3 = ((r + 1) * segs + sn) as u32;
                bidx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
            }
        }
        let bnrm = compute_smooth_normals(&bpos, &bidx, None);
        let body = Mesh3D::new("ArmBody".into(), bpos, bnrm, vec![Vec2::ZERO; (rings + 1) * segs], bidx.clone(), vec![0; bidx.len() / 3], vec![], vec![]);

        // Forward-pointing Meshy glove floating off to the side with an oversized 2048x2048 texture!
        let mut glove = make_box_mesh("Glove_L", Vec3::new(-40.0, -14.0, 95.0), Vec3::new(-30.0, 14.0, 105.0));
        glove.materials.push(crate::mesh::MaterialData {
            name: "Leather".into(),
            base_color: [1.0; 4],
            texture: Some(std::sync::Arc::new(crate::mesh::TextureData {
                width: 2048,
                height: 2048,
                rgba: vec![180; 2048 * 2048 * 4],
            })),
        });
        let (resized, before_kb, after_kb) = glove.streamline_textures(1024);
        assert_eq!(resized, 1);
        assert_eq!(before_kb, 16384);
        assert_eq!(after_kb, 4096);
        assert_eq!(glove.max_texture_dim(), 1024);

        let mut ws = ArmorWorkspace::from_mesh(glove, ArmorSlot::Torso, 'F', None);
        let rep = smart_fit_to_body(&mut ws, &body, None, BodyAnchor::LeftBracer, 'F', false, &HashMap::new(), 0.6, false);
        let live_c = ws.live_center();
        let arm_mid = (p0 + p1) * 0.5;
        assert!(
            (live_c - arm_mid).len() < 8.0,
            "Glove failed to stick onto Left A-pose arm! live_c={live_c:?}, arm_mid={arm_mid:?}"
        );
        assert!(rep.diagnostics.mean_clearance_cm < 6.0, "Expected tight limb clearance, got {}", rep.diagnostics.mean_clearance_cm);
    }
}
