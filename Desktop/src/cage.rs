use crate::math::Vec3;
use crate::mesh::{ArmorWorkspace, Mesh3D, clamp_point_outside_body};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// One horizontal anatomical control ring on the interactive 3D Body-Zone Cage.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CageRing {
    pub label: String,
    pub base_z: f32,
    pub center_x: f32,
    pub center_y: f32,
    pub radius_x: f32,
    pub radius_y_front: f32,
    pub radius_y_back: f32,
    /// Live vertical lift/drop (cm)
    pub dz: f32,
    /// Live horizontal X width scale (1.0 = rest, < 1.0 = cinch narrower, > 1.0 = widen)
    pub scale_x: f32,
    /// Live front (+Y) depth scale (bust / belly)
    pub scale_y_front: f32,
    /// Live back (-Y) depth scale (lower back / over-butt)
    pub scale_y_back: f32,
}

impl CageRing {
    pub fn live_z(&self) -> f32 {
        self.base_z + self.dz
    }

    pub fn is_modified(&self) -> bool {
        self.dz.abs() > 1e-3
            || (self.scale_x - 1.0).abs() > 1e-3
            || (self.scale_y_front - 1.0).abs() > 1e-3
            || (self.scale_y_back - 1.0).abs() > 1e-3
    }

    pub fn reset(&mut self) {
        self.dz = 0.0;
        self.scale_x = 1.0;
        self.scale_y_front = 1.0;
        self.scale_y_back = 1.0;
    }

    /// 3D world positions of the 4 draggable handles on this ring:
    /// `[Right (+X), Left (-X), Front (+Y), Back (-Y)]`.
    pub fn handle_positions(&self) -> [Vec3; 4] {
        let z = self.live_z();
        let rx = (self.radius_x * self.scale_x).max(4.0);
        let ryf = (self.radius_y_front * self.scale_y_front).max(4.0);
        let ryb = (self.radius_y_back * self.scale_y_back).max(4.0);
        [
            Vec3::new(self.center_x + rx, self.center_y, z),
            Vec3::new(self.center_x - rx, self.center_y, z),
            Vec3::new(self.center_x, self.center_y + ryf, z),
            Vec3::new(self.center_x, self.center_y - ryb, z),
        ]
    }
}

/// Interactive 3D Body-Zone Lattice Cage (Shoulders, Bust, Underbust, Waist/Belt, Hips/Butt, Hem).
/// Deforms armor smoothly with cubic Hermite Z interpolation, respects Freeze Masks, locks UV seams,
/// keeps pinned Rigid Props (hip pouches, buckles) 100% rigid, and respects Skin Stop!
#[derive(Clone, Debug)]
pub struct BodyCage {
    pub comp_id: u64,
    pub rings: Vec<CageRing>,
    /// Snapshot of working positions & sculpt map when the cage was opened, so dragging any ring
    /// previews live with zero cumulative drift or triangle degradation!
    pub snap_pos: Vec<Vec3>,
    pub snap_sculpt: HashMap<u32, [f32; 3]>,
}

impl BodyCage {
    /// Automatically creates 6 anatomical rings tailored to the active armor's live Z bounds.
    pub fn fit_to_workspace(comp_id: u64, ws: &ArmorWorkspace, target: &str) -> Self {
        let pos = &ws.mesh.working_pos;
        let mut z_min = f32::INFINITY;
        let mut z_max = f32::NEG_INFINITY;
        for &p in pos {
            z_min = z_min.min(p.z);
            z_max = z_max.max(p.z);
        }
        if !z_min.is_finite() || z_max <= z_min + 1.0 {
            z_min = 60.0;
            z_max = 155.0;
        }
        let span = z_max - z_min;

        // Place anatomical rings where they overlap the armor (with sensible fallback spacing)
        let candidate_zones: &[(&str, f32)] = &[
            ("Shoulders", 144.0),
            ("Bust / Chest", 128.0),
            ("Underbust", 116.0),
            ("Waist / Belt", 103.0),
            ("Hips / Butt", 88.0),
            ("Lower Hem", (z_min + span * 0.08).clamp(5.0, 74.0)),
        ];

        let mut z_levels: Vec<(&str, f32)> = candidate_zones
            .iter()
            .copied()
            .filter(|&(_, z)| z >= z_min - 6.0 && z <= z_max + 6.0)
            .collect();
        if z_levels.len() < 3 {
            // Small piece (helmet, bracer, single belt): create 4 evenly spaced rings across its height
            z_levels = vec![
                ("Top", z_max - span * 0.05),
                ("Upper-Mid", z_min + span * 0.66),
                ("Lower-Mid", z_min + span * 0.33),
                ("Bottom", z_min + span * 0.05),
            ];
        }
        // Sort ascending by Z so interpolation between rings[k] and rings[k+1] is strictly monotonic!
        z_levels.sort_by(|a, b| a.1.total_cmp(&b.1));

        let band_half = (span / (z_levels.len() as f32 * 1.4)).clamp(4.0, 12.0);
        let mut rings = Vec::with_capacity(z_levels.len());
        for (label, bz) in z_levels {
            let mut sx = 0.0f32;
            let mut sy = 0.0f32;
            let mut n = 0.0f32;
            let mut max_rx = 12.0f32;
            let mut max_yf = 10.0f32;
            let mut max_yb = 10.0f32;
            for &p in pos {
                if (p.z - bz).abs() <= band_half {
                    sx += p.x;
                    sy += p.y;
                    n += 1.0;
                }
            }
            let cx = if n > 0.0 { sx / n } else { 0.0 };
            let cy = if n > 0.0 { sy / n } else { 0.0 };
            for &p in pos {
                if (p.z - bz).abs() <= band_half {
                    max_rx = max_rx.max((p.x - cx).abs());
                    if p.y >= cy {
                        max_yf = max_yf.max(p.y - cy);
                    } else {
                        max_yb = max_yb.max(cy - p.y);
                    }
                }
            }
            rings.push(CageRing {
                label: label.to_string(),
                base_z: bz,
                center_x: cx,
                center_y: cy,
                radius_x: (max_rx + 3.0).clamp(10.0, 48.0),
                radius_y_front: (max_yf + 3.0).clamp(8.0, 32.0),
                radius_y_back: (max_yb + 3.0).clamp(8.0, 32.0),
                dz: 0.0,
                scale_x: 1.0,
                scale_y_front: 1.0,
                scale_y_back: 1.0,
            });
        }
        let snap_sculpt = ws.layer(target).map(|l| l.sculpt.clone()).unwrap_or_default();
        Self {
            comp_id,
            rings,
            snap_pos: pos.clone(),
            snap_sculpt,
        }
    }

