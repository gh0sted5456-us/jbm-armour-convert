use crate::armor_set::BodyAnchor;
use crate::math::{Vec2, Vec3};
use crate::mesh::{ArmorWorkspace, Mesh3D, compute_smooth_normals};
use rayon::prelude::*;
use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug)]
pub struct SmartFitReport {
    #[allow(dead_code)]
    pub anchor: BodyAnchor,
    pub flipped_upright: bool,
    pub yaw_deg: f32,
    #[allow(dead_code)]
    pub scale: [f32; 3],
    pub pushed_verts: usize,
    pub morphs_projected: usize,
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
    if s.contains("leg") || s.contains("pant") || s.contains("greave") || s.contains("chap") || s.contains("skirt") || s.contains("lower") {
        return BodyAnchor::Legs;
    }
    if s.contains("chest") || s.contains("cuirass") || s.contains("platebody") || s.contains("torso") || s.contains("vest") || s.contains("tunic") || s.contains("hauberk") || s.contains("chainbody") {
        return BodyAnchor::Torso;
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
        _ => (fallback_min, fallback_max),
    }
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

/// Full Geometry-Aware Smart Auto-Fit:
/// 1. Auto-detects upright (Y-up vs Z-up) and best yaw facing (`0°/90°/180°/-90°`) against the real body
/// 2. Computes spike-resistant percentile shell scale against the live Dragonwilds body/head slice
/// 3. Runs fast Rayon coordinate-descent surface alignment against the body BVH
/// 4. Optionally conforms loose shell smoothly onto body + pushes out remaining skin clipping
/// 5. Projects all M429/M438 JBM morphs onto the fitted armor!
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
    ws.push_undo();
    // Reset prior neutral transform & sculpt so Smart Fit computes a clean, deterministic fit
    ws.neutral.translate = [0.0; 3];
    ws.neutral.rotate_deg = [0.0; 3];
    ws.neutral.scale = [1.0, 1.0, 1.0];
    ws.neutral.inflate = 0.0;
    ws.neutral.sculpt.clear();
    ws.config.slot = anchor.default_slot();
    ws.config.sex = sex;

    // 1. Auto-upright check (Y-up mesh that needs 90° X flip into Z-up)
    let mut flipped_upright = false;
    let raw_ext = ws.mesh.bounds.extent();
    let expects_tall = matches!(
        anchor,
        BodyAnchor::FullBody | BodyAnchor::Torso | BodyAnchor::Legs | BodyAnchor::BackCape | BodyAnchor::LeftBoot | BodyAnchor::RightBoot
    );
    if expects_tall && raw_ext.y > raw_ext.z * 1.25 && raw_ext.y > raw_ext.x * 0.75 {
        ws.mesh.flip_yz_upright();
        flipped_upright = true;
    }

    let ref_mesh = if anchor == BodyAnchor::Head {
        head.unwrap_or(body)
    } else {
        body
    };
    let male = sex == 'M';
    let (tmin, tmax) = real_body_target_box(body, head, anchor, male);
    let t_ext = (tmax - tmin).max(Vec3::splat(2.0));
    let t_center = (tmin + tmax) * 0.5;

    // Sample up to 384 evenly distributed vertices for ultra-fast (<15ms) alignment scoring
    let nv = ws.mesh.base_pos.len();
    let step = (nv / 384).max(1);
    let sample: Vec<Vec3> = ws.mesh.base_pos.iter().step_by(step).copied().collect();

    // 2. Test candidate yaw orientations (0°, 90°, 180°, -90°) using spike-resistant percentile bounds
    let candidate_yaws: &[f32] = match anchor {
        BodyAnchor::LeftShoulder | BodyAnchor::RightShoulder | BodyAnchor::LeftBracer | BodyAnchor::RightBracer => &[0.0, 180.0],
        _ => &[0.0, 90.0, 180.0, -90.0],
    };

    let mut best_score = f32::MAX;
    let mut best_yaw = 0.0f32;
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
        // Use 6th..94th percentile core bounds so giant spikes/crests don't distort scale!
        let (p_lo, p_hi) = robust_percentile_bounds(&rot_pts, 0.06, 0.94);
        let core_ext = (p_hi - p_lo).max(Vec3::splat(1e-3));
        let core_center = (p_lo + p_hi) * 0.5;