    pub fn reset_all(&mut self) {
        for r in &mut self.rings {
            r.reset();
        }
    }

    pub fn has_edits(&self) -> bool {
        self.rings.iter().any(|r| r.is_modified())
    }

    /// Evaluates smooth cubic-Hermite `(dz, sx, sy_front, sy_back, cx, cy)` at any world `z`.
    fn sample_at_z(&self, z: f32) -> (f32, f32, f32, f32, f32, f32) {
        let nr = self.rings.len();
        if nr == 0 {
            return (0.0, 1.0, 1.0, 1.0, 0.0, 0.0);
        }
        if z <= self.rings[0].base_z {
            let r = &self.rings[0];
            return (r.dz, r.scale_x, r.scale_y_front, r.scale_y_back, r.center_x, r.center_y);
        }
        if z >= self.rings[nr - 1].base_z {
            let r = &self.rings[nr - 1];
            return (r.dz, r.scale_x, r.scale_y_front, r.scale_y_back, r.center_x, r.center_y);
        }
        for k in 0..(nr - 1) {
            let a = &self.rings[k];
            let b = &self.rings[k + 1];
            if z >= a.base_z && z <= b.base_z {
                let t = ((z - a.base_z) / (b.base_z - a.base_z).max(1e-4)).clamp(0.0, 1.0);
                // Smooth C1 cubic Hermite blend -> silky organic transitions, zero creases!
                let s = t * t * (3.0 - 2.0 * t);
                let lerp = |u: f32, v: f32| u + (v - u) * s;
                return (
                    lerp(a.dz, b.dz),
                    lerp(a.scale_x, b.scale_x),
                    lerp(a.scale_y_front, b.scale_y_front),
                    lerp(a.scale_y_back, b.scale_y_back),
                    lerp(a.center_x, b.center_x),
                    lerp(a.center_y, b.center_y),
                );
            }
        }
        (0.0, 1.0, 1.0, 1.0, 0.0, 0.0)
    }

    /// Applies the live 3D Control Cage smoothly onto `ws` (starting cleanly from `snap_pos`
    /// so repeated ring drags NEVER drift or degrade triangles!).
    /// Respects Freeze Mask (`masked_verts`), Rigid Props (`rigid_props`), UV-seam welding, and Skin Stop!
    pub fn apply_to_workspace(
        &self,
        ws: &mut ArmorWorkspace,
        body: Option<&Mesh3D>,
        target: &str,
        skin_stop: bool,
        clearance_cm: f32,
    ) {
        let nv = ws.mesh.working_pos.len();
        if nv != self.snap_pos.len() || self.rings.is_empty() {
            return;
        }
        let clr = clearance_cm.max(0.15);

        let mut target_pos: Vec<Vec3> = (0..nv)
            .into_par_iter()
            .map(|i| {
                let p = self.snap_pos[i];
                let free_w = 1.0 - ws.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
                if free_w <= 1e-3 {
                    return p;
                }
                let (dz, sx, syf, syb, cx, cy) = self.sample_at_z(p.z);
                let mut q = p;
                q.x = cx + (p.x - cx) * (1.0 + (sx - 1.0) * free_w);
                let sy = if p.y >= cy { syf } else { syb };
                q.y = cy + (p.y - cy) * (1.0 + (sy - 1.0) * free_w);
                q.z = p.z + dz * free_w;
                if skin_stop {
                    if let Some(b) = body {
                        if let Some(clamped) = clamp_point_outside_body(q, b, clr) {
                            q = clamped;
                        }
                    }
                }
                q
            })
            .collect();

        // Keep UV-seam twins airtight & pinned hip pouches/buckles 100% rigid!
        ws.mesh.sync_seam_positions(&mut target_pos);
        ws.mesh.enforce_rigid_props(&self.snap_pos, &mut target_pos);

        // Write cleanly relative to `snap_sculpt` so scrubbing sliders is 100% lossless!
        let mut next_sculpt = self.snap_sculpt.clone();
        for i in 0..nv {
            let d = target_pos[i] - self.snap_pos[i];
            if d.len_sq() > 1e-7 {
                let e = next_sculpt.entry(i as u32).or_insert([0.0; 3]);
                e[0] += d.x;
                e[1] += d.y;
                e[2] += d.z;
            }
        }
        ws.layer_mut(target).sculpt = next_sculpt;
        ws.sync_seam_sculpt(target);
    }

    /// Generates 3D line segments for rendering the glowing anatomical control rings in wgpu.
    pub fn build_ring_lines(&self) -> Vec<[f32; 3]> {
        let mut lines = Vec::new();
        let segs = 40usize;
        for r in &self.rings {
            let z = r.live_z();
            let rx = (r.radius_x * r.scale_x).max(4.0);
            let ryf = (r.radius_y_front * r.scale_y_front).max(4.0);
            let ryb = (r.radius_y_back * r.scale_y_back).max(4.0);
            let pt = |a: f32| -> [f32; 3] {
                let (sa, ca) = a.sin_cos();
                let ry = if sa >= 0.0 { ryf } else { ryb };
                [r.center_x + ca * rx, r.center_y + sa * ry, z]
            };
            for s in 0..segs {
                let a0 = (s as f32 / segs as f32) * std::f32::consts::TAU;
                let a1 = ((s + 1) as f32 / segs as f32) * std::f32::consts::TAU;
                lines.push(pt(a0));
                lines.push(pt(a1));
            }
        }
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;
    use crate::math::Vec2;

    #[test]
    fn body_cage_raises_waist_respects_mask_and_keeps_rigid_pouch_unwarped() {
        // Tunic column (verts 0..4 at waist/bust) + protruding 3D hip pouch (verts 4..8 at Z=90..96)
        let pos = vec![
            Vec3::new(-12.0, 10.0, 102.0), Vec3::new(12.0, 10.0, 102.0),
            Vec3::new(-12.0, 10.0, 130.0), Vec3::new(12.0, 10.0, 130.0),
            // 3D hip pouch box face (4 cm wide x 6 cm tall)
            Vec3::new(14.0, 0.0, 90.0), Vec3::new(18.0, 0.0, 90.0),
            Vec3::new(18.0, 0.0, 96.0), Vec3::new(14.0, 0.0, 96.0),
        ];
        let idx = vec![0, 1, 3, 0, 3, 2, 4, 5, 6, 4, 6, 7];
        let mesh = Mesh3D::new("TunicWithPouch".into(), pos, vec![], vec![Vec2::ZERO; 8], idx, vec![0; 4], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);

        // Pin hip pouch (verts 4..8) as a Rigid Prop!
        ws.mesh.selected_tris[2] = true;
        ws.mesh.selected_tris[3] = true;
        assert_eq!(ws.pin_selected_as_rigid_prop(), 4);

        // Freeze top bust vert 2 with Freeze Mask!
        ws.mesh.masked_verts[2] = 1.0;

        let mut cage = BodyCage::fit_to_workspace(1, &ws, "neutral");
        // Raise waist/hip rings by +8 cm and cinch X by 0.85x
        for r in &mut cage.rings {
            if r.base_z < 110.0 {
                r.dz = 8.0;
                r.scale_x = 0.85;
            }
        }
        cage.apply_to_workspace(&mut ws, None, "neutral", false, 0.55);
        ws.evaluate(false, &HashMap::new(), true);

        // 1. Waist vert 0 must have risen and cinched inward!
        assert!(ws.mesh.working_pos[0].z > 108.0, "Waist should rise ~+8 cm, got {}", ws.mesh.working_pos[0].z);
        assert!(ws.mesh.working_pos[0].x.abs() < 11.0, "Waist should cinch narrower, got x={}", ws.mesh.working_pos[0].x);
        // 2. Masked vert 2 must stay 100% frozen!
        assert!((ws.mesh.working_pos[2].z - 130.0).abs() < 1e-4, "Masked vert moved!");
        // 3. Pinned Rigid Hip Pouch (verts 4..8) must preserve EXACT 4.0 cm width & 6.0 cm height (0% squishing!)
        let pouch_w = (ws.mesh.working_pos[5] - ws.mesh.working_pos[4]).len();
        let pouch_h = (ws.mesh.working_pos[7] - ws.mesh.working_pos[4]).len();
        assert!((pouch_w - 4.0).abs() < 1e-3, "Rigid pouch width distorted: {pouch_w}");
        assert!((pouch_h - 6.0).abs() < 1e-3, "Rigid pouch height distorted: {pouch_h}");
    }
}