        // Compute primary uniform scale from height (Z), with gentle bounded X/Y aspect adaptation
        let sz = (t_ext.z / core_ext.z).clamp(0.02, 250.0);
        let sx_raw = (t_ext.x / core_ext.x).clamp(0.02, 250.0);
        let sy_raw = (t_ext.y / core_ext.y).clamp(0.02, 250.0);
        let base_s = match anchor {
            BodyAnchor::Head | BodyAnchor::WaistBelt => sx_raw.min(sz),
            BodyAnchor::FullBody => sz,
            _ => sz * 0.65 + sx_raw * 0.35,
        };
        // Allow gentle ±18% anisotropic width/depth adaptation so armor fits Dragonwilds proportions cleanly
        let sx = sx_raw.clamp(base_s * 0.82, base_s * 1.22);
        let sy_s = sy_raw.clamp(base_s * 0.80, base_s * 1.28);
        let sz_s = sz.clamp(base_s * 0.85, base_s * 1.18);
        let cand_scale = Vec3::new(sx, sy_s, sz_s);

        // Compute translation that aligns the scaled core center to the anatomical target center
        let scaled_core_offset = (core_center - ws.mesh.center) * cand_scale;
        let cand_tr = t_center - (ws.mesh.center + scaled_core_offset);

        // Prefer orientations where core X-width >= core Y-depth for bilateral torso/legs/fullbody
        let mut penalty = 0.0f32;
        if matches!(anchor, BodyAnchor::Torso | BodyAnchor::Legs | BodyAnchor::FullBody | BodyAnchor::WaistBelt) {
            if core_ext.y > core_ext.x * 1.12 {
                penalty += 25.0;
            }
        }
        let mut sc = score_alignment(&sample, ws.mesh.center, cand_tr, cand_scale, yaw_rad, ref_mesh, clearance_cm.max(0.8)) + penalty;
        // Prefer keeping the mesh's existing front facing (0°) unless another orientation is clearly >18% better!
        if yaw_deg.abs() > 1.0 {
            sc *= 1.18;
        }
        if sc < best_score {
            best_score = sc;
            best_yaw = yaw_deg;
            best_scale = cand_scale;
            best_tr = cand_tr;
        }
    }

    // 3. Fast coordinate-descent refinement of `(translate X/Y/Z, uniform scale)` against live Body BVH!
    let yaw_rad = best_yaw.to_radians();
    for &step_cm in &[4.0f32, 1.8, 0.7] {
        // Refine X, Y, Z translation
        for axis in 0..3 {
            for dir in [-1.0f32, 1.0] {
                let mut tr = best_tr;
                match axis {
                    0 => tr.x += dir * step_cm,
                    1 => tr.y += dir * step_cm,
                    _ => tr.z += dir * step_cm,
                }
                let sc = score_alignment(&sample, ws.mesh.center, tr, best_scale, yaw_rad, ref_mesh, clearance_cm.max(0.8));
                if sc < best_score {
                    best_score = sc;
                    best_tr = tr;
                }
            }
        }
        // Refine overall scale (±6%, ±3%, ±1.2%)
        let sf = 1.0 + step_cm * 0.015;
        for mult in [sf, 1.0 / sf] {
            let sc_vec = best_scale * mult;
            let sc = score_alignment(&sample, ws.mesh.center, best_tr, sc_vec, yaw_rad, ref_mesh, clearance_cm.max(0.8));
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

    // 4. Optional gentle conform + anti-clipping push-out (extra gentle on rigid helmets/crowns)
    let mut pushed = 0usize;
    if do_conform && anchor != BodyAnchor::Head {
        pushed += ws.form_shape_to_body(ref_mesh, "neutral", clearance_cm.max(0.55), 0.45, 9.0, 0.88);
        ws.evaluate(jbm_f, sliders, false);
    }
    pushed += ws.auto_push_out_clipping(ref_mesh, "neutral", clearance_cm.max(0.45));

    // 5. Project all M429/M438 JBM morphs from the active body
    ws.project_jbm_morphs_from_body(body, sex);
    ws.evaluate(jbm_f, sliders, true);

    SmartFitReport {
        anchor,
        flipped_upright,
        yaw_deg: best_yaw,
        scale: ws.neutral.scale,
        pushed_verts: pushed,
        morphs_projected: ws.mesh.morphs.len(),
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

/// Splits a combined armor mesh into separate selectable pieces:
/// 1. First attempts topological connected-island splitting (welding close vertices within `0.15 cm`).
/// 2. If the mesh is a single watertight shell (common on Meshy AI full-body sets), falls back to
///    clean anatomical zone splitting (`Head` / `Torso` / `Legs`)!
pub fn split_armor_into_parts(mesh: &Mesh3D, base_name: &str) -> Vec<(String, BodyAnchor, Mesh3D)> {
    let nt = mesh.indices.len() / 3;
    if nt < 20 {
        return Vec::new();
    }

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
    let mut islands: Vec<Vec<usize>> = Vec::new();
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
            islands.push(comp);
        }
    }

    // Sort islands largest first and keep up to 10 meaningful parts (merge tiny stray bolts/rivets into nearest major part)
    islands.sort_by(|a, b| b.len().cmp(&a.len()));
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
        let norm = compute_smooth_normals(&corners, &idx, None);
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
}
