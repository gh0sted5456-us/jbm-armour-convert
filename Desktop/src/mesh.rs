use crate::bvh::Bvh;
use crate::jbm_config::{ArmorSlot, JbmArmorConfig, MaterialSlotConfig};
use crate::math::{Aabb, Mat4, Vec2, Vec3};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::sync::Arc;

pub const JBM3_MORPH_SCALE: f32 = 0.005;

#[derive(Clone, Debug)]
pub struct TextureData {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct MaterialData {
    pub name: String,
    pub base_color: [f32; 4],
    pub texture: Option<Arc<TextureData>>,
}

#[derive(Clone, Debug)]
pub struct SparseMorph {
    pub name: String,
    pub indices: Vec<u32>,
    pub deltas: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TransformLayer {
    pub translate: [f32; 3],
    pub rotate_deg: [f32; 3],
    pub scale: [f32; 3],
    pub inflate: f32,
    pub sculpt: HashMap<u32, [f32; 3]>,
}

impl Default for TransformLayer {
    fn default() -> Self {
        Self {
            translate: [0.0; 3],
            rotate_deg: [0.0; 3],
            scale: [1.0; 3],
            inflate: 0.0,
            sculpt: HashMap::new(),
        }
    }
}

impl TransformLayer {
    pub fn has_effect(&self) -> bool {
        self.translate.iter().any(|v| v.abs() > 1e-4)
            || self.rotate_deg.iter().any(|v| v.abs() > 1e-3)
            || self.scale.iter().any(|v| (v - 1.0).abs() > 1e-4)
            || self.inflate.abs() > 1e-4
            || self.sculpt.values().any(|v| v[0]*v[0] + v[1]*v[1] + v[2]*v[2] > 1e-8)
    }

    pub fn to_override_json(&self) -> Option<Value> {
        if !self.has_effect() {
            return None;
        }
        let mut sculpt: Vec<Value> = self
            .sculpt
            .iter()
            .filter(|(_, v)| v[0]*v[0] + v[1]*v[1] + v[2]*v[2] > 1e-8)
            .map(|(&vi, v)| json!([vi, (v[0]*1e4).round()/1e4, (v[1]*1e4).round()/1e4, (v[2]*1e4).round()/1e4]))
            .collect();
        sculpt.sort_by_key(|v| v[0].as_u64().unwrap_or(0));
        Some(json!({
            "translate": self.translate,
            "scale": self.scale,
            "inflate": self.inflate,
            "sculpt": sculpt,
        }))
    }
}

#[derive(Clone, Debug)]
pub struct Mesh3D {
    pub name: String,
    pub base_pos: Vec<Vec3>,
    pub base_norm: Vec<Vec3>,
    pub uvs: Vec<Vec2>,
    pub indices: Vec<u32>,
    pub tri_materials: Vec<u32>,
    pub materials: Vec<MaterialData>,
    pub morphs: Vec<SparseMorph>,
    pub morph_index: HashMap<String, usize>,
    pub working_pos: Vec<Vec3>,
    pub working_norm: Vec<Vec3>,
    pub deleted_tris: Vec<bool>,
    pub selected_tris: Vec<bool>,
    pub masked_verts: Vec<f32>,
    pub rigid_props: Vec<Vec<u32>>,
    pub bounds: Aabb,
    pub center: Vec3,
    pub neighbors: Option<Vec<Vec<u32>>>,
    pub seam_groups: Option<Vec<Vec<u32>>>,
    pub bvh: Option<Bvh>,
    pub gpu_version: u64,
}

impl Mesh3D {
    pub fn new(
        name: String,
        positions: Vec<Vec3>,
        mut normals: Vec<Vec3>,
        mut uvs: Vec<Vec2>,
        indices: Vec<u32>,
        tri_materials: Vec<u32>,
        materials: Vec<MaterialData>,
        morphs: Vec<SparseMorph>,
    ) -> Self {
        let nv = positions.len();
        let nt = indices.len() / 3;
        if uvs.len() != nv {
            uvs.resize(nv, Vec2::ZERO);
        }
        if normals.len() != nv {
            normals = compute_smooth_normals(&positions, &indices, None);
        }
        let mut bounds = Aabb::EMPTY;
        for &p in &positions {
            bounds.expand_point(p);
        }
        let center = if nv > 0 { bounds.center() } else { Vec3::ZERO };
        let morph_index = morphs
            .iter()
            .enumerate()
            .map(|(i, m)| (m.name.clone(), i))
            .collect();
        let mut mesh = Self {
            name,
            working_pos: positions.clone(),
            working_norm: normals.clone(),
            base_pos: positions,
            base_norm: normals,
            uvs,
            indices,
            tri_materials: if tri_materials.len() == nt { tri_materials } else { vec![0; nt] },
            materials: if materials.is_empty() {
                vec![MaterialData { name: "Material_0".into(), base_color: [0.72, 0.76, 0.80, 1.0], texture: None }]
            } else {
                materials
            },
            morphs,
            morph_index,
            deleted_tris: vec![false; nt],
            selected_tris: vec![false; nt],
            masked_verts: vec![0.0; nv],
            rigid_props: Vec::new(),
            bounds,
            center,
            neighbors: None,
            seam_groups: None,
            bvh: None,
            gpu_version: 1,
        };
        mesh.rebuild_bvh();
        mesh
    }

    pub fn active_tri_count(&self) -> usize {
        self.deleted_tris.iter().filter(|&&d| !d).count()
    }

    pub fn selected_tri_count(&self) -> usize {
        self.selected_tris.iter().enumerate().filter(|&(i, &s)| s && !self.deleted_tris[i]).count()
    }

    /// Enforces Rigid-Prop preservation on any pinned 3D accessories (hip pouches, buckles,
    /// daggers, brooches): each pinned group translates rigidly by its average attachment shift
    /// so protruding 3D pouches NEVER squish, flatten, or lose structure during fitting!
    pub fn enforce_rigid_props(&self, start_pos: &[Vec3], target_pos: &mut [Vec3]) {
        for grp in &self.rigid_props {
            if grp.is_empty() {
                continue;
            }
            let mut sum_delta = Vec3::ZERO;
            let mut n = 0.0f32;
            for &vi in grp {
                let idx = vi as usize;
                if let (Some(&s), Some(&t)) = (start_pos.get(idx), target_pos.get(idx)) {
                    sum_delta += t - s;
                    n += 1.0;
                }
            }
            if n > 0.0 {
                let avg_delta = sum_delta / n;
                for &vi in grp {
                    let idx = vi as usize;
                    if let (Some(&s), Some(t)) = (start_pos.get(idx), target_pos.get_mut(idx)) {
                        *t = s + avg_delta;
                    }
                }
            }
        }
    }

    pub fn is_vert_rigid(&self, vi: u32) -> bool {
        self.rigid_props.iter().any(|g| g.contains(&vi))
    }

    pub fn masked_vert_count(&self) -> usize {
        self.masked_verts.iter().filter(|&&m| m > 0.05).count()
    }

    pub fn rebuild_bvh(&mut self) {
        self.bvh = Some(Bvh::build(&self.working_pos, &self.indices, Some(&self.deleted_tris)));
    }

    /// Groups coincident vertices (within 0.02 cm, e.g. UV seams & hard edges) so sculpting,
    /// smoothing, shrinking, and ARAP conform keep seam vertices 100% locked together with ZERO cracks!
    pub fn ensure_seam_groups(&mut self) -> &[Vec<u32>] {
        if self.seam_groups.is_none() {
            let mut buckets: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::with_capacity(self.base_pos.len());
            for (i, &p) in self.base_pos.iter().enumerate() {
                let k = ((p.x * 50.0).round() as i32, (p.y * 50.0).round() as i32, (p.z * 50.0).round() as i32);
                buckets.entry(k).or_default().push(i as u32);
            }
            let groups: Vec<Vec<u32>> = buckets.into_values().filter(|g| g.len() > 1).collect();
            self.seam_groups = Some(groups);
        }
        self.seam_groups.as_deref().unwrap()
    }

    /// Locks all coincident UV-seam vertices to their exact shared average position so seams NEVER tear!
    pub fn sync_seam_positions(&mut self, pts: &mut [Vec3]) {
        self.ensure_seam_groups();
        if let Some(ref groups) = self.seam_groups {
            for grp in groups {
                let mut avg = Vec3::ZERO;
                let mut n = 0.0f32;
                for &vi in grp {
                    if let Some(&p) = pts.get(vi as usize) {
                        avg += p;
                        n += 1.0;
                    }
                }
                if n > 1.0 {
                    avg = avg / n;
                    for &vi in grp {
                        if let Some(slot) = pts.get_mut(vi as usize) {
                            *slot = avg;
                        }
                    }
                }
            }
        }
    }

    /// Seam-welded 1-ring vertex adjacency: vertices on either side of a UV seam share ALL
    /// real 3D neighbors across the seam (excluding zero-length coincident seam duplicates).
    pub fn ensure_neighbors(&mut self) -> &[Vec<u32>] {
        if self.neighbors.is_none() {
            let nv = self.base_pos.len();
            let mut buckets: HashMap<(i32, i32, i32), Vec<u32>> = HashMap::with_capacity(nv);
            let mut canon = vec![0u32; nv];
            for (i, &p) in self.base_pos.iter().enumerate() {
                let k = ((p.x * 50.0).round() as i32, (p.y * 50.0).round() as i32, (p.z * 50.0).round() as i32);
                let grp = buckets.entry(k).or_default();
                grp.push(i as u32);
                canon[i] = grp[0];
            }
            let mut cadj: HashMap<u32, Vec<u32>> = HashMap::with_capacity(buckets.len());
            for t in 0..(self.indices.len() / 3) {
                if self.deleted_tris.get(t).copied().unwrap_or(false) {
                    continue;
                }
                let a = canon[self.indices[t * 3] as usize];
                let b = canon[self.indices[t * 3 + 1] as usize];
                let c = canon[self.indices[t * 3 + 2] as usize];
                for &(u, v) in &[(a, b), (b, c), (c, a), (b, a), (c, b), (a, c)] {
                    if u == v { continue; }
                    let list = cadj.entry(u).or_default();
                    if !list.contains(&v) {
                        list.push(v);
                    }
                }
            }
            let mut adj: Vec<Vec<u32>> = vec![Vec::new(); nv];
            for i in 0..nv {
                if let Some(list) = cadj.get(&canon[i]) {
                    adj[i] = list.clone();
                }
            }
            self.neighbors = Some(adj);
            if self.seam_groups.is_none() {
                self.seam_groups = Some(buckets.into_values().filter(|g| g.len() > 1).collect());
            }
        }
        self.neighbors.as_deref().unwrap()
    }

    pub fn apply_morph(&mut self, name: &str, weight: f32) {
        if weight.abs() < 1e-5 {
            return;
        }
        if let Some(&idx) = self.morph_index.get(name) {
            let m = &self.morphs[idx];
            for (&vi, &d) in m.indices.iter().zip(m.deltas.iter()) {
                let p = &mut self.working_pos[vi as usize];
                p.x += d[0] * weight;
                p.y += d[1] * weight;
                p.z += d[2] * weight;
            }
        }
    }

    pub fn deform_body(&mut self, jbm_standard: bool, sliders: &HashMap<String, f32>) {
        self.working_pos.copy_from_slice(&self.base_pos);
        if jbm_standard {
            self.apply_morph("JBM_F_StandardShape", 1.0);
        }
        for (name, &w) in sliders {
            if w.abs() > 1e-4 {
                self.apply_morph(name, w);
            }
        }
        self.working_norm = compute_smooth_normals(&self.working_pos, &self.indices, None);
        self.rebuild_bvh();
        self.gpu_version += 1;
    }

    pub fn recompute_bounds(&mut self) {
        let mut bb = Aabb::EMPTY;
        for &p in &self.base_pos {
            bb.expand_point(p);
        }
        self.bounds = bb;
        self.center = if self.base_pos.is_empty() { Vec3::ZERO } else { bb.center() };
    }

    /// Flip Y and Z axes (fixes models imported sideways/lying flat from Meshy or Blender).
    pub fn flip_yz_upright(&mut self) {
        for p in &mut self.base_pos {
            *p = Vec3::new(p.x, p.z, p.y);
        }
        for t in 0..(self.indices.len() / 3) {
            self.indices.swap(t * 3 + 1, t * 3 + 2);
        }
        self.base_norm = compute_smooth_normals(&self.base_pos, &self.indices, Some(&self.deleted_tris));
        self.working_pos.copy_from_slice(&self.base_pos);
        self.working_norm.copy_from_slice(&self.base_norm);
        self.recompute_bounds();
        self.rebuild_bvh();
        self.gpu_version += 1;
    }

    /// Cleans up mesh geometry: strips cut/deleted triangles, removes degenerate/zero-area
    /// and duplicate triangles, optionally removes tiny stray floating debris islands
    /// (<24 tris & <1% of mesh), compacts unused vertices (remapping morphs & UVs),
    /// recomputes smooth normals, bounds, and BVH.
    /// Returns `(removed_tris, removed_debris_islands, removed_unused_verts)`.
    pub fn cleanup_mesh(&mut self, remove_tiny_islands: bool) -> (usize, usize, usize) {
        let orig_nt = self.indices.len() / 3;
        let orig_nv = self.base_pos.len();
        if orig_nt == 0 || orig_nv == 0 {
            return (0, 0, 0);
        }

        // 1. Keep only non-deleted, non-degenerate, non-duplicate triangles
        let mut seen_tris: HashSet<(u32, u32, u32)> = HashSet::with_capacity(orig_nt);
        let mut kept_tris: Vec<usize> = Vec::with_capacity(orig_nt);
        for t in 0..orig_nt {
            if self.deleted_tris.get(t).copied().unwrap_or(false) {
                continue;
            }
            let ia = self.indices[t * 3];
            let ib = self.indices[t * 3 + 1];
            let ic = self.indices[t * 3 + 2];
            if ia == ib || ib == ic || ic == ia {
                continue;
            }
            let a = self.base_pos[ia as usize];
            let b = self.base_pos[ib as usize];
            let c = self.base_pos[ic as usize];
            if (b - a).cross(c - a).len_sq() < 1e-10 {
                continue;
            }
            let mut key = [ia, ib, ic];
            key.sort_unstable();
            if !seen_tris.insert((key[0], key[1], key[2])) {
                continue;
            }
            kept_tris.push(t);
        }

        // 2. Optionally prune tiny stray floating debris islands (e.g. Meshy scan artifacts)
        let mut removed_islands = 0usize;
        if remove_tiny_islands && kept_tris.len() > 64 {
            // Spatially weld on 1 mm grid so UV seams don't break real armor parts
            let mut cell_tris: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
            let quant = |p: Vec3| -> (i32, i32, i32) {
                ((p.x * 10.0).round() as i32, (p.y * 10.0).round() as i32, (p.z * 10.0).round() as i32)
            };
            for (ki, &t) in kept_tris.iter().enumerate() {
                for k in 0..3 {
                    let p = self.base_pos[self.indices[t * 3 + k] as usize];
                    cell_tris.entry(quant(p)).or_default().push(ki);
                }
            }
            let mut visited = vec![false; kept_tris.len()];
            let mut islands: Vec<Vec<usize>> = Vec::new();
            let mut queue = VecDeque::new();
            for start in 0..kept_tris.len() {
                if visited[start] { continue; }
                visited[start] = true;
                queue.push_back(start);
                let mut island = Vec::new();
                while let Some(cur) = queue.pop_front() {
                    island.push(cur);
                    let t = kept_tris[cur];
                    for k in 0..3 {
                        let p = self.base_pos[self.indices[t * 3 + k] as usize];
                        if let Some(nbrs) = cell_tris.get(&quant(p)) {
                            for &nb in nbrs {
                                if !visited[nb] {
                                    visited[nb] = true;
                                    queue.push_back(nb);
                                }
                            }
                        }
                    }
                }
                islands.push(island);
            }
            if islands.len() > 1 {
                let largest = islands.iter().map(|i| i.len()).max().unwrap_or(0);
                let min_keep = ((kept_tris.len() as f32 * 0.008) as usize).clamp(4, 24);
                let mut keep_flag = vec![true; kept_tris.len()];
                for isl in &islands {
                    if isl.len() < largest && isl.len() < min_keep {
                        removed_islands += 1;
                        for &ki in isl {
                            keep_flag[ki] = false;
                        }
                    }
                }
                if removed_islands > 0 {
                    kept_tris = kept_tris
                        .into_iter()
                        .enumerate()
                        .filter_map(|(ki, t)| if keep_flag[ki] { Some(t) } else { None })
                        .collect();
                }
            }
        }

        let removed_tris = orig_nt.saturating_sub(kept_tris.len());
        if kept_tris.is_empty() {
            return (0, 0, 0);
        }

        // 3. Compact vertices & remap indices, UVs, and morphs
        let mut old_to_new: Vec<u32> = vec![u32::MAX; orig_nv];
        let mut new_base = Vec::with_capacity(orig_nv);
        let mut new_work = Vec::with_capacity(orig_nv);
        let mut new_uvs = Vec::with_capacity(orig_nv);
        let mut new_idx = Vec::with_capacity(kept_tris.len() * 3);
        let mut new_tmat = Vec::with_capacity(kept_tris.len());

        for &t in &kept_tris {
            for k in 0..3 {
                let ov = self.indices[t * 3 + k] as usize;
                let nv = if old_to_new[ov] == u32::MAX {
                    let id = new_base.len() as u32;
                    old_to_new[ov] = id;
                    new_base.push(self.base_pos[ov]);
                    new_work.push(self.working_pos[ov]);
                    new_uvs.push(self.uvs.get(ov).copied().unwrap_or(Vec2::ZERO));
                    id
                } else {
                    old_to_new[ov]
                };
                new_idx.push(nv);
            }
            new_tmat.push(self.tri_materials.get(t).copied().unwrap_or(0));
        }

        let removed_verts = orig_nv.saturating_sub(new_base.len());
        let mut new_morphs = Vec::with_capacity(self.morphs.len());
        for m in &self.morphs {
            let mut mi = Vec::new();
            let mut md = Vec::new();
            for (&ov, &d) in m.indices.iter().zip(m.deltas.iter()) {
                if let Some(&nv) = old_to_new.get(ov as usize) {
                    if nv != u32::MAX {
                        mi.push(nv);
                        md.push(d);
                    }
                }
            }
            if !mi.is_empty() {
                new_morphs.push(SparseMorph { name: m.name.clone(), indices: mi, deltas: md });
            }
        }
        let new_nt = new_idx.len() / 3;
        self.base_pos = new_base;
        self.working_pos = new_work;
        self.uvs = new_uvs;
        self.indices = new_idx;
        self.tri_materials = new_tmat;
        self.morph_index = new_morphs.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
        self.morphs = new_morphs;
        self.deleted_tris = vec![false; new_nt];
        self.selected_tris = vec![false; new_nt];
        self.masked_verts = vec![0.0; self.base_pos.len()];
        self.rigid_props.clear();
        self.base_norm = compute_smooth_normals(&self.base_pos, &self.indices, None);
        self.working_norm = compute_smooth_normals(&self.working_pos, &self.indices, None);
        self.neighbors = None;
        self.seam_groups = None;
        self.recompute_bounds();
        self.rebuild_bvh();
        self.gpu_version += 1;
        (removed_tris, removed_islands, removed_verts)
    }

    /// Exact Straight-Line Triangle-Plane Slicer!
    /// Mathematically clips every triangle crossing `coord[axis] == threshold` (interpolating BOTH
    /// 3D positions and UVs seamlessly along every crossed edge) and returns `(above_mesh, below_mesh)`.
    /// Unlike centroid deletion, this produces razor-sharp, straight cut lines with zero jagged triangles!
    pub fn slice_at_plane(&self, axis: usize, threshold: f32, above_name: String, below_name: String) -> (Option<Mesh3D>, Option<Mesh3D>) {
        let clip_one_side = |keep_above: bool, out_name: String| -> Option<Mesh3D> {
            let nt = self.indices.len() / 3;
            let mut out_pos: Vec<Vec3> = Vec::new();
            let mut out_uv: Vec<Vec2> = Vec::new();
            let mut out_idx: Vec<u32> = Vec::new();
            let mut out_tmat: Vec<u32> = Vec::new();
            let mut vert_cache: HashMap<(i32, i32, i32, i32, i32), u32> = HashMap::new();

            let mut add_vert = |p: Vec3, uv: Vec2| -> u32 {
                let key = (
                    (p.x * 200.0).round() as i32,
                    (p.y * 200.0).round() as i32,
                    (p.z * 200.0).round() as i32,
                    (uv.x * 10000.0).round() as i32,
                    (uv.y * 10000.0).round() as i32,
                );
                *vert_cache.entry(key).or_insert_with(|| {
                    let id = out_pos.len() as u32;
                    out_pos.push(p);
                    out_uv.push(uv);
                    id
                })
            };

            let eps = 1e-4f32;
            let sign = if keep_above { 1.0 } else { -1.0 };

            for t in 0..nt {
                if self.deleted_tris.get(t).copied().unwrap_or(false) {
                    continue;
                }
                let i0 = self.indices[t * 3] as usize;
                let i1 = self.indices[t * 3 + 1] as usize;
                let i2 = self.indices[t * 3 + 2] as usize;
                let p = [self.working_pos[i0], self.working_pos[i1], self.working_pos[i2]];
                let uv = [
                    self.uvs.get(i0).copied().unwrap_or(Vec2::ZERO),
                    self.uvs.get(i1).copied().unwrap_or(Vec2::ZERO),
                    self.uvs.get(i2).copied().unwrap_or(Vec2::ZERO),
                ];
                let d = [
                    (p[0].axis(axis) - threshold) * sign,
                    (p[1].axis(axis) - threshold) * sign,
                    (p[2].axis(axis) - threshold) * sign,
                ];
                let inside = [d[0] >= -eps, d[1] >= -eps, d[2] >= -eps];
                let in_cnt = inside.iter().filter(|&&b| b).count();
                let mat_id = self.tri_materials.get(t).copied().unwrap_or(0);

                if in_cnt == 0 {
                    continue;
                } else if in_cnt == 3 {
                    let a = add_vert(p[0], uv[0]);
                    let b = add_vert(p[1], uv[1]);
                    let c = add_vert(p[2], uv[2]);
                    if a != b && b != c && c != a {
                        out_idx.extend_from_slice(&[a, b, c]);
                        out_tmat.push(mat_id);
                    }
                } else if in_cnt == 1 {
                    let k = if inside[0] { 0 } else if inside[1] { 1 } else { 2 };
                    let k1 = (k + 1) % 3;
                    let k2 = (k + 2) % 3;
                    let t1 = (d[k] / (d[k] - d[k1])).clamp(0.0, 1.0);
                    let t2 = (d[k] / (d[k] - d[k2])).clamp(0.0, 1.0);
                    let mut p01 = p[k] + (p[k1] - p[k]) * t1;
                    let mut p02 = p[k] + (p[k2] - p[k]) * t2;
                    match axis {
                        0 => { p01.x = threshold; p02.x = threshold; }
                        1 => { p01.y = threshold; p02.y = threshold; }
                        _ => { p01.z = threshold; p02.z = threshold; }
                    }
                    let uv01 = Vec2::new(uv[k].x + (uv[k1].x - uv[k].x) * t1, uv[k].y + (uv[k1].y - uv[k].y) * t1);
                    let uv02 = Vec2::new(uv[k].x + (uv[k2].x - uv[k].x) * t2, uv[k].y + (uv[k2].y - uv[k].y) * t2);
                    let a = add_vert(p[k], uv[k]);
                    let b = add_vert(p01, uv01);
                    let c = add_vert(p02, uv02);
                    if a != b && b != c && c != a {
                        out_idx.extend_from_slice(&[a, b, c]);
                        out_tmat.push(mat_id);
                    }
                } else {
                    let k2 = if !inside[0] { 0 } else if !inside[1] { 1 } else { 2 };
                    let k0 = (k2 + 1) % 3;
                    let k1 = (k2 + 2) % 3;
                    let t0 = (d[k0] / (d[k0] - d[k2])).clamp(0.0, 1.0);
                    let t1 = (d[k1] / (d[k1] - d[k2])).clamp(0.0, 1.0);
                    let mut p02 = p[k0] + (p[k2] - p[k0]) * t0;
                    let mut p12 = p[k1] + (p[k2] - p[k1]) * t1;
                    match axis {
                        0 => { p02.x = threshold; p12.x = threshold; }
                        1 => { p02.y = threshold; p12.y = threshold; }
                        _ => { p02.z = threshold; p12.z = threshold; }
                    }
                    let uv02 = Vec2::new(uv[k0].x + (uv[k2].x - uv[k0].x) * t0, uv[k0].y + (uv[k2].y - uv[k0].y) * t0);
                    let uv12 = Vec2::new(uv[k1].x + (uv[k2].x - uv[k1].x) * t1, uv[k1].y + (uv[k2].y - uv[k1].y) * t1);
                    let a = add_vert(p[k0], uv[k0]);
                    let b = add_vert(p[k1], uv[k1]);
                    let c = add_vert(p12, uv12);
                    let e = add_vert(p02, uv02);
                    if a != b && b != c && c != a {
                        out_idx.extend_from_slice(&[a, b, c]);
                        out_tmat.push(mat_id);
                    }
                    if a != c && c != e && e != a {
                        out_idx.extend_from_slice(&[a, c, e]);
                        out_tmat.push(mat_id);
                    }
                }
            }
            if out_idx.len() < 3 {
                return None;
            }
            let norms = compute_smooth_normals(&out_pos, &out_idx, None);
            Some(Mesh3D::new(out_name, out_pos, norms, out_uv, out_idx, out_tmat, self.materials.clone(), Vec::new()))
        };

        (clip_one_side(true, above_name), clip_one_side(false, below_name))
    }

    /// Creates an X-mirrored copy (L <-> R) with flipped triangle winding so normals stay outward.
    pub fn mirror_x_copy(&self, new_name: String) -> Self {
        let pos: Vec<Vec3> = self.base_pos.iter().map(|p| Vec3::new(-p.x, p.y, p.z)).collect();
        let mut idx = self.indices.clone();
        for t in 0..(idx.len() / 3) {
            idx.swap(t * 3 + 1, t * 3 + 2);
        }
        let morphs: Vec<SparseMorph> = self
            .morphs
            .iter()
            .map(|m| SparseMorph {
                name: m.name.clone(),
                indices: m.indices.clone(),
                deltas: m.deltas.iter().map(|d| [-d[0], d[1], d[2]]).collect(),
            })
            .collect();
        let norm = compute_smooth_normals(&pos, &idx, Some(&self.deleted_tris));
        let mut out = Self::new(
            new_name,
            pos,
            norm,
            self.uvs.clone(),
            idx,
            self.tri_materials.clone(),
            self.materials.clone(),
            morphs,
        );
        out.deleted_tris = self.deleted_tris.clone();
        out.rebuild_bvh();
        out
    }

    /// Pro-grade pure Garland-Heckbert QEM (Quadric Error Metrics) edge-collapse decimator!
    /// Runs directly on the mesh topology with ZERO voxel-clustering (no Swiss-cheese holes or
    /// collapsed thin double-walls!), preserving cuffs, filigree, fingers, UV seams, and dye slots.
    pub fn decimate(&mut self, target_tris: usize) -> usize {
        let cur_tris = self.active_tri_count();
        if cur_tris <= target_tris || target_tris < 100 {
            return cur_tris;
        }

        // Collect active compact triangles & vertex positions/UVs/materials.
        let work_pos: Vec<Vec3> = self.base_pos.clone();
        let work_uv: Vec<Vec2> = if self.uvs.len() == self.base_pos.len() {
            self.uvs.clone()
        } else {
            vec![Vec2::ZERO; self.base_pos.len()]
        };
        let mut work_idx: Vec<u32> = Vec::with_capacity(cur_tris * 3);
        let mut work_tmat: Vec<u32> = Vec::with_capacity(cur_tris);
        for t in 0..(self.indices.len() / 3) {
            if self.deleted_tris[t] { continue; }
            work_idx.push(self.indices[t * 3]);
            work_idx.push(self.indices[t * 3 + 1]);
            work_idx.push(self.indices[t * 3 + 2]);
            work_tmat.push(self.tri_materials[t]);
        }

        // Pure Garland-Heckbert QEM edge-collapse directly to `target_tris` (zero holes!).
        let (best_pos, best_uv, best_idx, best_tmat) =
            qem_decimate_mesh(&work_pos, &work_uv, &work_idx, &work_tmat, target_tris);

        if best_idx.is_empty() {
            return cur_tris;
        }
        let nt = best_idx.len() / 3;
        let norm = compute_smooth_normals(&best_pos, &best_idx, None);
        self.base_pos = best_pos;
        self.base_norm = norm;
        self.uvs = best_uv;
        self.indices = best_idx;
        self.tri_materials = best_tmat;
        self.deleted_tris = vec![false; nt];
        self.selected_tris = vec![false; nt];
        self.masked_verts = vec![0.0; self.base_pos.len()];
        self.rigid_props.clear();
        self.working_pos = self.base_pos.clone();
        self.working_norm = self.base_norm.clone();
        self.morphs.clear();
        self.morph_index.clear();
        self.neighbors = None;
        self.seam_groups = None;
        self.recompute_bounds();
        self.rebuild_bvh();
        self.gpu_version += 1;
        nt
    }

    /// Total uncompressed RGBA texture footprint in KB across unique material textures on this mesh.
    pub fn texture_memory_kb(&self) -> usize {
        let mut seen = HashSet::new();
        let mut bytes = 0usize;
        for m in &self.materials {
            if let Some(ref tex) = m.texture {
                let ptr = Arc::as_ptr(tex) as usize;
                if seen.insert(ptr) {
                    bytes += tex.rgba.len();
                }
            }
        }
        bytes / 1024
    }

    /// Max texture width or height across all materials on this mesh (0 if untextured).
    pub fn max_texture_dim(&self) -> u32 {
        self.materials
            .iter()
            .filter_map(|m| m.texture.as_ref())
            .map(|t| t.width.max(t.height))
            .max()
            .unwrap_or(0)
    }

    /// Streamlines all textures on this mesh to UE5 / Dragonwilds power-of-two game budgets
    /// (e.g. `512`, `1024`, or `2048` px max dimension) using high-quality Lanczos3 downsampling.
    /// Returns `(resized_count, before_kb, after_kb)`.
    pub fn streamline_textures(&mut self, max_dim: u32) -> (usize, usize, usize) {
        let cap = max_dim.clamp(128, 4096);
        let before_kb = self.texture_memory_kb();
        let mut resized = 0usize;
        let mut cache: HashMap<usize, Arc<TextureData>> = HashMap::new();

        for mat in &mut self.materials {
            let Some(tex) = mat.texture.as_ref() else { continue; };
            let key = Arc::as_ptr(tex) as usize;
            if let Some(already) = cache.get(&key) {
                mat.texture = Some(already.clone());
                continue;
            }
            let (tw, th) = (tex.width, tex.height);
            let is_pot = tw.is_power_of_two() && th.is_power_of_two();
            if tw <= cap && th <= cap && is_pot {
                continue;
            }
            let target_pot = |d: u32, max_d: u32| -> u32 {
                let clamped = d.min(max_d).max(64);
                let mut p = 64u32;
                while p * 2 <= clamped {
                    p *= 2;
                }
                p
            };
            let (nw, nh) = if tw >= th {
                let nw = target_pot(tw, cap);
                let scaled_h = ((th as f32) * (nw as f32 / tw.max(1) as f32)).round() as u32;
                (nw, target_pot(scaled_h.max(64), cap))
            } else {
                let nh = target_pot(th, cap);
                let scaled_w = ((tw as f32) * (nh as f32 / th.max(1) as f32)).round() as u32;
                (target_pot(scaled_w.max(64), cap), nh)
            };
            if nw == tw && nh == th {
                continue;
            }
            if let Some(img) = image::RgbaImage::from_raw(tw, th, tex.rgba.clone()) {
                let down = image::imageops::resize(&img, nw, nh, image::imageops::FilterType::Lanczos3);
                let new_arc = Arc::new(TextureData {
                    width: nw,
                    height: nh,
                    rgba: down.into_raw(),
                });
                cache.insert(key, new_arc.clone());
                mat.texture = Some(new_arc);
                resized += 1;
            }
        }
        let after_kb = self.texture_memory_kb();
        if resized > 0 {
            self.gpu_version += 1;
        }
        (resized, before_kb, after_kb)
    }
}

pub fn compute_smooth_normals(pos: &[Vec3], indices: &[u32], deleted: Option<&[bool]>) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; pos.len()];
    let nt = indices.len() / 3;
    for t in 0..nt {
        if deleted.is_some_and(|d| d.get(t).copied().unwrap_or(false)) {
            continue;
        }
        let ia = indices[t * 3] as usize;
        let ib = indices[t * 3 + 1] as usize;
        let ic = indices[t * 3 + 2] as usize;
        let fnrm = (pos[ic] - pos[ia]).cross(pos[ib] - pos[ia]);
        n[ia] += fnrm;
        n[ib] += fnrm;
        n[ic] += fnrm;
    }
    if pos.len() > 3 {
        let mut seam_n: HashMap<(i32, i32, i32), Vec3> = HashMap::with_capacity(pos.len());
        for (i, &p) in pos.iter().enumerate() {
            let k = ((p.x * 50.0).round() as i32, (p.y * 50.0).round() as i32, (p.z * 50.0).round() as i32);
            *seam_n.entry(k).or_insert(Vec3::ZERO) += n[i];
        }
        for (i, &p) in pos.iter().enumerate() {
            let k = ((p.x * 50.0).round() as i32, (p.y * 50.0).round() as i32, (p.z * 50.0).round() as i32);
            if let Some(&sn) = seam_n.get(&k) {
                n[i] = sn.normalize_or_zero();
            } else {
                n[i] = n[i].normalize_or_zero();
            }
        }
    } else {
        for v in &mut n {
            *v = v.normalize_or_zero();
        }
    }
    n
}

pub fn apply_layer_to_positions(
    out_pos: &mut [Vec3],
    ref_pos: &[Vec3],
    ref_norm: &[Vec3],
    center: Vec3,
    layer: &TransformLayer,
    weight: f32,
) {
    if !layer.has_effect() || weight.abs() < 1e-5 {
        return;
    }
    let tr = Vec3::from_array(layer.translate);
    let rot = Vec3::from_array(layer.rotate_deg);
    let sc = Vec3::from_array(layer.scale);
    let has_rot = rot.len_sq() > 1e-6;
    let has_affine = has_rot
        || tr.len_sq() > 1e-8
        || (sc - Vec3::ONE).len_sq() > 1e-8
        || layer.inflate.abs() > 1e-5;
    if has_affine {
        let mat = Mat4::from_trs(Vec3::ZERO, rot, sc);
        if out_pos.len() >= 4096 {
            out_pos.par_iter_mut().enumerate().for_each(|(i, p)| {
                let rel = ref_pos[i] - center;
                let transformed = if has_rot {
                    mat.transform_point(rel)
                } else {
                    Vec3::new(rel.x * sc.x, rel.y * sc.y, rel.z * sc.z)
                };
                let d = (transformed - rel) + tr + ref_norm[i] * layer.inflate;
                *p += d * weight;
            });
        } else {
            for i in 0..out_pos.len() {
                let rel = ref_pos[i] - center;
                let transformed = if has_rot {
                    mat.transform_point(rel)
                } else {
                    Vec3::new(rel.x * sc.x, rel.y * sc.y, rel.z * sc.z)
                };
                let d = (transformed - rel) + tr + ref_norm[i] * layer.inflate;
                out_pos[i] += d * weight;
            }
        }
    }
    for (&vi, &sd) in &layer.sculpt {
        if let Some(p) = out_pos.get_mut(vi as usize) {
            *p += Vec3::from_array(sd) * weight;
        }
    }
}

#[derive(Clone, Debug)]
pub struct MeshUndoSnapshot {
    pub neutral: TransformLayer,
    pub morphs: HashMap<String, TransformLayer>,
    pub deleted_tris: Vec<bool>,
    pub tri_materials: Vec<u32>,
}

/// Complete editable armor workspace document (loaded from either a dropped GLB/FBX or a Mod ZIP piece).
#[derive(Clone, Debug)]
pub struct ArmorWorkspace {
    pub mesh: Mesh3D,
    pub config: JbmArmorConfig,
    /// If loaded from a dropped mod ZIP, holds the original `/Game/...` mesh path for FitOverrides baking.
    pub source_mod_mesh_path: Option<String>,
    pub neutral: TransformLayer,
    pub morph_edits: HashMap<String, TransformLayer>,
    pub undo: Vec<MeshUndoSnapshot>,
    pub redo: Vec<MeshUndoSnapshot>,
}

impl ArmorWorkspace {
    pub fn from_mesh(mesh: Mesh3D, slot: ArmorSlot, sex: char, source_mod_mesh_path: Option<String>) -> Self {
        let mut config = JbmArmorConfig {
            asset_name: mesh.name.clone(),
            target_mesh_path: source_mod_mesh_path
                .clone()
                .unwrap_or_else(|| format!("/Game/Mods/CustomArmor/{}", mesh.name)),
            slot,
            sex,
            jiggle_enabled: slot != ArmorSlot::Head,
            ..Default::default()
        };
        config.material_slots = mesh
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| MaterialSlotConfig::default_for_index(i, m.name.clone(), m.base_color))
            .collect();
        Self {
            mesh,
            config,
            source_mod_mesh_path,
            neutral: TransformLayer::default(),
            morph_edits: HashMap::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        }
    }

    pub fn push_undo(&mut self) {
        self.undo.push(MeshUndoSnapshot {
            neutral: self.neutral.clone(),
            morphs: self.morph_edits.clone(),
            deleted_tris: self.mesh.deleted_tris.clone(),
            tri_materials: self.mesh.tri_materials.clone(),
        });
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn do_undo(&mut self) -> bool {
        if let Some(snap) = self.undo.pop() {
            self.redo.push(MeshUndoSnapshot {
                neutral: self.neutral.clone(),
                morphs: self.morph_edits.clone(),
                deleted_tris: self.mesh.deleted_tris.clone(),
                tri_materials: self.mesh.tri_materials.clone(),
            });
            self.neutral = snap.neutral;
            self.morph_edits = snap.morphs;
            self.mesh.deleted_tris = snap.deleted_tris;
            self.mesh.tri_materials = snap.tri_materials;
            true
        } else {
            false
        }
    }

    pub fn do_redo(&mut self) -> bool {
        if let Some(snap) = self.redo.pop() {
            self.undo.push(MeshUndoSnapshot {
                neutral: self.neutral.clone(),
                morphs: self.morph_edits.clone(),
                deleted_tris: self.mesh.deleted_tris.clone(),
                tri_materials: self.mesh.tri_materials.clone(),
            });
            self.neutral = snap.neutral;
            self.morph_edits = snap.morphs;
            self.mesh.deleted_tris = snap.deleted_tris;
            self.mesh.tri_materials = snap.tri_materials;
            true
        } else {
            false
        }
    }

    pub fn layer_mut(&mut self, target: &str) -> &mut TransformLayer {
        if target == "neutral" {
            &mut self.neutral
        } else {
            self.morph_edits.entry(target.to_string()).or_default()
        }
    }

    pub fn layer(&self, target: &str) -> Option<&TransformLayer> {
        if target == "neutral" {
            Some(&self.neutral)
        } else {
            self.morph_edits.get(target)
        }
    }

    pub fn has_any_edits(&self) -> bool {
        self.neutral.has_effect()
            || self.morph_edits.values().any(|l| l.has_effect())
            || self.mesh.deleted_tris.iter().any(|&d| d)
    }

    /// Recomputes live GPU vertex positions & normals from neutral + JBM_F_StandardShape + sliders.
    pub fn evaluate(&mut self, jbm_standard: bool, sliders: &HashMap<String, f32>, rebuild_bvh: bool) {
        self.mesh.working_pos.copy_from_slice(&self.mesh.base_pos);
        apply_layer_to_positions(
            &mut self.mesh.working_pos,
            &self.mesh.base_pos,
            &self.mesh.base_norm,
            self.mesh.center,
            &self.neutral,
            1.0,
        );
        if jbm_standard {
            self.mesh.apply_morph("JBM_F_StandardShape", 1.0);
            if let Some(layer) = self.morph_edits.get("JBM_F_StandardShape") {
                apply_layer_to_positions(
                    &mut self.mesh.working_pos,
                    &self.mesh.base_pos,
                    &self.mesh.base_norm,
                    self.mesh.center,
                    layer,
                    1.0,
                );
            }
        }
        for (name, &w) in sliders {
            if w.abs() < 1e-4 {
                continue;
            }
            self.mesh.apply_morph(name, w);
            if let Some(layer) = self.morph_edits.get(name) {
                apply_layer_to_positions(
                    &mut self.mesh.working_pos,
                    &self.mesh.base_pos,
                    &self.mesh.base_norm,
                    self.mesh.center,
                    layer,
                    w,
                );
            }
        }
        self.mesh.working_norm = compute_smooth_normals(
            &self.mesh.working_pos,
            &self.mesh.indices,
            Some(&self.mesh.deleted_tris),
        );
        if rebuild_bvh {
            self.mesh.rebuild_bvh();
        }
        self.mesh.gpu_version += 1;
    }

    /// Bake the current `neutral` transform & sculpt permanently into `base_pos` (useful before projecting morphs on dropped GLB/FBX).
    pub fn bake_neutral_into_base(&mut self) {
        let mut baked = self.mesh.base_pos.clone();
        apply_layer_to_positions(
            &mut baked,
            &self.mesh.base_pos,
            &self.mesh.base_norm,
            self.mesh.center,
            &self.neutral,
            1.0,
        );
        self.mesh.base_pos = baked;
        self.mesh.base_norm = compute_smooth_normals(&self.mesh.base_pos, &self.mesh.indices, Some(&self.mesh.deleted_tris));
        self.mesh.recompute_bounds();
        self.neutral = TransformLayer::default();
    }

    /// Parallel BVH nearest-surface projection of `JBM_F_StandardShape` + all M429/M438 morphs from the loaded body mesh!
    pub fn project_jbm_morphs_from_body(&mut self, body: &Mesh3D, sex: char) {
        // Compute current neutral armor positions so projection uses where the user positioned the armor!
        let mut neutral_pts = self.mesh.base_pos.clone();
        apply_layer_to_positions(
            &mut neutral_pts,
            &self.mesh.base_pos,
            &self.mesh.base_norm,
            self.mesh.center,
            &self.neutral,
            1.0,
        );
        let body_bvh = Bvh::build(&body.base_pos, &body.indices, None);
        let hits: Vec<(usize, [f32; 3])> = neutral_pts
            .par_iter()
            .map(|&p| {
                if let Some(h) = body_bvh.nearest_surface(&body.base_pos, &body.indices, p) {
                    (h.tri_idx, h.bary)
                } else {
                    (0, [1.0, 0.0, 0.0])
                }
            })
            .collect();

        // Precompute paired bare-body delta fields for M478 FlatChest V4b, M480 MaleBreasts clearance,
        // and M480 Female GB_Bulge clearance!
        let dense_morph = |mname: &str| -> Option<Vec<Vec3>> {
            let m = body.morphs.iter().find(|m| m.name == mname)?;
            let mut d = vec![Vec3::ZERO; body.base_pos.len()];
            for (&vi, &dv) in m.indices.iter().zip(m.deltas.iter()) {
                d[vi as usize] = Vec3::from_array(dv);
            }
            Some(d)
        };
        let flat_chest_combined: Option<Vec<Vec3>> = if sex == 'F' {
            let fl = dense_morph("JBM_S_FlatChestLeft");
            let fr = dense_morph("JBM_S_FlatChestRight");
            if fl.is_some() || fr.is_some() {
                let mut comb = vec![Vec3::ZERO; body.base_pos.len()];
                if let Some(a) = fl { for (c, v) in comb.iter_mut().zip(a) { *c += v; } }
                if let Some(a) = fr { for (c, v) in comb.iter_mut().zip(a) { *c += v; } }
                Some(comb)
            } else {
                None
            }
        } else {
            None
        };
        let fem_groin_dense: Option<Vec<Vec3>> = if sex == 'F' { dense_morph("JBM_S_FemaleGroin") } else { None };
        let male_bl_dense: Option<Vec<Vec3>> = if sex == 'M' { dense_morph("JBM_S_MaleBreastsLeft") } else { None };
        let male_br_dense: Option<Vec<Vec3>> = if sex == 'M' { dense_morph("JBM_S_MaleBreastsRight") } else { None };

        // Build dense lookup per body morph, project in parallel, and apply M429/M438/M465/M470/M478/M480 rules!
        let mut new_morphs: Vec<SparseMorph> = body
            .morphs
            .par_iter()
            .filter_map(|bm| {
                let mut dense = vec![Vec3::ZERO; body.base_pos.len()];
                for (&vi, &d) in bm.indices.iter().zip(bm.deltas.iter()) {
                    dense[vi as usize] = Vec3::from_array(d);
                }
                if is_m465_morph(&bm.name, sex) {
                    let paired: Option<&[Vec3]> = match (sex, bm.name.as_str()) {
                        ('F', "JBM_S_FlatChestLeft" | "JBM_S_FlatChestRight") => flat_chest_combined.as_deref(),
                        ('F', "GB_Bulge") => fem_groin_dense.as_deref(),
                        ('M', "JBM_S_MaleBreastsLeft") => male_br_dense.as_deref(),
                        ('M', "JBM_S_MaleBreastsRight") => male_bl_dense.as_deref(),
                        _ => None,
                    };
                    return transfer_m465_knn(
                        &bm.name,
                        sex,
                        &body.base_pos,
                        &dense,
                        paired,
                        &neutral_pts,
                    );
                }
                let mut out_idx = Vec::new();
                let mut out_del = Vec::new();
                for (vi, &(ti, bary)) in hits.iter().enumerate() {
                    let ia = body.indices[ti * 3] as usize;
                    let ib = body.indices[ti * 3 + 1] as usize;
                    let ic = body.indices[ti * 3 + 2] as usize;
                    let mut d = dense[ia] * bary[0] + dense[ib] * bary[1] + dense[ic] * bary[2];
                    apply_m429_rules_spatial(&bm.name, sex, neutral_pts[vi], &mut d);
                    if d.len_sq() > 1e-6 {
                        out_idx.push(vi as u32);
                        out_del.push(d.to_array());
                    }
                }
                if out_idx.is_empty() {
                    None
                } else {
                    Some(SparseMorph { name: bm.name.clone(), indices: out_idx, deltas: out_del })
                }
            })
            .collect();

        // Ensure JBM_F_StandardShape is first when present
        if let Some(pos) = new_morphs.iter().position(|m| m.name == "JBM_F_StandardShape") {
            let std_m = new_morphs.remove(pos);
            new_morphs.insert(0, std_m);
        }
        self.mesh.morph_index = new_morphs.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
        self.mesh.morphs = new_morphs;
    }

    /// Returns the live 3D bounding-box center of active vertices (for positioning the 3D Transform Gizmo).
    pub fn live_center(&self) -> Vec3 {
        let mut bb = Aabb::EMPTY;
        let nt = self.mesh.indices.len() / 3;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] {
                continue;
            }
            for k in 0..3 {
                bb.expand_point(self.mesh.working_pos[self.mesh.indices[t * 3 + k] as usize]);
            }
        }
        if bb.min.x <= bb.max.x {
            bb.center()
        } else {
            self.mesh.center
        }
    }

    /// Advanced Body-Hugging `Form Shape` Conform Engine:
    /// Automatically seats loose armor smoothly onto the active character body while:
    /// 1. Pushing clipping vertices cleanly out to `clearance_cm`
    /// 2. Pulling floating regions within `max_pull_cm` snugly onto the body contours (leaving tall spikes/capes intact!)
    /// 3. Running Laplacian smoothing on the macro drape AND re-injecting `preserve_details` of the armor's
    ///    original high-frequency surface detail (straps, rivets, plate bevels, engravings)!
    pub fn form_shape_to_body(
        &mut self,
        body: &Mesh3D,
        target: &str,
        clearance_cm: f32,
        strength: f32,
        max_pull_cm: f32,
        preserve_details: f32,
    ) -> usize {
        let Some(body_bvh) = body.bvh.as_ref() else { return 0; };
        let nv = self.mesh.working_pos.len();
        if nv == 0 {
            return 0;
        }
        self.mesh.ensure_neighbors();
        let nbrs = self.mesh.neighbors.as_ref().unwrap().clone();
        let cur_pos = self.mesh.working_pos.clone();
        let avg_scale = (self.neutral.scale[0] + self.neutral.scale[1] + self.neutral.scale[2]) / 3.0;

        // 1. Capture original high-frequency Laplacian detail from base geometry
        let orig_detail: Vec<Vec3> = (0..nv)
            .into_par_iter()
            .map(|i| {
                let nb = &nbrs[i];
                if nb.is_empty() {
                    return Vec3::ZERO;
                }
                let mut avg = Vec3::ZERO;
                for &j in nb {
                    avg += self.mesh.base_pos[j as usize];
                }
                avg = avg / (nb.len() as f32);
                (self.mesh.base_pos[i] - avg) * avg_scale
            })
            .collect();

        // 2. Parallel BVH nearest-body conform target per vertex
        let str_clamped = strength.clamp(0.05, 1.0);
        let pull_limit = max_pull_cm.max(clearance_cm + 1.0);
        let mut conformed: Vec<Vec3> = cur_pos
            .par_iter()
            .map(|&p| {
                let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) else {
                    return p;
                };
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (p - hit.point).dot(bn);
                let seat = hit.point + bn * clearance_cm;
                if signed < clearance_cm && signed > -10.0 {
                    // Clipping inside body: push firmly out to seat clearance
                    p + (seat - p) * (0.85 + 0.15 * str_clamped)
                } else if signed >= clearance_cm && signed < pull_limit {
                    // Floating above body inside pull envelope: drape smoothly onto body contours
                    let t = ((signed - clearance_cm) / (pull_limit - clearance_cm)).clamp(0.0, 1.0);
                    let env = (1.0 - t * t) * (1.0 - t * t);
                    p + (seat - p) * (str_clamped * env)
                } else {
                    p
                }
            })
            .collect();

        // 3. Smooth macro drape (3 Laplacian relaxation passes) so transitions stay clean & crease-free
        let mut smoothed = conformed.clone();
        for _ in 0..3 {
            let src = smoothed.clone();
            smoothed = (0..nv)
                .into_par_iter()
                .map(|i| {
                    let nb = &nbrs[i];
                    if nb.is_empty() {
                        return src[i];
                    }
                    let mut avg = Vec3::ZERO;
                    for &j in nb {
                        avg += src[j as usize];
                    }
                    avg = avg / (nb.len() as f32);
                    src[i] + (avg - src[i]) * 0.38
                })
                .collect();
        }

        // 4. Re-inject original high-frequency surface details + guarantee minimum clearance over skin!
        let det_w = preserve_details.clamp(0.0, 1.0);
        conformed = (0..nv)
            .into_par_iter()
            .map(|i| {
                let mut p = smoothed[i] + orig_detail[i] * det_w;
                if let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) {
                    if hit.dist_sq < (clearance_cm + 4.0).powi(2) {
                        let ia = body.indices[hit.tri_idx * 3] as usize;
                        let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                        let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                        let bn = (body.working_norm[ia] * hit.bary[0]
                            + body.working_norm[ib] * hit.bary[1]
                            + body.working_norm[ic] * hit.bary[2])
                            .normalize_or_zero();
                        let signed = (p - hit.point).dot(bn);
                        if signed < clearance_cm && signed > -8.0 {
                            p += bn * (clearance_cm - signed);
                        }
                    }
                }
                p
            })
            .collect();

        let deltas: Vec<(u32, [f32; 3])> = (0..nv)
            .filter_map(|i| {
                let d = conformed[i] - cur_pos[i];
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
        self.push_undo();
        let moved = deltas.len();
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
        moved
    }

    /// Local brush version of `Form Shape`: paints body-conforming seating directly onto a chosen area
    /// (or with `invert`/Alt: loosens/inflates armor away from the body).
    pub fn apply_form_shape_brush(
        &mut self,
        body: &Mesh3D,
        target: &str,
        target_scale: f32,
        center: Vec3,
        radius: f32,
        strength: f32,
        clearance_cm: f32,
        max_pull_cm: f32,
        invert: bool,
        symmetry_x: bool,
    ) {
        let Some(body_bvh) = body.bvh.as_ref() else { return; };
        let r2 = radius * radius;
        let centers = if symmetry_x {
            vec![center, Vec3::new(-center.x, center.y, center.z)]
        } else {
            vec![center]
        };
        let cur_pos = &self.mesh.working_pos;
        let pull_limit = max_pull_cm.max(clearance_cm + 2.0);
        let deltas: Vec<(u32, [f32; 3])> = cur_pos
            .par_iter()
            .enumerate()
            .filter_map(|(i, &p)| {
                let mut w = 0.0f32;
                for &c in &centers {
                    let d2 = (p - c).len_sq();
                    if d2 < r2 {
                        w = w.max(brush_falloff(d2.sqrt(), radius));
                    }
                }
                if w <= 1e-4 {
                    return None;
                }
                let free_w = 1.0 - self.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
                if free_w <= 1e-3 {
                    return None;
                }
                let w = w * free_w;
                let hit = body_bvh.nearest_surface(&body.working_pos, &body.indices, p)?;
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (p - hit.point).dot(bn);
                let delta = if invert {
                    bn * (w * strength * 0.65 * target_scale)
                } else {
                    let seat = hit.point + bn * clearance_cm;
                    if signed < pull_limit {
                        (seat - p) * (w * strength * 0.45 * target_scale)
                    } else {
                        Vec3::ZERO
                    }
                };
                if delta.len_sq() > 1e-7 {
                    Some((i as u32, delta.to_array()))
                } else {
                    None
                }
            })
            .collect();
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
    }

    /// Whole-mesh `Restore Details`: re-projects the armor's original high-frequency surface relief
    /// (straps, rivets, ridges, plate edges) onto its currently conformed/sculpted shape!
    pub fn restore_all_details(&mut self, target: &str, amount: f32) -> usize {
        let nv = self.mesh.working_pos.len();
        if nv == 0 {
            return 0;
        }
        self.mesh.ensure_neighbors();
        let nbrs = self.mesh.neighbors.as_ref().unwrap().clone();
        let cur_pos = self.mesh.working_pos.clone();
        let avg_scale = (self.neutral.scale[0] + self.neutral.scale[1] + self.neutral.scale[2]) / 3.0;
        let k = amount.clamp(0.05, 1.0);

        let deltas: Vec<(u32, [f32; 3])> = (0..nv)
            .into_par_iter()
            .filter_map(|i| {
                let nb = &nbrs[i];
                if nb.is_empty() {
                    return None;
                }
                let mut base_avg = Vec3::ZERO;
                let mut cur_avg = Vec3::ZERO;
                for &j in nb {
                    base_avg += self.mesh.base_pos[j as usize];
                    cur_avg += cur_pos[j as usize];
                }
                let inv = 1.0 / (nb.len() as f32);
                let orig_det = (self.mesh.base_pos[i] - base_avg * inv) * avg_scale;
                let desired = cur_avg * inv + orig_det;
                let d = (desired - cur_pos[i]) * k;
                if d.len_sq() > 1e-7 {
                    Some((i as u32, d.to_array()))
                } else {
                    None
                }
            })
            .collect();
        if deltas.is_empty() {
            return 0;
        }
        self.push_undo();
        let count = deltas.len();
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
        count
    }

    /// Synchronizes sculpt deltas across every coincident UV-seam group so UV seams stay 100% airtight!
    pub fn sync_seam_sculpt(&mut self, target: &str) {
        self.mesh.ensure_seam_groups();
        let groups = match self.mesh.seam_groups.as_ref() {
            Some(g) if !g.is_empty() => g.clone(),
            _ => return,
        };
        let layer = self.layer_mut(target);
        if layer.sculpt.is_empty() {
            return;
        }
        for grp in &groups {
            let mut any = false;
            let mut sum = [0.0f32; 3];
            for &vi in grp {
                if let Some(&v) = layer.sculpt.get(&vi) {
                    any = true;
                    sum[0] += v[0];
                    sum[1] += v[1];
                    sum[2] += v[2];
                }
            }
            if any {
                let inv = 1.0 / grp.len() as f32;
                let avg = [sum[0] * inv, sum[1] * inv, sum[2] * inv];
                for &vi in grp {
                    layer.sculpt.insert(vi, avg);
                }
            }
        }
    }

    /// Selects all active triangles whose centroid Z lies inside `[z_min, z_max]`,
    /// optionally restricted to Front/Back (`y_range: Some((y_min, y_max))`).
    pub fn select_z_band(&mut self, z_min: f32, z_max: f32) -> usize {
        self.select_region_band(z_min, z_max, None)
    }

    pub fn select_region_band(&mut self, z_min: f32, z_max: f32, y_range: Option<(f32, f32)>) -> usize {
        let nt = self.mesh.indices.len() / 3;
        let zlo = z_min.min(z_max);
        let zhi = z_min.max(z_max);
        let yr = y_range.map(|(a, b)| (a.min(b), a.max(b)));
        let mut count = 0usize;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] {
                self.mesh.selected_tris[t] = false;
                continue;
            }
            let ia = self.mesh.indices[t * 3] as usize;
            let ib = self.mesh.indices[t * 3 + 1] as usize;
            let ic = self.mesh.indices[t * 3 + 2] as usize;
            let c = (self.mesh.working_pos[ia] + self.mesh.working_pos[ib] + self.mesh.working_pos[ic]) * (1.0 / 3.0);
            let mut hit = c.z >= zlo && c.z <= zhi;
            if let Some((ylo, yhi)) = yr {
                hit = hit && c.y >= ylo && c.y <= yhi;
            }
            self.mesh.selected_tris[t] = hit;
            if hit { count += 1; }
        }
        self.mesh.gpu_version += 1;
        count
    }

    /// Ray-Verified Smart `Strip Inner Wall`:
    /// Removes ONLY thin double-walled hollow interior linings (inward-facing triangles within 5.5 cm
    /// of the body whose outward normal ray hits an outward-facing outer armor wall within 0.04..2.0 cm).
    /// Protruding 3D hip pouches, belt buckles, and open hems are 100% preserved! Undoable!
    pub fn strip_inner_hollow_wall(&mut self, body: &Mesh3D) -> usize {
        let Some(body_bvh) = body.bvh.as_ref() else { return 0; };
        let Some(armor_bvh) = self.mesh.bvh.as_ref() else { return 0; };
        let nt = self.mesh.indices.len() / 3;
        let to_hide: Vec<usize> = (0..nt)
            .into_par_iter()
            .filter(|&t| !self.mesh.deleted_tris[t])
            .filter_map(|t| {
                let ia = self.mesh.indices[t * 3] as usize;
                let ib = self.mesh.indices[t * 3 + 1] as usize;
                let ic = self.mesh.indices[t * 3 + 2] as usize;
                // Never touch vertices pinned as a rigid 3D prop (hip pouches, buckles, etc.)!
                if self.mesh.is_vert_rigid(ia as u32) || self.mesh.is_vert_rigid(ib as u32) || self.mesh.is_vert_rigid(ic as u32) {
                    return None;
                }
                let pa = self.mesh.working_pos[ia];
                let pb = self.mesh.working_pos[ib];
                let pc = self.mesh.working_pos[ic];
                let c = (pa + pb + pc) * (1.0 / 3.0);
                let hit = body_bvh.nearest_surface(&body.working_pos, &body.indices, c)?;
                if hit.dist_sq > 5.5 * 5.5 {
                    return None;
                }
                let bn = interp_body_normal(body, hit.tri_idx, hit.bary);
                let fnrm = (pc - pa).cross(pb - pa).normalize_or_zero();
                if fnrm.len_sq() < 0.25 || fnrm.dot(bn) > -0.38 {
                    return None;
                }
                // Cast an outward ray along +bn against the armor's OWN BVH:
                // Only strip if a thin outer armor shell covers this triangle within 0.04..2.0 cm!
                let ray = crate::math::Ray { origin: c + bn * 0.04, dir: bn };
                let outer = armor_bvh.raycast(&self.mesh.working_pos, &self.mesh.working_norm, &self.mesh.indices, ray)?;
                if outer.tri_idx != t && outer.t <= 2.0 && outer.normal.dot(bn) > 0.18 {
                    Some(t)
                } else {
                    None
                }
            })
            .collect();
        if to_hide.is_empty() || to_hide.len() * 10 >= self.mesh.active_tri_count() * 8 {
            return 0;
        }
        self.push_undo();
        for &t in &to_hide {
            self.mesh.deleted_tris[t] = true;
            self.mesh.selected_tris[t] = false;
        }
        self.mesh.rebuild_bvh();
        self.mesh.gpu_version += 1;
        to_hide.len()
    }

    /// Paint or erase the ZBrush-style Freeze Mask (`masked_verts`: 1.0 = frozen, 0.0 = free).
    pub fn paint_mask_verts(&mut self, center: Vec3, radius: f32, mask_on: bool, strength: f32, symmetry_x: bool) {
        let nv = self.mesh.working_pos.len();
        if self.mesh.masked_verts.len() != nv {
            self.mesh.masked_verts.resize(nv, 0.0);
        }
        let r2 = radius * radius;
        let centers = if symmetry_x {
            vec![center, Vec3::new(-center.x, center.y, center.z)]
        } else {
            vec![center]
        };
        let mut changed = false;
        for i in 0..nv {
            let p = self.mesh.working_pos[i];
            let mut w = 0.0f32;
            for &c in &centers {
                let d2 = (p - c).len_sq();
                if d2 < r2 {
                    w = w.max(brush_falloff(d2.sqrt(), radius));
                }
            }
            if w > 1e-4 {
                let delta = w * (strength * 0.85 + 0.15);
                let prev = self.mesh.masked_verts[i];
                self.mesh.masked_verts[i] = if mask_on {
                    (prev + delta).min(1.0)
                } else {
                    (prev - delta).max(0.0)
                };
                if (self.mesh.masked_verts[i] - prev).abs() > 1e-4 {
                    changed = true;
                }
            }
        }
        if changed {
            self.mesh.gpu_version += 1;
        }
    }

    /// Flood-masks (or unmasks) a spatially welded connected island (e.g. Shift+Click a hip pouch or buckle!).
    pub fn mask_connected_island(&mut self, seed_tri: usize, mask_on: bool) -> usize {
        let prev_sel = self.mesh.selected_tris.clone();
        self.mesh.selected_tris.fill(false);
        let _ = self.select_connected_island(seed_tri, true);
        let nv = self.mesh.working_pos.len();
        if self.mesh.masked_verts.len() != nv {
            self.mesh.masked_verts.resize(nv, 0.0);
        }
        let val = if mask_on { 1.0 } else { 0.0 };
        let mut count = 0usize;
        for t in 0..(self.mesh.indices.len() / 3) {
            if self.mesh.selected_tris[t] {
                for k in 0..3 {
                    let vi = self.mesh.indices[t * 3 + k] as usize;
                    if (self.mesh.masked_verts[vi] - val).abs() > 1e-3 {
                        self.mesh.masked_verts[vi] = val;
                        count += 1;
                    }
                }
            }
        }
        self.mesh.selected_tris = prev_sel;
        self.mesh.gpu_version += 1;
        count
    }

    pub fn blur_mask(&mut self) {
        self.mesh.ensure_neighbors();
        let nv = self.mesh.working_pos.len();
        if self.mesh.masked_verts.len() != nv { return; }
        let nbrs = self.mesh.neighbors.as_deref().unwrap();
        let prev = self.mesh.masked_verts.clone();
        for i in 0..nv {
            let nb = &nbrs[i];
            if nb.is_empty() { continue; }
            let mut sum = prev[i];
            for &j in nb { sum += prev[j as usize]; }
            self.mesh.masked_verts[i] = sum / (nb.len() as f32 + 1.0);
        }
        self.mesh.gpu_version += 1;
    }

    pub fn invert_mask(&mut self) {
        let nv = self.mesh.working_pos.len();
        if self.mesh.masked_verts.len() != nv {
            self.mesh.masked_verts.resize(nv, 0.0);
        }
        for m in &mut self.mesh.masked_verts {
            *m = 1.0 - *m;
        }
        self.mesh.gpu_version += 1;
    }

    pub fn clear_mask(&mut self) {
        if self.mesh.masked_verts.iter().any(|&m| m > 1e-4) {
            self.mesh.masked_verts.fill(0.0);
            self.mesh.gpu_version += 1;
        }
    }

    /// Pins all vertices of the currently selected triangles (e.g. hip pouches, buckles, daggers)
    /// as a Rigid Prop so they ride rigidly with 0% squishing during Smart Fit, ARAP, and 3D Cage!
    pub fn pin_selected_as_rigid_prop(&mut self) -> usize {
        let mut verts = Vec::new();
        let mut seen = HashSet::new();
        for t in 0..(self.mesh.indices.len() / 3) {
            if !self.mesh.deleted_tris[t] && self.mesh.selected_tris[t] {
                for k in 0..3 {
                    let vi = self.mesh.indices[t * 3 + k];
                    if seen.insert(vi) {
                        verts.push(vi);
                    }
                }
            }
        }
        if verts.is_empty() {
            return 0;
        }
        let n = verts.len();
        self.mesh.rigid_props.push(verts);
        self.mesh.selected_tris.fill(false);
        self.mesh.gpu_version += 1;
        n
    }

    pub fn clear_rigid_props(&mut self) {
        if !self.mesh.rigid_props.is_empty() {
            self.mesh.rigid_props.clear();
            self.mesh.gpu_version += 1;
        }
    }

    /// Soft-Feathered Regional Transform on the Painted Selection!
    /// Smoothly raises/lowers (`raise_z_cm`), shrinks/expands inward/outward (`shrink_cm`),
    /// and/or scales X/Y width (`scale_xy`) ONLY on the selected faces with a smooth cosine
    /// falloff across `feather_cm` into the surrounding armor — seam-locked (zero cracks!) and
    /// optionally Skin-Stop clamped so it NEVER penetrates inside the character skin!
    pub fn transform_selected_feathered(
        &mut self,
        body: Option<&Mesh3D>,
        target: &str,
        raise_z_cm: f32,
        shrink_cm: f32,
        scale_xy: f32,
        feather_cm: f32,
        skin_stop: bool,
        clearance_cm: f32,
    ) -> usize {
        let nt = self.mesh.indices.len() / 3;
        let nv = self.mesh.working_pos.len();
        if nt == 0 || nv == 0 {
            return 0;
        }
        let mut sel_vert = vec![false; nv];
        let mut sel_pts = Vec::new();
        let mut centroid = Vec3::ZERO;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] || !self.mesh.selected_tris[t] {
                continue;
            }
            for k in 0..3 {
                let vi = self.mesh.indices[t * 3 + k] as usize;
                if !sel_vert[vi] {
                    sel_vert[vi] = true;
                    let p = self.mesh.working_pos[vi];
                    sel_pts.push(p);
                    centroid += p;
                }
            }
        }
        if sel_pts.is_empty() {
            return 0;
        }
        centroid = centroid / (sel_pts.len() as f32);

        let f_rad = feather_cm.max(0.1);
        let f_rad2 = f_rad * f_rad;
        let step = (sel_pts.len() / 800).max(1);
        let sample_pts: Vec<Vec3> = sel_pts.iter().step_by(step).copied().collect();
        let mut bb = Aabb::EMPTY;
        for &p in &sample_pts { bb.expand_point(p); }
        let pad_min = bb.min - Vec3::splat(f_rad);
        let pad_max = bb.max + Vec3::splat(f_rad);

        let pos = &self.mesh.working_pos;
        let norm = &self.mesh.working_norm;
        let clr = clearance_cm.max(0.15);

        let deltas: Vec<(u32, [f32; 3])> = (0..nv)
            .into_par_iter()
            .filter_map(|i| {
                let p = pos[i];
                let w = if sel_vert[i] {
                    1.0f32
                } else {
                    if p.x < pad_min.x || p.x > pad_max.x || p.y < pad_min.y || p.y > pad_max.y || p.z < pad_min.z || p.z > pad_max.z {
                        return None;
                    }
                    let mut min_d2 = f_rad2;
                    for &sp in &sample_pts {
                        let d2 = (p - sp).len_sq();
                        if d2 < min_d2 {
                            min_d2 = d2;
                        }
                    }
                    if min_d2 >= f_rad2 {
                        return None;
                    }
                    let t = (min_d2.sqrt() / f_rad).clamp(0.0, 1.0);
                    0.5 * (1.0 + (std::f32::consts::PI * t).cos())
                };
                if w <= 1e-4 {
                    return None;
                }
                let free_w = 1.0 - self.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
                if free_w <= 1e-3 {
                    return None;
                }
                let w = w * free_w;
                let mut desired = p;
                if (scale_xy - 1.0).abs() > 1e-4 {
                    let s = 1.0 + (scale_xy - 1.0) * w;
                    desired.x = centroid.x + (desired.x - centroid.x) * s;
                    desired.y = centroid.y + (desired.y - centroid.y) * s;
                }
                if shrink_cm.abs() > 1e-4 {
                    let inward_dir = if let Some(b) = body {
                        if let Some(hit) = b.bvh.as_ref().and_then(|bvh| bvh.nearest_surface(&b.working_pos, &b.indices, p)) {
                            let bn = interp_body_normal(b, hit.tri_idx, hit.bary);
                            if bn.len_sq() > 0.25 { -bn } else { -norm[i] }
                        } else {
                            -norm[i]
                        }
                    } else {
                        -norm[i]
                    };
                    desired += inward_dir * (shrink_cm * w);
                }
                if raise_z_cm.abs() > 1e-4 {
                    desired.z += raise_z_cm * w;
                }
                if skin_stop {
                    if let Some(b) = body {
                        if let Some(clamped) = clamp_point_outside_body(desired, b, clr) {
                            desired = clamped;
                        }
                    }
                }
                let d = desired - p;
                if d.len_sq() > 1e-7 {
                    Some((i as u32, d.to_array()))
                } else {
                    None
                }
            })
            .collect();

        if deltas.is_empty() {
            return 0;
        }
        self.push_undo();
        let moved = deltas.len();
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
        moved
    }

    /// Automatic anti-clipping clearance: pushes any armor vertex inside or closer than `margin_cm`
    /// to the active body surface cleanly outward along the body normal!
    pub fn auto_push_out_clipping(&mut self, body: &Mesh3D, target: &str, margin_cm: f32) -> usize {
        let Some(body_bvh) = body.bvh.as_ref() else { return 0; };
        let cur_pos = &self.mesh.working_pos;
        let adjustments: Vec<(u32, [f32; 3])> = cur_pos
            .par_iter()
            .enumerate()
            .filter_map(|(vi, &p)| {
                let hit = body_bvh.nearest_surface(&body.working_pos, &body.indices, p)?;
                if hit.dist_sq > (margin_cm + 6.0).powi(2) {
                    return None;
                }
                let ia = body.indices[hit.tri_idx * 3] as usize;
                let ib = body.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body.working_norm[ia] * hit.bary[0]
                    + body.working_norm[ib] * hit.bary[1]
                    + body.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (p - hit.point).dot(bn);
                if signed < margin_cm && signed > -5.0 {
                    let push = (margin_cm - signed).min(4.0);
                    let delta = bn * push;
                    Some((vi as u32, delta.to_array()))
                } else {
                    None
                }
            })
            .collect();
        if adjustments.is_empty() {
            return 0;
        }
        self.push_undo();
        let count = adjustments.len();
        let layer = self.layer_mut(target);
        for (vi, d) in adjustments {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        count
    }

    /// Snap & scale the component neatly into an anatomical Dragonwilds body anchor box.
    pub fn snap_to_box(&mut self, target_min: Vec3, target_max: Vec3, fit_width: bool) {
        let ext = self.mesh.bounds.extent();
        let t_ext = target_max - target_min;
        let t_center = (target_min + target_max) * 0.5;
        let scale = if fit_width {
            let sx = t_ext.x / ext.x.max(1e-3);
            let sz = t_ext.z / ext.z.max(1e-3);
            sx.min(sz).clamp(0.05, 250.0)
        } else {
            (t_ext.z / ext.z.max(1e-3)).clamp(0.05, 250.0)
        };
        self.neutral.scale = [scale, scale, scale];
        self.neutral.translate = [
            t_center.x - self.mesh.center.x,
            t_center.y - self.mesh.center.y,
            t_center.z - self.mesh.center.z,
        ];
    }

    /// Auto-position & scale a newly dropped GLB/FBX armor onto the character's target slot region.
    pub fn auto_align_to_slot(&mut self, slot: ArmorSlot) {
        let ext = self.mesh.bounds.extent();
        let h = ext.z.max(1e-4);
        let (target_z_lo, target_z_hi) = match slot {
            ArmorSlot::Head => (156.0, 189.0),
            ArmorSlot::Legs => (2.0, 102.0),
            ArmorSlot::Torso => (84.0, 158.0),
        };
        let target_h = target_z_hi - target_z_lo;
        // Only auto-rescale if dramatically outside Dragonwilds cm scale (e.g. meters or tiny/huge export)
        let mut s = 1.0f32;
        if h < 12.0 || h > 260.0 {
            s = target_h / h;
        }
        let target_center = Vec3::new(0.0, 0.0, (target_z_lo + target_z_hi) * 0.5);
        let cur_center = self.mesh.center;
        // If already reasonably close to the slot region (within 20 cm) and sane scale, leave at exact authored coords
        if (s - 1.0).abs() > 0.05 || (cur_center - target_center).len() > 35.0 {
            self.neutral.scale = [s, s, s];
            self.neutral.translate = [
                target_center.x - cur_center.x,
                target_center.y - cur_center.y,
                target_center.z - cur_center.z,
            ];
        }
    }

    /// Cut / delete triangles on one side of a plane (optionally mirrored on |X| for symmetric sleeve trimming).
    #[allow(dead_code)]
    pub fn plane_cut(&mut self, axis: usize, threshold: f32, delete_above: bool, abs_x: bool) -> usize {
        self.push_undo();
        let mut cut = 0usize;
        let nt = self.mesh.indices.len() / 3;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] {
                continue;
            }
            let ia = self.mesh.indices[t * 3] as usize;
            let ib = self.mesh.indices[t * 3 + 1] as usize;
            let ic = self.mesh.indices[t * 3 + 2] as usize;
            let c = (self.mesh.working_pos[ia] + self.mesh.working_pos[ib] + self.mesh.working_pos[ic]) * (1.0 / 3.0);
            let v = if abs_x && axis == 0 { c.x.abs() } else { c.axis(axis) };
            let hit = if delete_above { v > threshold } else { v < threshold };
            if hit {
                self.mesh.deleted_tris[t] = true;
                self.mesh.selected_tris[t] = false;
                cut += 1;
            }
        }
        if cut == 0 {
            self.undo.pop();
        }
        cut
    }

    pub fn delete_selected_faces(&mut self) -> usize {
        let count = self.mesh.selected_tri_count();
        if count == 0 {
            return 0;
        }
        self.push_undo();
        for t in 0..self.mesh.deleted_tris.len() {
            if self.mesh.selected_tris[t] {
                self.mesh.deleted_tris[t] = true;
                self.mesh.selected_tris[t] = false;
            }
        }
        count
    }

    pub fn keep_only_selected_faces(&mut self) -> usize {
        if self.mesh.selected_tri_count() == 0 {
            return 0;
        }
        self.push_undo();
        let mut cut = 0;
        for t in 0..self.mesh.deleted_tris.len() {
            if !self.mesh.selected_tris[t] && !self.mesh.deleted_tris[t] {
                self.mesh.deleted_tris[t] = true;
                cut += 1;
            }
            self.mesh.selected_tris[t] = false;
        }
        cut
    }

    pub fn restore_cut_faces(&mut self) {
        if self.mesh.deleted_tris.iter().any(|&d| d) {
            self.push_undo();
            self.mesh.deleted_tris.fill(false);
        }
    }

    pub fn assign_selected_to_material(&mut self, mat_idx: u32) -> usize {
        let count = self.mesh.selected_tri_count();
        if count == 0 || (mat_idx as usize) >= self.mesh.materials.len() {
            return 0;
        }
        self.push_undo();
        for t in 0..self.mesh.tri_materials.len() {
            if self.mesh.selected_tris[t] && !self.mesh.deleted_tris[t] {
                self.mesh.tri_materials[t] = mat_idx;
            }
        }
        count
    }

    pub fn add_material_slot(&mut self, name: String, color: [f32; 4]) -> usize {
        let idx = self.mesh.materials.len();
        self.mesh.materials.push(MaterialData { name: name.clone(), base_color: color, texture: None });
        self.config.material_slots.push(MaterialSlotConfig::default_for_index(idx, name, color));
        idx
    }

    /// Smart Paint-Select brush:
    /// - `smart_normal`: only paints faces oriented similarly to the surface under the cursor (`dot > 0.18`),
    ///   preventing accidental bleed-through onto back walls or across sharp 90° armor creases.
    /// - `same_material`: restricts painting to triangles sharing the seed triangle's material/dye slot.
    pub fn smart_paint_select_faces(
        &mut self,
        center: Vec3,
        hit_normal: Vec3,
        seed_tri: Option<usize>,
        radius: f32,
        select: bool,
        symmetry_x: bool,
        smart_normal: bool,
        same_material: bool,
    ) -> usize {
        let r2 = radius * radius;
        let nt = self.mesh.indices.len() / 3;
        let hn = hit_normal.normalize_or_zero();
        let mir_hn = Vec3::new(-hn.x, hn.y, hn.z).normalize_or_zero();
        let centers: Vec<(Vec3, Vec3)> = if symmetry_x {
            vec![(center, hn), (Vec3::new(-center.x, center.y, center.z), mir_hn)]
        } else {
            vec![(center, hn)]
        };
        let seed_mat = if same_material {
            seed_tri.and_then(|st| self.mesh.tri_materials.get(st).copied())
        } else {
            None
        };
        let mut changed = 0usize;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] {
                continue;
            }
            if let Some(sm) = seed_mat {
                if self.mesh.tri_materials.get(t).copied().unwrap_or(0) != sm {
                    continue;
                }
            }
            let ia = self.mesh.indices[t * 3] as usize;
            let ib = self.mesh.indices[t * 3 + 1] as usize;
            let ic = self.mesh.indices[t * 3 + 2] as usize;
            let pa = self.mesh.working_pos[ia];
            let pb = self.mesh.working_pos[ib];
            let pc = self.mesh.working_pos[ic];
            let c = (pa + pb + pc) * (1.0 / 3.0);
            let tri_norm = if smart_normal {
                let fnrm = (pb - pa).cross(pc - pa).normalize_or_zero();
                if fnrm.len_sq() > 1e-6 {
                    fnrm
                } else {
                    (self.mesh.working_norm[ia] + self.mesh.working_norm[ib] + self.mesh.working_norm[ic]).normalize_or_zero()
                }
            } else {
                Vec3::ZERO
            };
            let hit = centers.iter().any(|&(p, nref)| {
                if (c - p).len_sq() >= r2 {
                    return false;
                }
                if smart_normal && nref.len_sq() > 0.25 {
                    tri_norm.dot(nref) > 0.18
                } else {
                    true
                }
            });
            if hit && self.mesh.selected_tris[t] != select {
                self.mesh.selected_tris[t] = select;
                changed += 1;
            }
        }
        if changed > 0 {
            self.mesh.gpu_version += 1;
        }
        changed
    }

    /// Flood-selects (or deselects) an entire spatially-connected sub-part/island starting from `seed_tri`!
    /// Welds UV seams on a 1.5 mm grid so belts, buckles, pauldrons, or straps select cleanly in 1 Shift+Click.
    pub fn select_connected_island(&mut self, seed_tri: usize, select: bool) -> usize {
        let nt = self.mesh.indices.len() / 3;
        if seed_tri >= nt || self.mesh.deleted_tris[seed_tri] {
            return 0;
        }
        let quant = |p: Vec3| -> (i32, i32, i32) {
            ((p.x / 0.15).round() as i32, (p.y / 0.15).round() as i32, (p.z / 0.15).round() as i32)
        };
        let mut cell_tris: HashMap<(i32, i32, i32), Vec<usize>> = HashMap::new();
        for t in 0..nt {
            if self.mesh.deleted_tris[t] { continue; }
            for k in 0..3 {
                let p = self.mesh.working_pos[self.mesh.indices[t * 3 + k] as usize];
                cell_tris.entry(quant(p)).or_default().push(t);
            }
        }
        let mut visited = vec![false; nt];
        let mut queue = VecDeque::new();
        visited[seed_tri] = true;
        queue.push_back(seed_tri);
        let mut count = 0usize;
        while let Some(t) = queue.pop_front() {
            if self.mesh.selected_tris[t] != select {
                self.mesh.selected_tris[t] = select;
                count += 1;
            }
            for k in 0..3 {
                let p = self.mesh.working_pos[self.mesh.indices[t * 3 + k] as usize];
                if let Some(nbrs) = cell_tris.get(&quant(p)) {
                    for &nb in nbrs {
                        if !visited[nb] && !self.mesh.deleted_tris[nb] {
                            visited[nb] = true;
                            queue.push_back(nb);
                        }
                    }
                }
            }
        }
        if count > 0 {
            self.mesh.gpu_version += 1;
        }
        count
    }

    /// Grows the current face selection outward by 1 triangle ring (spatially welded).
    pub fn grow_face_selection(&mut self) -> usize {
        let nt = self.mesh.indices.len() / 3;
        let quant = |p: Vec3| -> (i32, i32, i32) {
            ((p.x / 0.15).round() as i32, (p.y / 0.15).round() as i32, (p.z / 0.15).round() as i32)
        };
        let mut sel_cells: HashSet<(i32, i32, i32)> = HashSet::new();
        for t in 0..nt {
            if !self.mesh.deleted_tris[t] && self.mesh.selected_tris[t] {
                for k in 0..3 {
                    sel_cells.insert(quant(self.mesh.working_pos[self.mesh.indices[t * 3 + k] as usize]));
                }
            }
        }
        if sel_cells.is_empty() {
            return 0;
        }
        let mut added = 0usize;
        for t in 0..nt {
            if self.mesh.deleted_tris[t] || self.mesh.selected_tris[t] {
                continue;
            }
            if (0..3).any(|k| sel_cells.contains(&quant(self.mesh.working_pos[self.mesh.indices[t * 3 + k] as usize]))) {
                self.mesh.selected_tris[t] = true;
                added += 1;
            }
        }
        if added > 0 {
            self.mesh.gpu_version += 1;
        }
        added
    }

    pub fn invert_face_selection(&mut self) -> usize {
        let mut count = 0usize;
        for t in 0..self.mesh.selected_tris.len() {
            if !self.mesh.deleted_tris[t] {
                self.mesh.selected_tris[t] = !self.mesh.selected_tris[t];
                if self.mesh.selected_tris[t] {
                    count += 1;
                }
            } else {
                self.mesh.selected_tris[t] = false;
            }
        }
        self.mesh.gpu_version += 1;
        count
    }

    pub fn clear_face_selection(&mut self) {
        if self.mesh.selected_tris.iter().any(|&s| s) {
            self.mesh.selected_tris.fill(false);
            self.mesh.gpu_version += 1;
        }
    }

    /// Detaches all currently painted/selected triangles into a brand-new standalone `Mesh3D`
    /// at their exact live world positions, and hides/cuts them from this source mesh (undoable!).
    pub fn detach_selected_as_mesh(&mut self, new_name: String) -> Option<Mesh3D> {
        let sel_count = self.mesh.selected_tri_count();
        if sel_count == 0 {
            return None;
        }
        let nt = self.mesh.indices.len() / 3;
        let mut old_to_new: HashMap<u32, u32> = HashMap::new();
        let mut pos = Vec::new();
        let mut uvs = Vec::new();
        let mut idx = Vec::with_capacity(sel_count * 3);
        let mut tmat = Vec::with_capacity(sel_count);

        for t in 0..nt {
            if self.mesh.deleted_tris[t] || !self.mesh.selected_tris[t] {
                continue;
            }
            for k in 0..3 {
                let ov = self.mesh.indices[t * 3 + k];
                let nv = *old_to_new.entry(ov).or_insert_with(|| {
                    let id = pos.len() as u32;
                    pos.push(self.mesh.working_pos[ov as usize]);
                    uvs.push(self.mesh.uvs.get(ov as usize).copied().unwrap_or(Vec2::ZERO));
                    id
                });
                idx.push(nv);
            }
            tmat.push(self.mesh.tri_materials.get(t).copied().unwrap_or(0));
        }
        if idx.is_empty() {
            return None;
        }
        self.push_undo();
        for t in 0..nt {
            if self.mesh.selected_tris[t] {
                self.mesh.deleted_tris[t] = true;
                self.mesh.selected_tris[t] = false;
            }
        }
        self.mesh.rebuild_bvh();
        self.mesh.gpu_version += 1;

        let norms = compute_smooth_normals(&pos, &idx, None);
        Some(Mesh3D::new(new_name, pos, norms, uvs, idx, tmat, self.mesh.materials.clone(), Vec::new()))
    }

    /// Bakes neutral edits into base geometry and runs `Mesh3D::cleanup_mesh`.
    /// Only bakes/clears undo when cleanup actually removes deleted, degenerate, duplicate, or debris geometry!
    pub fn cleanup_geometry(&mut self, remove_tiny_islands: bool) -> (usize, usize, usize) {
        let mut probe = self.mesh.clone();
        let (rt, ri, rv) = probe.cleanup_mesh(remove_tiny_islands);
        if rt == 0 && ri == 0 && rv == 0 {
            return (0, 0, 0);
        }
        self.bake_neutral_into_base();
        let res = self.mesh.cleanup_mesh(remove_tiny_islands);
        self.neutral = TransformLayer::default();
        self.morph_edits.clear();
        self.undo.clear();
        self.redo.clear();
        res
    }

    /// Hot-swaps the underlying 3D mesh with an updated `.glb`/`.fbx` while preserving all
    /// user-configured JBM settings (slot, target UE path, jiggle, hide hair, clearance) AND
    /// all JBM shader color parameter names & dye channels (matched by material name or index).
    /// Returns `true` if the new mesh shares the previous mesh's coordinate frame (so existing
    /// neutral translate/rotate/scale/inflate was kept), or `false` if it's a fresh raw export
    /// that should be auto-fitted onto the component's body anchor.
    pub fn replace_mesh_preserving_config(&mut self, new_mesh: Mesh3D) -> bool {
        let old_center = self.mesh.center;
        let old_h = self.mesh.bounds.extent().z.max(1e-3);
        let new_h = new_mesh.bounds.extent().z.max(1e-3);
        let h_ratio = new_h / old_h;
        let same_frame = (new_mesh.center - old_center).len() < 22.0 && (0.65..=1.55).contains(&h_ratio);

        let old_slots = self.config.material_slots.clone();
        let new_slots: Vec<MaterialSlotConfig> = new_mesh
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| {
                if let Some(prev) = old_slots
                    .iter()
                    .find(|s| s.name.eq_ignore_ascii_case(&m.name))
                    .or_else(|| old_slots.get(i))
                {
                    let mut kept = prev.clone();
                    kept.name = m.name.clone();
                    kept.base_color = m.base_color;
                    kept
                } else {
                    MaterialSlotConfig::default_for_index(i, m.name.clone(), m.base_color)
                }
            })
            .collect();

        self.config.material_slots = new_slots;
        self.mesh = new_mesh;
        if same_frame {
            self.neutral.sculpt.clear();
        } else {
            self.neutral = TransformLayer::default();
        }
        self.morph_edits.clear();
        self.undo.clear();
        self.redo.clear();
        same_frame
    }

    /// Hard-clamps vertices on `target` layer so NONE can sit inside or closer than `clearance_cm`
    /// to the character body skin! Returns the number of vertices clamped outward.
    pub fn clamp_layer_to_skin(
        &mut self,
        body: &Mesh3D,
        target: &str,
        clearance_cm: f32,
        only_verts: Option<&[u32]>,
    ) -> usize {
        if body.bvh.is_none() {
            return 0;
        }
        let cur_pos = &self.mesh.working_pos;
        let deltas: Vec<(u32, [f32; 3])> = if let Some(verts) = only_verts {
            verts
                .par_iter()
                .filter_map(|&vi| {
                    let p = *cur_pos.get(vi as usize)?;
                    let clamped = clamp_point_outside_body(p, body, clearance_cm)?;
                    let d = clamped - p;
                    if d.len_sq() > 1e-7 { Some((vi, d.to_array())) } else { None }
                })
                .collect()
        } else {
            cur_pos
                .par_iter()
                .enumerate()
                .filter_map(|(i, &p)| {
                    let clamped = clamp_point_outside_body(p, body, clearance_cm)?;
                    let d = clamped - p;
                    if d.len_sq() > 1e-7 { Some((i as u32, d.to_array())) } else { None }
                })
                .collect()
        };
        if deltas.is_empty() {
            return 0;
        }
        let count = deltas.len();
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
        count
    }

    /// Skin-Safe Paint Brushes (`SkinClean` and `SkinPush`):
    /// - **`SkinClean`**: Cleans/smooths bumpy or wrinkled armor AND lifts any skin-clipping verts
    ///   outward, while strictly clamping every touched vertex at `body_skin + clearance_cm` so it
    ///   NEVER passes inside the body! Holding `Alt` gently seats loose floating armor down toward
    ///   the skin — stopping dead at `skin + clearance_cm`.
    /// - **`SkinPush`**: Pushes armor smoothly outward along surface normals; holding `Alt` pushes
    ///   armor INWARD toward the body — **hard-clamped so it NEVER goes further than the body skin
    ///   (`body_skin + clearance_cm`)!**
    pub fn apply_skin_safe_brush(
        &mut self,
        body: &Mesh3D,
        target: &str,
        target_scale: f32,
        mode: SculptMode,
        center: Vec3,
        radius: f32,
        strength: f32,
        clearance_cm: f32,
        invert: bool,
        symmetry_x: bool,
    ) {
        let Some(body_bvh) = body.bvh.as_ref() else { return; };
        let r2 = radius * radius;
        let centers = if symmetry_x {
            vec![center, Vec3::new(-center.x, center.y, center.z)]
        } else {
            vec![center]
        };
        if mode == SculptMode::SkinClean {
            self.mesh.ensure_neighbors();
        }
        let pos = &self.mesh.working_pos;
        let norm = &self.mesh.working_norm;
        let nbrs_opt = if mode == SculptMode::SkinClean { self.mesh.neighbors.as_deref() } else { None };
        let nv = pos.len();
        let clr = clearance_cm.max(0.15);

        let deltas: Vec<(u32, [f32; 3])> = (0..nv)
            .into_par_iter()
            .filter_map(|i| {
                let p = pos[i];
                let mut w = 0.0f32;
                for &c in &centers {
                    let d2 = (p - c).len_sq();
                    if d2 < r2 {
                        w = w.max(brush_falloff(d2.sqrt(), radius));
                    }
                }
                if w <= 1e-4 {
                    return None;
                }
                let free_w = 1.0 - self.mesh.masked_verts.get(i).copied().unwrap_or(0.0);
                if free_w <= 1e-3 {
                    return None;
                }
                let w = w * free_w;
                let mut desired = match mode {
                    SculptMode::SkinClean => {
                        // Smooth bumpy/wrinkled geometry with Laplacian neighbor average
                        let mut smooth_p = p;
                        if let Some(nbrs) = nbrs_opt {
                            let nb = &nbrs[i];
                            if !nb.is_empty() {
                                let mut avg = Vec3::ZERO;
                                for &j in nb {
                                    avg += pos[j as usize];
                                }
                                avg = avg / (nb.len() as f32);
                                smooth_p = p + (avg - p) * (w * strength * 0.58);
                            }
                        }
                        // If Alt held: also gently pull floating armor down toward skin surface
                        if invert {
                            if let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, smooth_p) {
                                let bn = interp_body_normal(body, hit.tri_idx, hit.bary);
                                let seat = hit.point + bn * clr;
                                let signed = (smooth_p - hit.point).dot(bn);
                                if signed > clr && signed < 14.0 {
                                    smooth_p += (seat - smooth_p) * (w * strength * 0.42 * target_scale);
                                }
                            }
                        }
                        smooth_p
                    }
                    SculptMode::SkinPush => {
                        let sign = if invert { -1.0 } else { 1.0 };
                        let dir = if invert {
                            if let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) {
                                if hit.dist_sq < 25.0 * 25.0 {
                                    interp_body_normal(body, hit.tri_idx, hit.bary)
                                } else {
                                    norm[i]
                                }
                            } else {
                                norm[i]
                            }
                        } else {
                            norm[i]
                        };
                        p + dir * (w * strength * 0.72 * sign * target_scale)
                    }
                    SculptMode::Shrink => {
                        let sign = if invert { 1.0 } else { -1.0 };
                        let dir = if let Some(hit) = body_bvh.nearest_surface(&body.working_pos, &body.indices, p) {
                            let bn = interp_body_normal(body, hit.tri_idx, hit.bary);
                            if bn.len_sq() > 0.25 { bn } else { norm[i] }
                        } else {
                            norm[i]
                        };
                        p + dir * (w * strength * 0.78 * sign * target_scale)
                    }
                    _ => p,
                };

                // HARD SKIN-STOP BARRIER: Never allow armor vertex to move inside or closer than `clr` to body skin!
                if let Some(clamped) = clamp_point_outside_body(desired, body, clr) {
                    desired = clamped;
                }
                let d = desired - p;
                if d.len_sq() > 1e-7 {
                    Some((i as u32, d.to_array()))
                } else {
                    None
                }
            })
            .collect();

        if deltas.is_empty() {
            return;
        }
        let layer = self.layer_mut(target);
        for (vi, d) in deltas {
            let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
            e[0] += d[0];
            e[1] += d[1];
            e[2] += d[2];
        }
        self.sync_seam_sculpt(target);
    }

    pub fn apply_sculpt_brush(
        &mut self,
        target: &str,
        target_scale: f32,
        mode: SculptMode,
        center: Vec3,
        radius: f32,
        strength: f32,
        invert: bool,
        symmetry_x: bool,
    ) {
        let r2 = radius * radius;
        let sign = if invert { -1.0 } else { 1.0 };
        let centers = if symmetry_x {
            vec![center, Vec3::new(-center.x, center.y, center.z)]
        } else {
            vec![center]
        };
        let pos = self.mesh.working_pos.clone();
        let norm = self.mesh.working_norm.clone();
        let mask = self.mesh.masked_verts.clone();
        let nv = pos.len();
        match mode {
            SculptMode::Push => {
                let amp = strength * 0.70 * sign * target_scale;
                let layer = self.layer_mut(target);
                for c in &centers {
                    for i in 0..nv {
                        let d2 = (pos[i] - *c).len_sq();
                        if d2 >= r2 { continue; }
                        let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                        if free_w <= 1e-3 { continue; }
                        let w = brush_falloff(d2.sqrt(), radius) * amp * free_w;
                        let e = layer.sculpt.entry(i as u32).or_insert([0.0; 3]);
                        e[0] += norm[i].x * w;
                        e[1] += norm[i].y * w;
                        e[2] += norm[i].z * w;
                    }
                }
            }
            SculptMode::Stretch => {
                let amp = strength * 0.65 * sign * target_scale;
                let layer = self.layer_mut(target);
                for c in &centers {
                    for i in 0..nv {
                        let diff = pos[i] - *c;
                        let d2 = diff.len_sq();
                        if d2 >= r2 || d2 < 1e-6 { continue; }
                        let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                        if free_w <= 1e-3 { continue; }
                        let d = d2.sqrt();
                        let dir = diff / d;
                        let w = brush_falloff(d, radius) * amp * free_w;
                        let e = layer.sculpt.entry(i as u32).or_insert([0.0; 3]);
                        e[0] += dir.x * w;
                        e[1] += dir.y * w;
                        e[2] += dir.z * w;
                    }
                }
            }
            SculptMode::Smooth => {
                self.mesh.ensure_neighbors();
                let nbrs = self.mesh.neighbors.as_ref().unwrap().clone();
                let cur_map = self.layer(target).map(|l| l.sculpt.clone()).unwrap_or_default();
                let mut next = Vec::new();
                for c in &centers {
                    for i in 0..nv {
                        let d2 = (pos[i] - *c).len_sq();
                        if d2 >= r2 || nbrs[i].is_empty() { continue; }
                        let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                        if free_w <= 1e-3 { continue; }
                        let w = brush_falloff(d2.sqrt(), radius) * strength * 0.50 * free_w;
                        let mut avg = Vec3::ZERO;
                        for &j in &nbrs[i] {
                            if let Some(&sv) = cur_map.get(&j) {
                                avg += Vec3::from_array(sv);
                            }
                        }
                        avg = avg / (nbrs[i].len() as f32);
                        let cur = cur_map.get(&(i as u32)).copied().map(Vec3::from_array).unwrap_or(Vec3::ZERO);
                        next.push((i as u32, (cur + (avg - cur) * w).to_array()));
                    }
                }
                let layer = self.layer_mut(target);
                for (i, v) in next {
                    layer.sculpt.insert(i, v);
                }
            }
            SculptMode::RestoreDetails => {
                self.mesh.ensure_neighbors();
                let nbrs = self.mesh.neighbors.as_ref().unwrap().clone();
                let avg_scale = (self.neutral.scale[0] + self.neutral.scale[1] + self.neutral.scale[2]) / 3.0;
                if invert {
                    // Alt + Restore Details: erase sculpt offset smoothly back toward original base shape!
                    let layer = self.layer_mut(target);
                    for c in &centers {
                        for i in 0..nv {
                            let d2 = (pos[i] - *c).len_sq();
                            if d2 >= r2 { continue; }
                            let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                            if free_w <= 1e-3 { continue; }
                            let w = (brush_falloff(d2.sqrt(), radius) * strength * 0.55 * free_w).clamp(0.0, 1.0);
                            if let Some(sv) = layer.sculpt.get_mut(&(i as u32)) {
                                sv[0] *= 1.0 - w;
                                sv[1] *= 1.0 - w;
                                sv[2] *= 1.0 - w;
                            }
                        }
                    }
                } else {
                    // Default Restore Details: pop back original high-frequency surface relief at current fitted position!
                    let mut updates = Vec::new();
                    for c in &centers {
                        for i in 0..nv {
                            let d2 = (pos[i] - *c).len_sq();
                            if d2 >= r2 || nbrs[i].is_empty() { continue; }
                            let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                            if free_w <= 1e-3 { continue; }
                            let w = brush_falloff(d2.sqrt(), radius) * strength * 0.65 * target_scale * free_w;
                            let mut base_avg = Vec3::ZERO;
                            let mut cur_avg = Vec3::ZERO;
                            for &j in &nbrs[i] {
                                base_avg += self.mesh.base_pos[j as usize];
                                cur_avg += pos[j as usize];
                            }
                            let inv = 1.0 / (nbrs[i].len() as f32);
                            let orig_det = (self.mesh.base_pos[i] - base_avg * inv) * avg_scale;
                            let desired = cur_avg * inv + orig_det;
                            let d = (desired - pos[i]) * w;
                            if d.len_sq() > 1e-7 {
                                updates.push((i as u32, d.to_array()));
                            }
                        }
                    }
                    let layer = self.layer_mut(target);
                    for (vi, d) in updates {
                        let e = layer.sculpt.entry(vi).or_insert([0.0; 3]);
                        e[0] += d[0];
                        e[1] += d[1];
                        e[2] += d[2];
                    }
                }
            }
            _ => {}
        }
        self.sync_seam_sculpt(target);
    }

    /// Auto-assigns JBM Dye Channels (1–4) and UE5 shader parameter names across all material slots.
    pub fn auto_assign_jbm_dyes(&mut self, detected_params: &[(usize, String)]) -> usize {
        self.config.vanilla_compatible = true;
        self.config.jbm_standard_shape = true;
        self.config.m429_morph_rules = true;
        for (i, slot) in self.config.material_slots.iter_mut().enumerate() {
            let det = detected_params
                .iter()
                .find(|(si, _)| *si == i)
                .map(|(_, p)| p.as_str());
            slot.auto_assign_jbm_dye(i, det);
        }
        self.mesh.gpu_version += 1;
        self.config.material_slots.len()
    }

    /// Applies one of the 4-channel JBM live dye test palettes to every unlocked dye slot.
    pub fn apply_dye_palette(&mut self, palette: &crate::jbm_config::JbmDyePalette) {
        for slot in &mut self.config.material_slots {
            if slot.dye_channel == 0 {
                slot.preview_dye_strength = 0.0;
            } else {
                let ci = (slot.dye_channel.saturating_sub(1) as usize).min(3);
                slot.preview_dye_rgb = palette.channels[ci];
                slot.preview_dye_strength = palette.strength;
            }
        }
        self.mesh.gpu_version += 1;
    }

    /// Sweeps ALL JBM morph sliders at `+1.0` (and `-1.0` for negative-capable sliders) against
    /// `body_template`, returning per-slider clipping counts sorted worst-first so authors can
    /// immediately inspect and adjust any slider that pokes through!
    pub fn sweep_all_sliders(
        &self,
        body_template: &Mesh3D,
        jbm_standard: bool,
        slider_names: &[String],
    ) -> Vec<SliderSweepEntry> {
        let mut results: Vec<SliderSweepEntry> = Vec::new();
        let active_verts: Vec<bool> = {
            let mut v = vec![false; self.mesh.base_pos.len()];
            for t in 0..(self.mesh.indices.len() / 3) {
                if self.mesh.deleted_tris[t] { continue; }
                v[self.mesh.indices[t * 3] as usize] = true;
                v[self.mesh.indices[t * 3 + 1] as usize] = true;
                v[self.mesh.indices[t * 3 + 2] as usize] = true;
            }
            v
        };
        let active_count = active_verts.iter().filter(|&&b| b).count().max(1);

        // Include JBM_F_StandardShape baseline check first when on JBM Female!
        let mut tests: Vec<(String, f32)> = Vec::with_capacity(slider_names.len() + 1);
        if jbm_standard {
            tests.push(("JBM_F_StandardShape".into(), 1.0));
        }
        for s in slider_names {
            if s == "JBM_F_StandardShape" { continue; }
            tests.push((s.clone(), 1.0));
        }

        let mut body_eval = body_template.clone();
        let mut armor_pos = vec![Vec3::ZERO; self.mesh.base_pos.len()];

        for (slider, weight) in tests {
            // Deform body to this slider pose
            body_eval.working_pos.copy_from_slice(&body_eval.base_pos);
            if jbm_standard {
                body_eval.apply_morph("JBM_F_StandardShape", 1.0);
            }
            if slider != "JBM_F_StandardShape" {
                body_eval.apply_morph(&slider, weight);
            }
            body_eval.working_norm = compute_smooth_normals(&body_eval.working_pos, &body_eval.indices, None);
            body_eval.rebuild_bvh();
            let Some(bvh) = body_eval.bvh.as_ref() else { continue; };

            // Deform armor to this exact same slider pose (including neutral + standard + morph_edits!)
            armor_pos.copy_from_slice(&self.mesh.base_pos);
            apply_layer_to_positions(&mut armor_pos, &self.mesh.base_pos, &self.mesh.base_norm, self.mesh.center, &self.neutral, 1.0);
            if jbm_standard {
                if let Some(&mi) = self.mesh.morph_index.get("JBM_F_StandardShape") {
                    let m = &self.mesh.morphs[mi];
                    for (&vi, &d) in m.indices.iter().zip(m.deltas.iter()) {
                        let i = vi as usize;
                        if i < armor_pos.len() { armor_pos[i] += Vec3::new(d[0], d[1], d[2]); }
                    }
                }
                if let Some(layer) = self.morph_edits.get("JBM_F_StandardShape") {
                    apply_layer_to_positions(&mut armor_pos, &self.mesh.base_pos, &self.mesh.base_norm, self.mesh.center, layer, 1.0);
                }
            }
            if slider != "JBM_F_StandardShape" {
                if let Some(&mi) = self.mesh.morph_index.get(&slider) {
                    let m = &self.mesh.morphs[mi];
                    for (&vi, &d) in m.indices.iter().zip(m.deltas.iter()) {
                        let i = vi as usize;
                        if i < armor_pos.len() { armor_pos[i] += Vec3::new(d[0], d[1], d[2]) * weight; }
                    }
                }
                if let Some(layer) = self.morph_edits.get(&slider) {
                    apply_layer_to_positions(&mut armor_pos, &self.mesh.base_pos, &self.mesh.base_norm, self.mesh.center, layer, weight);
                }
            }

            // Measure clipping in parallel against body BVH
            let (clip_n, max_pen) = (0..armor_pos.len())
                .into_par_iter()
                .filter(|&i| active_verts[i])
                .map(|i| {
                    let p = armor_pos[i];
                    if let Some(hit) = bvh.nearest_surface(&body_eval.working_pos, &body_eval.indices, p) {
                        let ia = body_eval.indices[hit.tri_idx * 3] as usize;
                        let ib = body_eval.indices[hit.tri_idx * 3 + 1] as usize;
                        let ic = body_eval.indices[hit.tri_idx * 3 + 2] as usize;
                        let bn = (body_eval.working_norm[ia] * hit.bary[0]
                            + body_eval.working_norm[ib] * hit.bary[1]
                            + body_eval.working_norm[ic] * hit.bary[2])
                            .normalize_or_zero();
                        let signed = (p - hit.point).dot(bn);
                        if signed < -0.05 {
                            return (1usize, -signed);
                        }
                    }
                    (0usize, 0.0f32)
                })
                .reduce(|| (0usize, 0.0f32), |a, b| (a.0 + b.0, a.1.max(b.1)));

            results.push(SliderSweepEntry {
                slider,
                weight,
                clipping_verts: clip_n,
                clipping_pct: (clip_n as f32 / active_count as f32) * 100.0,
                max_penetration_cm: max_pen,
            });
        }
        // Sort worst clipping first, then alphabetical
        results.sort_by(|a, b| {
            b.clipping_verts
                .cmp(&a.clipping_verts)
                .then_with(|| b.max_penetration_cm.total_cmp(&a.max_penetration_cm))
                .then_with(|| a.slider.cmp(&b.slider))
        });
        results
    }

    /// Automatically lifts clipping vertices for a specific JBM morph slider (or `JBM_F_StandardShape`)
    /// directly inside `self.morph_edits[slider_name]` with smooth neighbor feathering and UV-seam lock,
    /// keeping Neutral / Vanilla geometry 100% untouched!
    pub fn auto_fix_slider_clipping(
        &mut self,
        body_template: &Mesh3D,
        jbm_standard: bool,
        slider_name: &str,
        weight: f32,
        clearance_cm: f32,
    ) -> usize {
        if weight.abs() < 1e-3 {
            return 0;
        }
        let clr = clearance_cm.clamp(0.15, 2.5);
        let mut body_eval = body_template.clone();
        body_eval.working_pos.copy_from_slice(&body_eval.base_pos);
        if jbm_standard {
            body_eval.apply_morph("JBM_F_StandardShape", 1.0);
        }
        if slider_name != "JBM_F_StandardShape" {
            body_eval.apply_morph(slider_name, weight);
        }
        body_eval.working_norm = compute_smooth_normals(&body_eval.working_pos, &body_eval.indices, None);
        body_eval.rebuild_bvh();
        let Some(bvh) = body_eval.bvh.as_ref() else { return 0; };

        let mut sliders_map = HashMap::new();
        if slider_name != "JBM_F_StandardShape" {
            sliders_map.insert(slider_name.to_string(), weight);
        }
        self.evaluate(jbm_standard, &sliders_map, false);
        let nv = self.mesh.working_pos.len();
        let mut deltas = vec![Vec3::ZERO; nv];
        let mut fixed = 0usize;

        for i in 0..nv {
            let p = self.mesh.working_pos[i];
            if let Some(hit) = bvh.nearest_surface(&body_eval.working_pos, &body_eval.indices, p) {
                let ia = body_eval.indices[hit.tri_idx * 3] as usize;
                let ib = body_eval.indices[hit.tri_idx * 3 + 1] as usize;
                let ic = body_eval.indices[hit.tri_idx * 3 + 2] as usize;
                let bn = (body_eval.working_norm[ia] * hit.bary[0]
                    + body_eval.working_norm[ib] * hit.bary[1]
                    + body_eval.working_norm[ic] * hit.bary[2])
                    .normalize_or_zero();
                let signed = (p - hit.point).dot(bn);
                if signed < clr && bn.len_sq() > 0.5 && (p - hit.point).len() < 8.0 {
                    let push = (clr - signed).min(5.0);
                    deltas[i] = bn * (push / weight);
                    fixed += 1;
                }
            }
        }
        if fixed == 0 {
            return 0;
        }
        // Smoothly feather delta into 1-ring neighbors so lifted patch blends seamlessly with zero sharp ridges!
        self.mesh.ensure_neighbors();
        if let Some(ref nbrs) = self.mesh.neighbors {
            let orig = deltas.clone();
            for i in 0..nv {
                if orig[i].len_sq() < 1e-8 && !nbrs[i].is_empty() {
                    let mut sum = Vec3::ZERO;
                    let mut cnt = 0.0f32;
                    for &j in &nbrs[i] {
                        if orig[j as usize].len_sq() > 1e-8 {
                            sum += orig[j as usize];
                            cnt += 1.0;
                        }
                    }
                    if cnt > 0.0 {
                        deltas[i] = (sum / cnt) * 0.45;
                    }
                }
            }
        }
        let layer = self.layer_mut(slider_name);
        for (i, d) in deltas.into_iter().enumerate() {
            if d.len_sq() > 1e-7 {
                let e = layer.sculpt.entry(i as u32).or_insert([0.0; 3]);
                e[0] += d.x;
                e[1] += d.y;
                e[2] += d.z;
            }
        }
        self.sync_seam_sculpt(slider_name);
        fixed
    }

    pub fn export_override_entry(&self) -> Option<(String, Value)> {
        let key = self.source_mod_mesh_path.clone()?;
        let n = self.neutral.to_override_json();
        let mut morphs = serde_json::Map::new();
        for (m, l) in &self.morph_edits {
            if let Some(v) = l.to_override_json() {
                morphs.insert(m.clone(), v);
            }
        }
        let dyes: Vec<Value> = self
            .config
            .material_slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.dye_channel > 0 && !s.color_param_name.trim().is_empty())
            .map(|(i, s)| {
                json!({
                    "slot": i,
                    "channel": s.dye_channel,
                    "colorParam": s.color_param_name,
                })
            })
            .collect();
        if n.is_none() && morphs.is_empty() && dyes.is_empty() {
            return None;
        }
        let mut obj = serde_json::Map::new();
        if let Some(nv) = n { obj.insert("neutral".into(), nv); }
        if !morphs.is_empty() { obj.insert("morphs".into(), Value::Object(morphs)); }
        if !dyes.is_empty() { obj.insert("dyes".into(), Value::Array(dyes)); }
        Some((key, Value::Object(obj)))
    }
}

/// Result row from sweeping a JBM body slider for skin poke-through across the armor.
#[derive(Clone, Debug)]
pub struct SliderSweepEntry {
    pub slider: String,
    pub weight: f32,
    pub clipping_verts: usize,
    pub clipping_pct: f32,
    pub max_penetration_cm: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SculptMode {
    Orbit,
    MoveGizmo,
    RotateGizmo,
    ScaleGizmo,
    Push,
    Grab,
    Stretch,
    Smooth,
    SkinClean,
    SkinPush,
    Shrink,
    FormShape,
    RestoreDetails,
    SelectFaces,
    Mask,
    Cage,
}

#[inline]
fn interp_body_normal(body: &Mesh3D, tri_idx: usize, bary: [f32; 3]) -> Vec3 {
    let ia = body.indices[tri_idx * 3] as usize;
    let ib = body.indices[tri_idx * 3 + 1] as usize;
    let ic = body.indices[tri_idx * 3 + 2] as usize;
    (body.working_norm[ia] * bary[0]
        + body.working_norm[ib] * bary[1]
        + body.working_norm[ic] * bary[2])
        .normalize_or_zero()
}

/// Hard skin-stop barrier: if `p` penetrates inside or closer than `clearance_cm` to `body`,
/// returns the clamped position sitting exactly at `body_skin + bn * clearance_cm`.
/// Returns `None` if `p` is already safely outside the skin.
pub fn clamp_point_outside_body(p: Vec3, body: &Mesh3D, clearance_cm: f32) -> Option<Vec3> {
    let body_bvh = body.bvh.as_ref()?;
    let hit = body_bvh.nearest_surface(&body.working_pos, &body.indices, p)?;
    if hit.dist_sq > (clearance_cm + 18.0).powi(2) {
        return None;
    }
    let bn = interp_body_normal(body, hit.tri_idx, hit.bary);
    if bn.len_sq() < 0.25 {
        return None;
    }
    let signed = (p - hit.point).dot(bn);
    if signed < clearance_cm && signed > -18.0 {
        Some(hit.point + bn * clearance_cm)
    } else {
        None
    }
}

#[inline]
pub fn brush_falloff(dist: f32, radius: f32) -> f32 {
    if dist >= radius { return 0.0; }
    let t = 1.0 - dist / radius;
    t * t * (3.0 - 2.0 * t)
}

/// Exact M429/M438 spatial region isolation & radial thickness boosts for dropped GLB/FBX meshes
/// (matches Reader/MorphRules.cs when no skeleton bone weights exist yet on an arbitrary mesh).
fn apply_m429_rules_spatial(name: &str, sex: char, p: Vec3, delta: &mut Vec3) {
    let ax = p.x.abs();
    // Smooth torso vs arm mask in Dragonwilds A-pose (shoulders at |X|~16..22, arms extend to |X|~70)
    let arm_w = ((ax - 17.5) / 6.0).clamp(0.0, 1.0);
    let torso_w = 1.0 - arm_w;
    let is_male_breast = sex == 'M' && is_male_breast_morph(name);
    let is_torso_no_arm = is_male_breast || matches!(
        name,
        "JBBB_ChestDay" | "JBBB_RibcageWidth" | "JBBB_RibcageDepth" | "JBBB_UpperBackThickness"
            | "JBM_S_FlatChestLeft" | "JBM_S_FlatChestRight"
            | "JBM_S_MaleBreastsLeft" | "JBM_S_MaleBreastsRight"
            | "JBM_S_NoBstVol_L" | "JBM_S_NoBstVol_R"
            | "JBM_S_NoBstWid_L" | "JBM_S_NoBstWid_R"
            | "JBM_S_NoBstProj_L" | "JBM_S_NoBstProj_R"
            | "JBM_S_NoBstLift_L" | "JBM_S_NoBstLift_R"
            | "JBM_S_NoBstSpc_L" | "JBM_S_NoBstSpc_R"
            | "JBM_S_NoBstFull_L" | "JBM_S_NoBstFull_R"
    );
    let is_arm_no_torso = matches!(
        name,
        "JBBB_Biceps" | "JBBB_Triceps" | "JBBB_ForearmThickness" | "JBBB_WristThickness"
            | "JBBB_PalmWidth" | "JBBB_PalmThickness" | "JBBB_FingerThickness"
    );
    let mask = if is_torso_no_arm {
        torso_w
    } else if is_arm_no_torso {
        arm_w
    } else if name == "JBBB_DeltGains" {
        ((ax - 11.0) / 8.0).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let boost = match name {
        "JBBB_FingerThickness" => 3.5,
        "JBBB_AnkleWidth" => 2.6,
        "JBBB_KneeWidth" => 2.2,
        "JBBB_PalmThickness" => 2.0,
        "JBBB_PalmWidth" => 1.8,
        "JBBB_ForefootWidth" => 1.6,
        "JBBB_ShoulderSpan" => 2.0,
        "JBBB_Triceps" if sex == 'F' => 1.75,
        _ => 1.0,
    };
    *delta = *delta * (mask * boost);
}

struct M465Spec {
    sex: char,
    sigma: f32,
    max_dist: f32,
    k_max: usize,
    z_lo: f32,
    z_hi: f32,
    x_hi: f32,
    y_lo: f32,
    anc_z_lo: f32,
    anc_z_hi: f32,
    anc_x_hi: f32,
    anc_y_lo: f32,
    drop_sq: f32,
}

const M478_DROP_SQ: f32 = 0.012 * 0.012;

fn is_male_breast_morph(name: &str) -> bool {
    matches!(
        name,
        "JBM_F_BreastVolume" | "JBM_F_BreastWidth" | "JBM_F_BreastProjection"
            | "JBM_F_BreastLift" | "JBM_F_BreastSpacing" | "JBM_F_BreastFullness"
            | "JBBB_BreastFacingAngle" | "JBBB_BreastVolumeBalance" | "JBBB_BreastLiftBalance"
    )
}

fn is_cancel_morph(name: &str) -> bool {
    matches!(
        name,
        "JBM_S_NoBstVol_L" | "JBM_S_NoBstVol_R"
            | "JBM_S_NoBstWid_L" | "JBM_S_NoBstWid_R"
            | "JBM_S_NoBstProj_L" | "JBM_S_NoBstProj_R"
            | "JBM_S_NoBstLift_L" | "JBM_S_NoBstLift_R"
            | "JBM_S_NoBstSpc_L" | "JBM_S_NoBstSpc_R"
            | "JBM_S_NoBstFull_L" | "JBM_S_NoBstFull_R"
    )
}

const V4B_KNOTS: &[(f32, f32)] = &[
    (122.0, 10.15), (125.0, 9.85), (128.5, 9.25), (132.5, 8.65), (136.5, 8.15),
    (140.5,  7.60), (144.0, 6.85), (147.5, 5.70), (150.5, 4.45), (152.5, 3.10),
];
const V4B_WKNOTS: &[(f32, f32)] = &[
    (122.0, 12.4), (127.0, 12.7), (132.0, 13.0), (137.5, 13.4),
    (142.5, 13.8), (146.5, 13.7), (150.0, 13.4), (152.5, 13.0),
];

fn smoothstep_f32(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn interp_table(tbl: &[(f32, f32)], z: f32) -> f32 {
    if z <= tbl[0].0 { return tbl[0].1; }
    let last = tbl[tbl.len() - 1];
    if z >= last.0 { return last.1; }
    for w in tbl.windows(2) {
        if w[0].0 <= z && z <= w[1].0 {
            let t = (z - w[0].0) / (w[1].0 - w[0].0);
            return w[0].1 + t * (w[1].1 - w[0].1);
        }
    }
    last.1
}

fn side_w_m478(x: f32, is_pos_x: bool) -> f32 {
    let s = smoothstep_f32(-1.8, 1.8, x);
    if is_pos_x { s } else { 1.0 - s }
}

fn v4b_armor_region_weight(x: f32, y: f32, z: f32) -> f32 {
    let ax = x.abs();
    if z < 122.0 || z > 151.5 || y < 0.0 || ax > 17.5 { return 0.0; }
    if ax > 15.0 && z < 143.0 { return 0.0; }
    let wz_lo = smoothstep_f32(122.0, 126.5, z);
    let wz_hi = 1.0 - smoothstep_f32(147.0, 151.5, z);
    let wy = smoothstep_f32(0.0, 2.2, y);
    let wx = 1.0 - smoothstep_f32(12.2, 16.8, ax);
    wz_lo * wz_hi * wy * wx
}

fn v4b_flat_y_ceiling(x: f32, z: f32, cloth_margin: f32) -> f32 {
    let yc = interp_table(V4B_KNOTS, z) + cloth_margin;
    let xr = interp_table(V4B_WKNOTS, z) + cloth_margin * 0.85;
    let u = (x.abs() / xr.max(1.0)).min(1.0);
    yc * (1.0 - u * u * u).max(0.0).powf(0.46)
}

fn v4b_measure_cloth_margin(pts: &[Vec3]) -> f32 {
    let mut ys: Vec<f32> = pts.iter()
        .filter(|p| p.z >= 120.5 && p.z <= 124.5 && p.x.abs() <= 8.5 && p.y > 4.0)
        .map(|p| p.y)
        .collect();
    if ys.len() < 4 { return 1.05; }
    ys.sort_by(|a, b| a.total_cmp(b));
    let med = ys[(ys.len() as f32 * 0.65) as usize];
    (med - 10.10).clamp(0.95, 2.80)
}

fn m480_measure_male_cloth_margin(pts: &[Vec3]) -> f32 {
    let mut ys: Vec<f32> = pts.iter()
        .filter(|p| p.z >= 120.5 && p.z <= 125.0 && p.x.abs() <= 9.0 && p.y > 4.0)
        .map(|p| p.y)
        .collect();
    if ys.len() < 4 { return 1.05; }
    ys.sort_by(|a, b| a.total_cmp(b));
    let med = ys[(ys.len() as f32 * 0.65) as usize];
    (med - 11.40).clamp(0.95, 2.60)
}

fn m480_measure_fem_pelvis_margin(pts: &[Vec3]) -> f32 {
    let mut ys: Vec<f32> = pts.iter()
        .filter(|p| p.z >= 96.0 && p.z <= 102.0 && p.x.abs() <= 6.5 && p.y > 2.0)
        .map(|p| p.y)
        .collect();
    if ys.len() < 4 { return 0.95; }
    ys.sort_by(|a, b| a.total_cmp(b));
    let med = ys[(ys.len() as f32 * 0.65) as usize];
    (med - 6.80).clamp(0.90, 2.40)
}

fn max_surface_y_xz(pts: &[Vec3], qx: f32, qz: f32, radius: f32) -> f32 {
    let mut best = -999.0f32;
    let r2 = radius * radius;
    for &bp in pts {
        let dx = qx - bp.x;
        let dz = qz - bp.z;
        if dx * dx + dz * dz <= r2 && bp.y > best {
            best = bp.y;
        }
    }
    best
}

fn m465_spec(name: &str, sex: char) -> Option<M465Spec> {
    match (sex, name) {
        ('F', "JBM_S_FlatChestLeft" | "JBM_S_FlatChestRight") => Some(M465Spec {
            sex: 'F', sigma: 2.0, max_dist: 11.5, k_max: 10,
            z_lo: 120.5, z_hi: 153.5, x_hi: 19.5, y_lo: -0.5,
            anc_z_lo: 121.0, anc_z_hi: 152.5, anc_x_hi: 17.5, anc_y_lo: -0.5,
            drop_sq: M478_DROP_SQ,
        }),
        ('F', "JBM_S_FemaleGroin" | "GB_Bulge") => Some(M465Spec {
            sex: 'F', sigma: 2.5, max_dist: 14.0, k_max: 10,
            z_lo: 74.0, z_hi: 108.0, x_hi: 16.0, y_lo: -3.0,
            anc_z_lo: 76.0, anc_z_hi: 106.0, anc_x_hi: 15.0, anc_y_lo: -2.0,
            drop_sq: M478_DROP_SQ,
        }),
        ('F', n) if is_cancel_morph(n) => Some(M465Spec {
            sex: 'F', sigma: 2.2, max_dist: 11.0, k_max: 10,
            z_lo: 122.0, z_hi: 152.5, x_hi: 19.0, y_lo: -0.5,
            anc_z_lo: 124.0, anc_z_hi: 151.0, anc_x_hi: 17.5, anc_y_lo: 0.0,
            drop_sq: M478_DROP_SQ,
        }),
        ('M', "JBM_S_MaleBreastsLeft" | "JBM_S_MaleBreastsRight") => Some(M465Spec {
            sex: 'M', sigma: 2.4, max_dist: 12.0, k_max: 10,
            z_lo: 119.5, z_hi: 154.5, x_hi: 19.5, y_lo: -0.5,
            anc_z_lo: 120.0, anc_z_hi: 154.0, anc_x_hi: 18.0, anc_y_lo: 0.0,
            drop_sq: M478_DROP_SQ,
        }),
        ('M', n) if is_male_breast_morph(n) || is_cancel_morph(n) => Some(M465Spec {
            sex: 'M', sigma: 2.4, max_dist: 12.0, k_max: 10,
            z_lo: 119.5, z_hi: 154.5, x_hi: 19.5, y_lo: -0.5,
            anc_z_lo: 120.0, anc_z_hi: 154.0, anc_x_hi: 18.0, anc_y_lo: 0.0,
            drop_sq: M478_DROP_SQ,
        }),
        ('M', "JBM_S_MaleFlatGroin") => Some(M465Spec {
            sex: 'M', sigma: 2.6, max_dist: 15.0, k_max: 10,
            z_lo: 74.0, z_hi: 108.0, x_hi: 16.0, y_lo: -3.0,
            anc_z_lo: 76.0, anc_z_hi: 106.0, anc_x_hi: 15.0, anc_y_lo: -2.0,
            drop_sq: M478_DROP_SQ,
        }),
        _ => None,
    }
}

fn is_m465_morph(name: &str, sex: char) -> bool {
    m465_spec(name, sex).is_some()
}

/// Exact M465/M470/M478/M480 Gaussian KNN transfer + M478 FlatChest V4b / M480 MaleBreasts / M480 Female GB_Bulge
/// zero-bleed clearance floors + bbox isolation + linear distance taper + graceful all-zero pruning
/// (matches Reader/MorphRules.cs & BakeM480All.py).
fn transfer_m465_knn(
    name: &str,
    sex: char,
    ref_pos: &[Vec3],
    ref_deltas: &[Vec3],
    paired_deltas: Option<&[Vec3]>,
    target_pts: &[Vec3],
) -> Option<SparseMorph> {
    const TAPER_START: f32 = 5.5;
    let sp = m465_spec(name, sex)?;
    if sp.sex != sex || ref_pos.len() != ref_deltas.len() || target_pts.is_empty() {
        return None;
    }

    let is_flat_chest = sex == 'F' && matches!(name, "JBM_S_FlatChestLeft" | "JBM_S_FlatChestRight");
    let is_left_side = name == "JBM_S_FlatChestLeft";
    let is_male_breasts = sex == 'M' && matches!(name, "JBM_S_MaleBreastsLeft" | "JBM_S_MaleBreastsRight");
    let is_male_left = name == "JBM_S_MaleBreastsLeft";
    let is_fem_groin = sex == 'F' && name == "JBM_S_FemaleGroin";
    let is_fem_bulge = sex == 'F' && name == "GB_Bulge";
    let use_pair_anc = is_male_breasts || is_fem_bulge;
    let src_deltas: &[Vec3] = if is_flat_chest {
        paired_deltas.unwrap_or(ref_deltas)
    } else {
        ref_deltas
    };

    // Deduplicate coincident render-mesh seam vertices so k_max=10 matches 5,110-vert body topology 1:1.
    let mut dedup: HashMap<(i32, i32, i32), (Vec3, Vec3, Vec3, u32)> = HashMap::new();
    let mut bare_v4_chest: Vec<Vec3> = Vec::new();
    let mut bare_male_chest: Vec<Vec3> = Vec::new();
    let mut bare_f_groin: Vec<Vec3> = Vec::new();
    let mut bare_f_bulge: Vec<Vec3> = Vec::new();
    for i in 0..ref_pos.len() {
        let p = ref_pos[i];
        let d = src_deltas[i];
        let pair_v = if !is_flat_chest {
            paired_deltas.and_then(|arr| arr.get(i).copied()).unwrap_or(Vec3::ZERO)
        } else {
            Vec3::ZERO
        };
        if is_flat_chest {
            let q = p + d;
            if q.y > 0.0 && (120.0..=154.0).contains(&q.z) && q.x.abs() <= 18.0 {
                bare_v4_chest.push(q);
            }
        } else if is_male_breasts {
            let q = p + d + pair_v;
            if q.y > 1.0 && (121.0..=154.0).contains(&q.z) && q.x.abs() <= 18.0 {
                bare_male_chest.push(q);
            }
        } else if is_fem_groin || is_fem_bulge {
            if p.y > 0.0 && (78.0..=104.0).contains(&p.z) && p.x.abs() <= 12.0 {
                let fg = if is_fem_groin { d } else { pair_v };
                bare_f_groin.push(p + fg);
                if is_fem_bulge {
                    bare_f_bulge.push(p + fg + d);
                }
            }
        }
        if p.y <= sp.anc_y_lo || p.z < sp.anc_z_lo || p.z > sp.anc_z_hi || p.x.abs() > sp.anc_x_hi {
            continue;
        }
        let key = ((p.x * 100.0).round() as i32, (p.y * 100.0).round() as i32, (p.z * 100.0).round() as i32);
        let e = dedup.entry(key).or_insert((Vec3::ZERO, Vec3::ZERO, Vec3::ZERO, 0));
        e.0 += p;
        e.1 += d;
        e.2 += pair_v;
        e.3 += 1;
    }
    if dedup.is_empty() {
        return None;
    }
    let mut anc_pos = Vec::with_capacity(dedup.len());
    let mut anc_del = Vec::with_capacity(dedup.len());
    let mut anc_pair = if use_pair_anc { Vec::with_capacity(dedup.len()) } else { Vec::new() };
    let mut any_active = false;
    for (p_sum, d_sum, pair_sum, cnt) in dedup.into_values() {
        let inv = 1.0 / (cnt as f32);
        let d = d_sum * inv;
        if d.len_sq() > sp.drop_sq {
            any_active = true;
        }
        anc_pos.push(p_sum * inv);
        anc_del.push(d);
        if use_pair_anc {
            anc_pair.push(pair_sum * inv);
        }
    }
    if !any_active {
        return None;
    }

    let min_clear = if is_flat_chest { v4b_measure_cloth_margin(target_pts).max(0.95) } else { 0.0 };
    let male_margin = if is_male_breasts { m480_measure_male_cloth_margin(target_pts) } else { 0.0 };
    let fem_pelvis_margin = if is_fem_groin || is_fem_bulge { m480_measure_fem_pelvis_margin(target_pts) } else { 0.0 };
    let md2 = sp.max_dist * sp.max_dist;
    let inv_2s2 = 1.0 / (2.0 * sp.sigma * sp.sigma);
    let taper_denom = (sp.max_dist - TAPER_START).max(1e-4);
    let mut out_idx = Vec::new();
    let mut out_del = Vec::new();
    let mut best_d2 = [0.0f32; 10];
    let mut best_idx = [0usize; 10];

    for (vi, &tp) in target_pts.iter().enumerate() {
        if tp.y < sp.y_lo || tp.z < sp.z_lo || tp.z > sp.z_hi || tp.x.abs() > sp.x_hi {
            continue;
        }
        let mut found = 0usize;
        let mut worst_d2 = md2;
        let mut worst_slot = 0usize;
        for (ai, &ap) in anc_pos.iter().enumerate() {
            let d2 = (tp - ap).len_sq();
            if d2 > md2 {
                continue;
            }
            if found < sp.k_max {
                best_d2[found] = d2;
                best_idx[found] = ai;
                found += 1;
                if found == sp.k_max {
                    worst_d2 = best_d2[0];
                    worst_slot = 0;
                    for j in 1..sp.k_max {
                        if best_d2[j] > worst_d2 {
                            worst_d2 = best_d2[j];
                            worst_slot = j;
                        }
                    }
                }
            } else if d2 < worst_d2 {
                best_d2[worst_slot] = d2;
                best_idx[worst_slot] = ai;
                worst_d2 = best_d2[0];
                worst_slot = 0;
                for j in 1..sp.k_max {
                    if best_d2[j] > worst_d2 {
                        worst_d2 = best_d2[j];
                        worst_slot = j;
                    }
                }
            }
        }
        if found == 0 {
            continue;
        }
        let min_d = best_d2[..found].iter().copied().fold(f32::MAX, f32::min).sqrt();
        let taper = if min_d <= TAPER_START {
            1.0
        } else {
            (1.0 - (min_d - TAPER_START) / taper_denom).max(0.0)
        };
        if taper <= 0.0 {
            continue;
        }
        let mut wsum = 0.0f64;
        let (mut vx, mut vy, mut vz) = (0.0f64, 0.0f64, 0.0f64);
        let (mut px, mut py, mut pz) = (0.0f64, 0.0f64, 0.0f64);
        for j in 0..found {
            let w = (-best_d2[j] * inv_2s2).exp() as f64;
            wsum += w;
            let bi = best_idx[j];
            let d = anc_del[bi];
            vx += w * d.x as f64;
            vy += w * d.y as f64;
            vz += w * d.z as f64;
            if use_pair_anc {
                let pd = anc_pair[bi];
                px += w * pd.x as f64;
                py += w * pd.y as f64;
                pz += w * pd.z as f64;
            }
        }
        if wsum <= 1e-8 {
            continue;
        }
        let s = (taper as f64) / wsum;
        let (mut bx, mut by, mut bz) = ((vx * s) as f32, (vy * s) as f32, (vz * s) as f32);

        if is_flat_chest {
            let aw = v4b_armor_region_weight(tp.x, tp.y, tp.z);
            if aw > 0.02 {
                let (mut qx, mut qy, qz) = (tp.x + bx, tp.y + by, tp.z + bz);
                let sb_z = smoothstep_f32(128.0, 133.5, tp.z) * (1.0 - smoothstep_f32(143.5, 147.5, tp.z));
                let sb_x = smoothstep_f32(8.0, 11.5, tp.x.abs()) * (1.0 - smoothstep_f32(15.2, 17.2, tp.x.abs()));
                if sb_z * sb_x > 0.01 {
                    let sign = if tp.x >= 0.0 { 1.0 } else { -1.0 };
                    qx = (qx.abs() - 0.85 * sb_z * sb_x * aw) * sign;
                }
                let y_ceil = v4b_flat_y_ceiling(qx, qz, min_clear);
                if qy > y_ceil {
                    qy += (aw * 1.35).min(1.0) * (y_ceil - qy);
                }
                // Hard post-V4 bare-body clearance floor (>= +0.95cm zero-bleed guarantee!)
                let bare_y = max_surface_y_xz(&bare_v4_chest, qx, qz, 2.6);
                if bare_y > 0.0 && tp.y > bare_y {
                    let y_floor = bare_y + min_clear;
                    if qy < y_floor {
                        qy = y_floor;
                    }
                }
                bx = qx - tp.x;
                by = qy - tp.y;
                bz = qz - tp.z;
            }
            let sw = side_w_m478(tp.x, is_left_side);
            bx *= sw;
            by *= sw;
            bz *= sw;
        } else if is_male_breasts && !bare_male_chest.is_empty()
            && tp.y > 4.0 && (126.0..=149.0).contains(&tp.z) && tp.x.abs() <= 15.0
        {
            let (ox, oy, oz) = ((px * s) as f32, (py * s) as f32, (pz * s) as f32);
            let sum_y = by + oy;
            if sum_y > 0.25 {
                let bare_y = max_surface_y_xz(&bare_male_chest, tp.x + bx + ox, tp.z + bz + oz, 2.5);
                if bare_y > -900.0 {
                    let floor_y = bare_y + male_margin;
                    if tp.y + sum_y < floor_y {
                        let boost = floor_y - (tp.y + sum_y);
                        let wl = smoothstep_f32(-1.6, 1.6, tp.x);
                        by += boost * if is_male_left { wl } else { 1.0 - wl };
                    }
                }
            }
        } else if (is_fem_groin || is_fem_bulge)
            && tp.y > 1.5 && (80.0..=101.0).contains(&tp.z) && tp.x.abs() <= 10.0
        {
            if is_fem_groin && by > 0.15 && !bare_f_groin.is_empty() {
                let by_g = max_surface_y_xz(&bare_f_groin, tp.x + bx, tp.z + bz, 2.2);
                if by_g > -900.0 && tp.y + by < by_g + fem_pelvis_margin {
                    by = (by_g + fem_pelvis_margin) - tp.y;
                }
            } else if is_fem_bulge && by > 0.15 && !bare_f_bulge.is_empty() {
                let (dgx, mut dgy, dgz) = ((px * s) as f32, (py * s) as f32, (pz * s) as f32);
                if dgy > 0.15 && !bare_f_groin.is_empty() {
                    let by_g = max_surface_y_xz(&bare_f_groin, tp.x + dgx, tp.z + dgz, 2.2);
                    if by_g > -900.0 && tp.y + dgy < by_g + fem_pelvis_margin {
                        dgy = (by_g + fem_pelvis_margin) - tp.y;
                    }
                }
                let by_b = max_surface_y_xz(&bare_f_bulge, tp.x + dgx + bx, tp.z + dgz + bz, 2.2);
                if by_b > -900.0 && tp.y + dgy + by < by_b + fem_pelvis_margin {
                    by = (by_b + fem_pelvis_margin) - (tp.y + dgy);
                }
            }
        }

        let mut out_v = Vec3::new(bx, by, bz);
        apply_m429_rules_spatial(name, sex, tp, &mut out_v);
        if out_v.len_sq() > sp.drop_sq {
            out_idx.push(vi as u32);
            out_del.push(out_v.to_array());
        }
    }

    if out_idx.is_empty() {
        None
    } else {
        Some(SparseMorph {
            name: name.to_string(),
            indices: out_idx,
            deltas: out_del,
        })
    }
}

/// Parse binary `JBM3` v1 mesh packs exported by `JbmArmour.exe --preview-bodies / --preview-armor`.
pub fn parse_jbm3(bytes: &[u8]) -> Result<Vec<Mesh3D>, String> {
    if bytes.len() < 12 || &bytes[0..4] != b"JBM3" {
        return Err("Invalid JBM3 binary header.".into());
    }
    let mut off = 4usize;
    let read_u32 = |o: &mut usize| -> Result<u32, String> {
        if *o + 4 > bytes.len() { return Err("Truncated JBM3 stream.".into()); }
        let v = u32::from_le_bytes(bytes[*o..*o + 4].try_into().unwrap());
        *o += 4;
        Ok(v)
    };
    let read_i32 = |o: &mut usize| -> Result<i32, String> {
        Ok(read_u32(o)? as i32)
    };
    let read_f32 = |o: &mut usize| -> Result<f32, String> {
        Ok(f32::from_bits(read_u32(o)?))
    };
    let read_str = |o: &mut usize| -> Result<String, String> {
        if *o + 2 > bytes.len() { return Err("Truncated JBM3 string.".into()); }
        let len = u16::from_le_bytes(bytes[*o..*o + 2].try_into().unwrap()) as usize;
        *o += 2;
        if *o + len > bytes.len() { return Err("Truncated JBM3 string body.".into()); }
        let s = String::from_utf8_lossy(&bytes[*o..*o + len]).into_owned();
        *o += len;
        *o = (*o + 3) & !3;
        Ok(s)
    };
    let ver = read_u32(&mut off)?;
    if ver != 1 {
        return Err(format!("Unsupported JBM3 version {ver}."));
    }
    let mesh_count = read_u32(&mut off)? as usize;
    let mut out = Vec::with_capacity(mesh_count);
    for _ in 0..mesh_count {
        let name = read_str(&mut off)?;
        let nv = read_u32(&mut off)? as usize;
        let nt = read_u32(&mut off)? as usize;
        if off + nv * 32 + nt * 12 > bytes.len() {
            return Err("Truncated JBM3 vertex/index buffer.".into());
        }
        let mut pos = Vec::with_capacity(nv);
        for _ in 0..nv { pos.push(Vec3::new(read_f32(&mut off)?, read_f32(&mut off)?, read_f32(&mut off)?)); }
        let mut norm = Vec::with_capacity(nv);
        for _ in 0..nv { norm.push(Vec3::new(read_f32(&mut off)?, read_f32(&mut off)?, read_f32(&mut off)?)); }
        let mut uvs = Vec::with_capacity(nv);
        for _ in 0..nv { uvs.push(Vec2::new(read_f32(&mut off)?, read_f32(&mut off)?)); }
        let mut indices = Vec::with_capacity(nt * 3);
        for _ in 0..(nt * 3) { indices.push(read_u32(&mut off)?); }
        let sec_count = read_u32(&mut off)? as usize;
        let mut tri_materials = vec![0u32; nt];
        let mut keep_tris = HashSet::new();
        for _ in 0..sec_count {
            let base_idx = read_u32(&mut off)? as usize;
            let num_idx = read_u32(&mut off)? as usize;
            let mat_idx = read_i32(&mut off)?.max(0) as u32;
            let t0 = base_idx / 3;
            let t1 = ((base_idx + num_idx) / 3).min(nt);
            for t in t0..t1 {
                tri_materials[t] = mat_idx;
                keep_tris.insert(t);
            }
        }
        let mat_count = read_u32(&mut off)? as usize;
        let mut materials = Vec::with_capacity(mat_count);
        for _ in 0..mat_count {
            let mname = read_str(&mut off)?;
            let bc = [read_f32(&mut off)?, read_f32(&mut off)?, read_f32(&mut off)?, read_f32(&mut off)?];
            let tfmt = read_u32(&mut off)?;
            let tw = read_u32(&mut off)?;
            let th = read_u32(&mut off)?;
            let tlen = read_u32(&mut off)? as usize;
            let mut texture = None;
            if tlen > 0 {
                if off + tlen > bytes.len() { return Err("Truncated JBM3 texture.".into()); }
                if tfmt == 1 && tlen == (tw * th * 4) as usize {
                    texture = Some(Arc::new(TextureData { width: tw, height: th, rgba: bytes[off..off + tlen].to_vec() }));
                }
                off += tlen;
                off = (off + 3) & !3;
            }
            materials.push(MaterialData { name: mname, base_color: bc, texture });
        }
        let morph_count = read_u32(&mut off)? as usize;
        let mut morphs = Vec::with_capacity(morph_count);
        for _ in 0..morph_count {
            let mname = read_str(&mut off)?;
            let ac = read_u32(&mut off)? as usize;
            if off + ac * 10 > bytes.len() { return Err("Truncated JBM3 morph.".into()); }
            let mut mi = Vec::with_capacity(ac);
            for _ in 0..ac { mi.push(read_u32(&mut off)?); }
            let mut md = Vec::with_capacity(ac);
            for _ in 0..ac {
                let dx = i16::from_le_bytes(bytes[off..off + 2].try_into().unwrap()) as f32 * JBM3_MORPH_SCALE;
                let dy = i16::from_le_bytes(bytes[off + 2..off + 4].try_into().unwrap()) as f32 * JBM3_MORPH_SCALE;
                let dz = i16::from_le_bytes(bytes[off + 4..off + 6].try_into().unwrap()) as f32 * JBM3_MORPH_SCALE;
                off += 6;
                md.push([dx, dy, dz]);
            }
            off = (off + 3) & !3;
            morphs.push(SparseMorph { name: mname, indices: mi, deltas: md });
        }
        let mut mesh = Mesh3D::new(name, pos, norm, uvs, indices, tri_materials, materials, morphs);
        if sec_count > 0 && keep_tris.len() < nt {
            for t in 0..nt {
                if !keep_tris.contains(&t) {
                    mesh.deleted_tris[t] = true;
                }
            }
            mesh.rebuild_bvh();
        }
        out.push(mesh);
    }
    Ok(out)
}

/// Symmetric 4×4 Garland-Heckbert Quadric Error Matrix stored as 10 upper-triangular `f64`s.
#[derive(Clone, Copy, Default)]
struct SymQuadric([f64; 10]);

impl SymQuadric {
    fn add_plane(&mut self, n: Vec3, p0: Vec3, weight: f64) {
        let a = n.x as f64;
        let b = n.y as f64;
        let c = n.z as f64;
        let d = -(a * p0.x as f64 + b * p0.y as f64 + c * p0.z as f64);
        self.0[0] += weight * a * a;
        self.0[1] += weight * a * b;
        self.0[2] += weight * a * c;
        self.0[3] += weight * a * d;
        self.0[4] += weight * b * b;
        self.0[5] += weight * b * c;
        self.0[6] += weight * b * d;
        self.0[7] += weight * c * c;
        self.0[8] += weight * c * d;
        self.0[9] += weight * d * d;
    }

    fn add(&self, o: &Self) -> Self {
        let mut r = [0.0f64; 10];
        for i in 0..10 {
            r[i] = self.0[i] + o.0[i];
        }
        Self(r)
    }

    fn eval(&self, p: Vec3) -> f64 {
        let x = p.x as f64;
        let y = p.y as f64;
        let z = p.z as f64;
        let q = &self.0;
        let v = q[0] * x * x
            + 2.0 * q[1] * x * y
            + 2.0 * q[2] * x * z
            + 2.0 * q[3] * x
            + q[4] * y * y
            + 2.0 * q[5] * y * z
            + 2.0 * q[6] * y
            + q[7] * z * z
            + 2.0 * q[8] * z
            + q[9];
        v.max(0.0)
    }

    fn optimal_point(&self, pu: Vec3, pv: Vec3, pin_u: bool, pin_v: bool) -> (Vec3, f64) {
        if pin_u && !pin_v {
            return (pu, self.eval(pu));
        }
        if pin_v && !pin_u {
            return (pv, self.eval(pv));
        }
        let q = &self.0;
        let (a00, a01, a02) = (q[0], q[1], q[2]);
        let (a11, a12, a22) = (q[4], q[5], q[7]);
        let det = a00 * (a11 * a22 - a12 * a12)
            - a01 * (a01 * a22 - a12 * a02)
            + a02 * (a01 * a12 - a11 * a02);
        let mid = (pu + pv) * 0.5;
        let edge_len = (pv - pu).len().max(1e-4);

        if det.abs() > 1e-10 {
            let inv = 1.0 / det;
            let c00 = (a11 * a22 - a12 * a12) * inv;
            let c01 = (a02 * a12 - a01 * a22) * inv;
            let c02 = (a01 * a12 - a02 * a11) * inv;
            let c11 = (a00 * a22 - a02 * a02) * inv;
            let c12 = (a01 * a02 - a00 * a12) * inv;
            let c22 = (a00 * a11 - a01 * a01) * inv;
            let (b0, b1, b2) = (-q[3], -q[6], -q[8]);
            let px = (c00 * b0 + c01 * b1 + c02 * b2) as f32;
            let py = (c01 * b0 + c11 * b1 + c12 * b2) as f32;
            let pz = (c02 * b0 + c12 * b1 + c22 * b2) as f32;
            if px.is_finite() && py.is_finite() && pz.is_finite() {
                let p = Vec3::new(px, py, pz);
                if (p - mid).len() <= edge_len * 1.25 {
                    return (p, self.eval(p));
                }
            }
        }
        let cu = self.eval(pu);
        let cv = self.eval(pv);
        let cm = self.eval(mid);
        if cm <= cu && cm <= cv {
            (mid, cm)
        } else if cu <= cv {
            (pu, cu)
        } else {
            (pv, cv)
        }
    }
}

#[derive(Clone, Copy)]
struct QemEdgeCand {
    cost: f64,
    u: u32,
    v: u32,
    ver_u: u32,
    ver_v: u32,
    target: Vec3,
}

impl PartialEq for QemEdgeCand {
    fn eq(&self, other: &Self) -> bool {
        self.cost.to_bits() == other.cost.to_bits() && self.u == other.u && self.v == other.v
    }
}
impl Eq for QemEdgeCand {}
impl PartialOrd for QemEdgeCand {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for QemEdgeCand {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap: smaller cost has HIGHER priority
        other
            .cost
            .partial_cmp(&self.cost)
            .unwrap_or(Ordering::Equal)
            .then_with(|| self.u.cmp(&other.u))
            .then_with(|| self.v.cmp(&other.v))
    }
}

/// Garland-Heckbert Quadric Error Metrics edge-collapse decimation.
/// Preserves thin double-walled shells (never collapses front/back walls together), UV seams,
/// open cuffs/hems, and dye material slots while avoiding Swiss-cheese holes or flipped normals.
fn qem_decimate_mesh(
    in_pos: &[Vec3],
    in_uv: &[Vec2],
    in_idx: &[u32],
    in_tmat: &[u32],
    target_tris: usize,
) -> (Vec<Vec3>, Vec<Vec2>, Vec<u32>, Vec<u32>) {
    let nv = in_pos.len();
    let nt = in_idx.len() / 3;
    if nt <= target_tris || nv < 4 {
        return (in_pos.to_vec(), in_uv.to_vec(), in_idx.to_vec(), in_tmat.to_vec());
    }

    let mut pos = in_pos.to_vec();
    let mut uv = in_uv.to_vec();
    let mut tris: Vec<[u32; 3]> = (0..nt)
        .map(|t| [in_idx[t * 3], in_idx[t * 3 + 1], in_idx[t * 3 + 2]])
        .collect();
    let mut tri_alive = vec![true; nt];
    let mut live_tris = nt;

    let mut v_tris: Vec<Vec<u32>> = vec![Vec::new(); nv];
    let mut v_mat: Vec<u32> = vec![0; nv];
    let mut v_mat_mixed: Vec<bool> = vec![false; nv];
    let mut v_mat_set: Vec<bool> = vec![false; nv];
    let mut edge_counts: HashMap<(u32, u32), u32> = HashMap::with_capacity(nt * 3 / 2);

    for t in 0..nt {
        let [a, b, c] = tris[t];
        if a == b || b == c || c == a {
            tri_alive[t] = false;
            live_tris -= 1;
            continue;
        }
        let m = in_tmat.get(t).copied().unwrap_or(0);
        for &v in &[a, b, c] {
            let vi = v as usize;
            v_tris[vi].push(t as u32);
            if !v_mat_set[vi] {
                v_mat[vi] = m;
                v_mat_set[vi] = true;
            } else if v_mat[vi] != m {
                v_mat_mixed[vi] = true;
            }
        }
        for &(p, q) in &[(a, b), (b, c), (c, a)] {
            let key = if p < q { (p, q) } else { (q, p) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }

    // Build per-vertex plane quadrics + strong perpendicular wall planes on boundary/UV-seam edges!
    let mut quadrics = vec![SymQuadric::default(); nv];
    let mut is_boundary = vec![false; nv];
    for t in 0..nt {
        if !tri_alive[t] { continue; }
        let [a, b, c] = tris[t];
        let (pa, pb, pc) = (pos[a as usize], pos[b as usize], pos[c as usize]);
        let cross = (pc - pa).cross(pb - pa);
        let area2 = cross.len();
        if area2 < 1e-8 { continue; }
        let n = cross / area2;
        let w = (area2 as f64 * 0.5).max(1e-6);
        quadrics[a as usize].add_plane(n, pa, w);
        quadrics[b as usize].add_plane(n, pb, w);
        quadrics[c as usize].add_plane(n, pc, w);

        for &(e0, e1) in &[(a, b), (b, c), (c, a)] {
            let key = if e0 < e1 { (e0, e1) } else { (e1, e0) };
            if edge_counts.get(&key).copied().unwrap_or(0) == 1 {
                is_boundary[e0 as usize] = true;
                is_boundary[e1 as usize] = true;
                let ed = pos[e1 as usize] - pos[e0 as usize];
                let bn = n.cross(ed).normalize_or_zero();
                if bn.len_sq() > 0.5 {
                    let bw = (ed.len() as f64).max(0.05) * 18.0;
                    quadrics[e0 as usize].add_plane(bn, pos[e0 as usize], bw);
                    quadrics[e1 as usize].add_plane(bn, pos[e1 as usize], bw);
                }
            }
        }
    }

    let mut vert_alive = vec![true; nv];
    let mut vert_ver = vec![0u32; nv];

    let eval_edge = |u: u32,
                     v: u32,
                     pos: &[Vec3],
                     uv: &[Vec2],
                     quadrics: &[SymQuadric],
                     is_boundary: &[bool],
                     v_mat: &[u32],
                     v_mat_mixed: &[bool],
                     vert_ver: &[u32],
                     boundary_penalty: f64|
     -> Option<QemEdgeCand> {
        let (ui, vi) = (u as usize, v as usize);
        if ui == vi || v_mat[ui] != v_mat[vi] || v_mat_mixed[ui] || v_mat_mixed[vi] {
            return None;
        }
        // Keep UV seam jumps sharp (never smear across disjoint UV islands)
        let du = uv[ui].x - uv[vi].x;
        let dv = uv[ui].y - uv[vi].y;
        if du * du + dv * dv > 0.04 {
            return None;
        }
        let q = quadrics[ui].add(&quadrics[vi]);
        let (bu, bv) = (is_boundary[ui], is_boundary[vi]);
        let (target, mut cost) = q.optimal_point(pos[ui], pos[vi], bu, bv);
        if bu && bv {
            cost *= boundary_penalty;
        } else if bu || bv {
            cost *= 1.5;
        }
        // Tiny edge-length tie-breaker keeps triangles well-shaped on flat regions!
        let elen = (pos[vi] - pos[ui]).len() as f64;
        cost += elen * elen * 1e-6;
        Some(QemEdgeCand {
            cost,
            u,
            v,
            ver_u: vert_ver[ui],
            ver_v: vert_ver[vi],
            target,
        })
    };

    let mut heap: BinaryHeap<QemEdgeCand> = BinaryHeap::with_capacity(edge_counts.len());
    for &(u, v) in edge_counts.keys() {
        if let Some(cand) = eval_edge(u, v, &pos, &uv, &quadrics, &is_boundary, &v_mat, &v_mat_mixed, &vert_ver, 6.0) {
            heap.push(cand);
        }
    }

    let mut collapsed_edges = 0usize;
    let max_iters = nt * 6;
    let mut iters = 0usize;

    // Reusable scratch buffers to keep the hot collapse loop 100% allocation-free!
    let mut seen_tris: Vec<u32> = Vec::with_capacity(32);
    let mut u_nbrs: Vec<u32> = Vec::with_capacity(24);
    let mut v_nbrs: Vec<u32> = Vec::with_capacity(24);
    let mut neighbors: Vec<u32> = Vec::with_capacity(24);

    while live_tris > target_tris && iters < max_iters {
        let Some(cand) = heap.pop() else { break; };
        iters += 1;
        let (ui, vi) = (cand.u as usize, cand.v as usize);
        if !vert_alive[ui] || !vert_alive[vi] || vert_ver[ui] != cand.ver_u || vert_ver[vi] != cand.ver_v {
            continue;
        }

        // Verify topological safety (manifold link condition + normal-flip guard) across incident triangles!
        let mut safe = true;
        let mut shared_tris = 0usize;
        seen_tris.clear();
        u_nbrs.clear();
        v_nbrs.clear();
        for &ti in &v_tris[ui] {
            let t = ti as usize;
            if !tri_alive[t] { continue; }
            let [a, b, c] = tris[t];
            if a == cand.v || b == cand.v || c == cand.v {
                shared_tris += 1;
            }
            for &w in &[a, b, c] {
                if w != cand.u && w != cand.v && !u_nbrs.contains(&w) {
                    u_nbrs.push(w);
                }
            }
        }
        for &ti in &v_tris[vi] {
            let t = ti as usize;
            if !tri_alive[t] { continue; }
            for &w in &tris[t] {
                if w != cand.u && w != cand.v && !v_nbrs.contains(&w) {
                    v_nbrs.push(w);
                }
            }
        }
        // Manifold link condition: number of shared neighbors must equal `shared_tris` (1 on boundary, 2 interior).
        // Prevents pinching thin tubes/fingers or creating non-manifold flaps!
        let common_nbrs = u_nbrs.iter().filter(|w| v_nbrs.contains(w)).count();
        if shared_tris == 0 || shared_tris > 2 || common_nbrs != shared_tris {
            continue;
        }
        // Don't collapse an edge connecting two SEPARATE boundary loops (e.g. top rim to bottom rim across a single strip)
        if shared_tris == 2 && is_boundary[ui] && is_boundary[vi] {
            continue;
        }

        for &ti in v_tris[ui].iter().chain(v_tris[vi].iter()) {
            let t = ti as usize;
            if !tri_alive[t] || seen_tris.contains(&ti) { continue; }
            seen_tris.push(ti);
            let [a, b, c] = tris[t];
            let has_u = a == cand.u || b == cand.u || c == cand.u;
            let has_v = a == cand.v || b == cand.v || c == cand.v;
            if has_u && has_v {
                continue;
            }
            let pa = pos[a as usize];
            let pb = pos[b as usize];
            let pc = pos[c as usize];
            let old_n = (pc - pa).cross(pb - pa);

            let na = if a == cand.u || a == cand.v { cand.target } else { pa };
            let nb = if b == cand.u || b == cand.v { cand.target } else { pb };
            let nc = if c == cand.u || c == cand.v { cand.target } else { pc };
            let new_n = (nc - na).cross(nb - na);
            if old_n.len_sq() > 1e-10 {
                if new_n.len_sq() <= 1e-12 {
                    safe = false;
                    break;
                }
                if old_n.normalize_or_zero().dot(new_n.normalize_or_zero()) < 0.25 {
                    safe = false;
                    break;
                }
            }
        }
        if !safe {
            continue;
        }

        // Commit collapse: merge `v` into `u`!
        let pu = pos[ui];
        let pv = pos[vi];
        let edge_vec = pv - pu;
        let elen2 = edge_vec.len_sq();
        let t_uv = if elen2 > 1e-10 {
            ((cand.target - pu).dot(edge_vec) / elen2).clamp(0.0, 1.0)
        } else {
            0.5
        };
        pos[ui] = cand.target;
        uv[ui] = Vec2::new(
            uv[ui].x + (uv[vi].x - uv[ui].x) * t_uv,
            uv[ui].y + (uv[vi].y - uv[ui].y) * t_uv,
        );
        quadrics[ui] = quadrics[ui].add(&quadrics[vi]);
        is_boundary[ui] = is_boundary[ui] || is_boundary[vi];
        vert_alive[vi] = false;
        vert_ver[ui] = vert_ver[ui].wrapping_add(1);
        vert_ver[vi] = vert_ver[vi].wrapping_add(1);
        collapsed_edges += 1;

        // Reassign v's triangles to u, kill degenerate triangles
        let moved_tris: Vec<u32> = std::mem::take(&mut v_tris[vi]);
        for ti in moved_tris {
            let t = ti as usize;
            if !tri_alive[t] { continue; }
            for slot in &mut tris[t] {
                if *slot == cand.v {
                    *slot = cand.u;
                }
            }
            let [a, b, c] = tris[t];
            if a == b || b == c || c == a {
                tri_alive[t] = false;
                live_tris = live_tris.saturating_sub(1);
            } else {
                v_tris[ui].push(ti);
            }
        }
        // Prune dead triangles from u's list and collect unique living neighbor vertices
        v_tris[ui].retain(|&ti| {
            let t = ti as usize;
            if !tri_alive[t] {
                return false;
            }
            let [a, b, c] = tris[t];
            if a == b || b == c || c == a {
                tri_alive[t] = false;
                live_tris = live_tris.saturating_sub(1);
                return false;
            }
            true
        });
        neighbors.clear();
        for &ti in &v_tris[ui] {
            for &w in &tris[ti as usize] {
                if w != cand.u && vert_alive[w as usize] && !neighbors.contains(&w) {
                    neighbors.push(w);
                }
            }
        }
        for &w in &neighbors {
            if let Some(next) = eval_edge(cand.u, w, &pos, &uv, &quadrics, &is_boundary, &v_mat, &v_mat_mixed, &vert_ver, 6.0) {
                heap.push(next);
            }
        }
    }

    if collapsed_edges == 0 {
        return (in_pos.to_vec(), in_uv.to_vec(), in_idx.to_vec(), in_tmat.to_vec());
    }

    // Compact surviving vertices & triangles
    let mut remap = vec![u32::MAX; nv];
    let mut out_pos = Vec::with_capacity(nv / 2);
    let mut out_uv = Vec::with_capacity(nv / 2);
    let mut out_idx = Vec::with_capacity(live_tris * 3);
    let mut out_tmat = Vec::with_capacity(live_tris);

    for t in 0..nt {
        if !tri_alive[t] { continue; }
        let [a, b, c] = tris[t];
        if a == b || b == c || c == a { continue; }
        let mut mapped = [0u32; 3];
        for (k, &orig) in [a, b, c].iter().enumerate() {
            let oi = orig as usize;
            if remap[oi] == u32::MAX {
                remap[oi] = out_pos.len() as u32;
                out_pos.push(pos[oi]);
                out_uv.push(uv[oi]);
            }
            mapped[k] = remap[oi];
        }
        out_idx.extend_from_slice(&mapped);
        out_tmat.push(in_tmat.get(t).copied().unwrap_or(0));
    }

    (out_pos, out_uv, out_idx, out_tmat)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_shape_conforms_armor_to_body_and_restores_details() {
        // Flat body chest plane at Y = 10.0 facing +Y
        let mut bpos = Vec::new();
        let mut bidx = Vec::new();
        for z in 0..=4 {
            for x in 0..=4 {
                bpos.push(Vec3::new((x as f32 - 2.0) * 10.0, 10.0, 110.0 + z as f32 * 8.0));
            }
        }
        for z in 0..4 {
            for x in 0..4 {
                let i0 = (z * 5 + x) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + 5;
                let i3 = i2 + 1;
                bidx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
            }
        }
        let bnrm = vec![Vec3::new(0.0, 1.0, 0.0); bpos.len()];
        let body = Mesh3D::new("BodyChest".into(), bpos, bnrm, vec![Vec2::ZERO; 25], bidx.clone(), vec![0; 32], vec![], vec![]);

        // Loose armor grid floating 5 cm in front of chest (Y = 15.0) with a sculpted center buckle (+1.5 cm ridge)
        let mut apos = Vec::new();
        for z in 0..=4 {
            for x in 0..=4 {
                let ridge = if x == 2 && z == 2 { 1.5 } else { 0.0 };
                apos.push(Vec3::new((x as f32 - 2.0) * 8.0, 15.0 + ridge, 114.0 + z as f32 * 6.0));
            }
        }
        let anrm = vec![Vec3::new(0.0, 1.0, 0.0); apos.len()];
        let amesh = Mesh3D::new("LooseChest".into(), apos, anrm, vec![Vec2::ZERO; 25], bidx, vec![0; 32], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(amesh, ArmorSlot::Torso, 'F', None);

        let moved = ws.form_shape_to_body(&body, "neutral", 0.6, 0.95, 14.0, 0.85);
        assert!(moved > 0);
        ws.evaluate(false, &HashMap::new(), true);

        // Armor should now sit snugly near Y = 10.6 (instead of floating at Y = 15.0)!
        let corner_y = ws.mesh.working_pos[6].y;
        let buckle_y = ws.mesh.working_pos[12].y;
        assert!(corner_y < 12.5 && corner_y >= 10.5, "Expected armor to seat near Y=10.6..12.5, got {corner_y}");
        // Center buckle ridge should still stand proud above surrounding armor!
        assert!(buckle_y > corner_y + 0.5, "Expected buckle detail preserved: buckle={buckle_y}, corner={corner_y}");

        // Restore details should cleanly execute without panicking
        let restored = ws.restore_all_details("neutral", 0.8);
        assert!(restored > 0);
    }

    #[test]
    fn skin_push_and_skin_clean_never_cross_inside_body_skin() {
        // Flat body chest plane at Y = 10.0 facing +Y
        let mut bpos = Vec::new();
        let mut bidx = Vec::new();
        for z in 0..=4 {
            for x in 0..=4 {
                bpos.push(Vec3::new((x as f32 - 2.0) * 10.0, 10.0, 110.0 + z as f32 * 8.0));
            }
        }
        for z in 0..4 {
            for x in 0..4 {
                let i0 = (z * 5 + x) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + 5;
                let i3 = i2 + 1;
                bidx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
            }
        }
        let bnrm = vec![Vec3::new(0.0, 1.0, 0.0); bpos.len()];
        let body = Mesh3D::new("Body".into(), bpos, bnrm, vec![Vec2::ZERO; 25], bidx.clone(), vec![0; 32], vec![], vec![]);

        // Armor sheet at Y = 12.0 (2 cm outside skin)
        let mut apos = Vec::new();
        for z in 0..=4 {
            for x in 0..=4 {
                // Deliberately put one clipping dip at center (Y = 8.5, inside body!)
                let y = if x == 2 && z == 2 { 8.5 } else { 12.0 };
                apos.push(Vec3::new((x as f32 - 2.0) * 6.0, y, 114.0 + z as f32 * 6.0));
            }
        }
        let anrm = vec![Vec3::new(0.0, 1.0, 0.0); apos.len()];
        let amesh = Mesh3D::new("Plate".into(), apos, anrm, vec![Vec2::ZERO; 25], bidx, vec![0; 32], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(amesh, ArmorSlot::Torso, 'F', None);
        let clearance = 0.55;

        // 1. SkinClean must lift the buried center vertex (Y=8.5) out to >= 10.55!
        ws.apply_skin_safe_brush(&body, "neutral", 1.0, SculptMode::SkinClean, Vec3::new(0.0, 11.0, 126.0), 25.0, 0.9, clearance, false, false);
        ws.evaluate(false, &HashMap::new(), true);
        assert!(
            ws.mesh.working_pos[12].y >= 10.0 + clearance - 0.02,
            "SkinClean failed to lift buried vert above skin: y={}",
            ws.mesh.working_pos[12].y
        );

        // 2. Repeated aggressive inward SkinPush (invert=true) MUST STOP DEAD at body skin + clearance!
        for _ in 0..15 {
            ws.apply_skin_safe_brush(&body, "neutral", 1.0, SculptMode::SkinPush, Vec3::new(0.0, 11.0, 126.0), 25.0, 1.0, clearance, true, false);
            ws.evaluate(false, &HashMap::new(), true);
        }
        for (i, p) in ws.mesh.working_pos.iter().enumerate() {
            assert!(
                p.y >= 10.0 + clearance - 0.03,
                "SkinPush inward penetrated body skin at vert {i}: y={} (min allowed {})",
                p.y,
                10.0 + clearance
            );
        }
    }

    #[test]
    fn smart_paint_select_detach_and_cleanup_work_cleanly() {
        // Two separate quads: Front (+Y normal, mat 0) and Back (-Y normal, mat 1) + 1 degenerate tri
        let pos = vec![
            Vec3::new(-4.0, 10.0, 120.0), Vec3::new(4.0, 10.0, 120.0), Vec3::new(4.0, 10.0, 128.0), Vec3::new(-4.0, 10.0, 128.0),
            Vec3::new(-4.0, 9.0, 120.0), Vec3::new(4.0, 9.0, 120.0), Vec3::new(4.0, 9.0, 128.0), Vec3::new(-4.0, 9.0, 128.0),
            Vec3::new(99.0, 99.0, 99.0), // unused orphan vertex
        ];
        // Front faces +Y (0,2,1 -> normal +Y? Wait: (p2-p0)x(p1-p0) = (8,0,8)x(8,0,0) = (0,64,0) = +Y)
        // Back faces -Y: (4,5,6) -> (8,0,0)x(8,0,8) = (0,-64,0) = -Y
        let idx = vec![
            0, 2, 1,  0, 3, 2, // Front (+Y, mat 0)
            4, 5, 6,  4, 6, 7, // Back (-Y, mat 1)
            0, 0, 1,           // Degenerate tri
        ];
        let tmat = vec![0, 0, 1, 1, 0];
        let mesh = Mesh3D::new("TwoSided".into(), pos, vec![], vec![], idx, tmat, vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);

        // Smart normal paint at front center must select ONLY the 2 front (+Y) tris, NOT the back wall 1 cm behind!
        let painted = ws.smart_paint_select_faces(Vec3::new(0.0, 10.0, 124.0), Vec3::new(0.0, 1.0, 0.0), Some(0), 10.0, true, false, true, false);
        assert_eq!(painted, 2);
        assert_eq!(ws.mesh.selected_tri_count(), 2);

        // Detach selected into a new standalone Mesh3D
        let detached = ws.detach_selected_as_mesh("FrontPlate".into()).expect("detach should produce mesh");
        assert_eq!(detached.active_tri_count(), 2);
        assert_eq!(detached.base_pos.len(), 4);

        // Cleanup source mesh should strip the 2 detached/deleted tris + 1 degenerate tri + compact unused verts!
        let (rem_tris, _rem_isl, rem_verts) = ws.cleanup_geometry(false);
        assert_eq!(rem_tris, 3, "Expected 2 deleted + 1 degenerate removed");
        assert!(rem_verts >= 5, "Expected unused vertices compacted, removed={rem_verts}");
        assert_eq!(ws.mesh.active_tri_count(), 2);
    }

    #[test]
    fn replace_mesh_preserves_jbm_shader_configs_and_detects_coordinate_frame() {
        let m1 = Mesh3D::new(
            "CuirassV1".into(),
            vec![Vec3::new(-10.0, 0.0, 100.0), Vec3::new(10.0, 0.0, 100.0), Vec3::new(0.0, 5.0, 140.0)],
            vec![],
            vec![],
            vec![0, 1, 2],
            vec![0],
            vec![MaterialData { name: "SteelPlate".into(), base_color: [0.6, 0.6, 0.65, 1.0], texture: None }],
            vec![],
        );
        let mut ws = ArmorWorkspace::from_mesh(m1, ArmorSlot::Torso, 'F', None);
        ws.config.jiggle_enabled = false;
        ws.config.material_slots[0].dye_channel = 3;
        ws.config.material_slots[0].color_param_name = "JBM_TrimGold".into();
        ws.neutral.translate = [0.0, 2.5, -1.0];

        // Case A: Updated mesh in same Dragonwilds frame keeps transform + JBM shader config
        let m2 = Mesh3D::new(
            "CuirassV2".into(),
            vec![Vec3::new(-11.0, 0.5, 100.0), Vec3::new(11.0, 0.5, 100.0), Vec3::new(0.0, 6.0, 142.0)],
            vec![],
            vec![],
            vec![0, 1, 2],
            vec![0],
            vec![MaterialData { name: "SteelPlate".into(), base_color: [0.8, 0.7, 0.5, 1.0], texture: None }],
            vec![],
        );
        assert!(ws.replace_mesh_preserving_config(m2));
        assert!(!ws.config.jiggle_enabled);
        assert_eq!(ws.config.material_slots[0].dye_channel, 3);
        assert_eq!(ws.config.material_slots[0].color_param_name, "JBM_TrimGold");
        assert!((ws.neutral.translate[1] - 2.5).abs() < 1e-5);

        // Case B: Raw tiny meter-scale Meshy export resets neutral & flags auto-fit needed
        let m3 = Mesh3D::new(
            "RawMeshy".into(),
            vec![Vec3::new(-0.2, 0.0, 0.0), Vec3::new(0.2, 0.0, 0.0), Vec3::new(0.0, 0.1, 0.4)],
            vec![],
            vec![],
            vec![0, 1, 2],
            vec![0],
            vec![MaterialData { name: "SteelPlate".into(), base_color: [0.5, 0.5, 0.5, 1.0], texture: None }],
            vec![],
        );
        assert!(!ws.replace_mesh_preserving_config(m3));
        assert_eq!(ws.neutral.translate, [0.0; 3]);
        assert_eq!(ws.config.material_slots[0].color_param_name, "JBM_TrimGold");
    }

    #[test]
    fn uv_seam_vertices_stay_locked_during_sculpt_and_exact_plane_slice_is_straight() {
        let pos = vec![
            Vec3::new(-10.0, 12.0, 100.0), Vec3::new(0.0, 12.0, 100.0), Vec3::new(0.0, 12.0, 120.0), Vec3::new(-10.0, 12.0, 120.0),
            Vec3::new(0.0, 12.0, 100.0),   Vec3::new(10.0, 12.0, 100.0), Vec3::new(10.0, 12.0, 120.0), Vec3::new(0.0, 12.0, 120.0),
        ];
        let uvs = vec![
            Vec2::new(0.0, 0.0), Vec2::new(0.5, 0.0), Vec2::new(0.5, 1.0), Vec2::new(0.0, 1.0),
            Vec2::new(0.5, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.5, 1.0),
        ];
        let idx = vec![0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7];
        let mesh = Mesh3D::new("SeamArmor".into(), pos, vec![], uvs, idx, vec![0; 4], vec![], vec![]);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);

        ws.apply_sculpt_brush("neutral", 1.0, SculptMode::Push, Vec3::new(-2.0, 12.0, 110.0), 12.0, 0.8, false, false);
        ws.evaluate(false, &HashMap::new(), true);
        assert!((ws.mesh.working_pos[1] - ws.mesh.working_pos[4]).len() < 1e-4, "UV seam ripped at bottom!");
        assert!((ws.mesh.working_pos[2] - ws.mesh.working_pos[7]).len() < 1e-4, "UV seam ripped at top!");

        let (above, below) = ws.mesh.slice_at_plane(2, 110.0, "Upper".into(), "Lower".into());
        let above = above.expect("upper half should exist");
        let below = below.expect("lower half should exist");
        assert!(above.base_pos.iter().all(|p| p.z >= 109.999), "Upper half has vertex below cut plane!");
        assert!(below.base_pos.iter().all(|p| p.z <= 110.001), "Lower half has vertex above cut plane!");
        assert!(above.base_pos.iter().any(|p| (p.z - 110.0).abs() < 1e-3), "Upper half missing cut-line verts!");
        assert!(below.base_pos.iter().any(|p| (p.z - 110.0).abs() < 1e-3), "Lower half missing cut-line verts!");

        let sel = ws.select_z_band(110.0, 125.0);
        assert!(sel > 0);
        let moved = ws.transform_selected_feathered(None, "neutral", 3.0, 0.0, 0.90, 5.0, false, 0.55);
        assert!(moved > 0);
        ws.evaluate(false, &HashMap::new(), true);
        assert!((ws.mesh.working_pos[2] - ws.mesh.working_pos[7]).len() < 1e-4, "UV seam ripped during feathered raise/shrink!");
        assert!(ws.mesh.working_pos[2].z > 122.5, "Expected upper edge raised ~+3cm, got {}", ws.mesh.working_pos[2].z);
    }

    #[test]
    fn ray_verified_strip_inner_keeps_protruding_pouch_and_strips_thin_lining() {
        // Flat body wall at Y = 10.0 facing +Y
        let body_pos = vec![
            Vec3::new(-30.0, 10.0, 80.0), Vec3::new(30.0, 10.0, 80.0),
            Vec3::new(30.0, 10.0, 140.0), Vec3::new(-30.0, 10.0, 140.0),
        ];
        let body = Mesh3D::new(
            "Body".into(),
            body_pos,
            vec![Vec3::new(0.0, 1.0, 0.0); 4],
            vec![Vec2::ZERO; 4],
            vec![0, 2, 1, 0, 3, 2],
            vec![0, 0],
            vec![],
            vec![],
        );

        // Armor has 3 quads:
        // 1. Outer tunic wall at X in [-10..0], Y = 12.0 facing +Y (outward)
        // 2. Thin hollow inner lining at X in [-10..0], Y = 11.2 facing -Y (0.8 cm behind outer wall -> MUST BE STRIPPED!)
        // 3. Thick 3D protruding hip pouch at X in [6..14]: back face at Y = 11.5 facing -Y, front face at Y = 16.0 facing +Y (4.5 cm thick -> MUST BE KEPT!)
        let apos = vec![
            // Outer tunic (+Y): (0,2,1), (0,3,2)
            Vec3::new(-10.0, 12.0, 95.0), Vec3::new(0.0, 12.0, 95.0), Vec3::new(0.0, 12.0, 115.0), Vec3::new(-10.0, 12.0, 115.0),
            // Thin hollow inner lining (-Y): (4,5,6), (4,6,7)
            Vec3::new(-10.0, 11.2, 95.0), Vec3::new(0.0, 11.2, 95.0), Vec3::new(0.0, 11.2, 115.0), Vec3::new(-10.0, 11.2, 115.0),
            // 3D protruding hip pouch back (-Y) at Y = 11.5: (8,9,10), (8,10,11)
            Vec3::new(6.0, 11.5, 95.0), Vec3::new(14.0, 11.5, 95.0), Vec3::new(14.0, 11.5, 110.0), Vec3::new(6.0, 11.5, 110.0),
            // 3D protruding hip pouch front (+Y) at Y = 16.0 (4.5 cm away > 2.0 cm!): (12,14,13), (12,15,14)
            Vec3::new(6.0, 16.0, 95.0), Vec3::new(14.0, 16.0, 95.0), Vec3::new(14.0, 16.0, 110.0), Vec3::new(6.0, 16.0, 110.0),
        ];
        let aidx = vec![
            0, 1, 2, 0, 2, 3,       // tris 0,1: outer tunic (+Y in UE (pc-pa)x(pb-pa) winding)
            4, 6, 5, 4, 7, 6,       // tris 2,3: thin hollow lining (-Y, 0.8cm behind outer)
            8, 10, 9, 8, 11, 10,    // tris 4,5: thick pouch back (-Y, 4.5cm behind pouch front)
            12, 13, 14, 12, 14, 15, // tris 6,7: thick pouch front (+Y)
        ];
        let mut ws = ArmorWorkspace::from_mesh(
            Mesh3D::new("TunicAndPouch".into(), apos, vec![], vec![], aidx, vec![0; 8], vec![], vec![]),
            ArmorSlot::Torso,
            'F',
            None,
        );
        let stripped = ws.strip_inner_hollow_wall(&body);
        assert_eq!(stripped, 2, "Expected ONLY the 2 thin hollow lining tris stripped, got {stripped}");
        assert!(!ws.mesh.deleted_tris[0] && !ws.mesh.deleted_tris[1], "Outer tunic must stay intact!");
        assert!(ws.mesh.deleted_tris[2] && ws.mesh.deleted_tris[3], "Thin hollow inner wall must be stripped!");
        assert!(!ws.mesh.deleted_tris[4] && !ws.mesh.deleted_tris[5], "Protruding 3D hip pouch back face must stay intact!");
        assert!(!ws.mesh.deleted_tris[6] && !ws.mesh.deleted_tris[7], "Protruding 3D hip pouch front face must stay intact!");
    }

    #[test]
    fn qem_decimate_preserves_thin_hollow_shell_without_holes() {
        // Build a dense thin double-walled hollow gauntlet cuff (outer r=5.0 cm, inner r=4.8 cm, 0.2 cm wall thickness!)
        let segs = 64usize;
        let rings = 32usize;
        let mut pos = Vec::new();
        let mut uv = Vec::new();
        let mut idx = Vec::new();
        for (shell, &(rad, flip)) in [(5.0f32, false), (4.8f32, true)].iter().enumerate() {
            let base = pos.len() as u32;
            for r in 0..=rings {
                let z = r as f32 * 0.6;
                let v = r as f32 / rings as f32;
                for s in 0..segs {
                    let ang = (s as f32 / segs as f32) * std::f32::consts::TAU;
                    pos.push(Vec3::new(rad * ang.cos(), rad * ang.sin(), z));
                    uv.push(Vec2::new(s as f32 / segs as f32 * 0.45 + shell as f32 * 0.5, v));
                }
            }
            for r in 0..rings {
                for s in 0..segs {
                    let s2 = (s + 1) % segs;
                    let a = base + (r * segs + s) as u32;
                    let b = base + (r * segs + s2) as u32;
                    let c = base + ((r + 1) * segs + s2) as u32;
                    let d = base + ((r + 1) * segs + s) as u32;
                    if !flip {
                        idx.extend_from_slice(&[a, b, c, a, c, d]);
                    } else {
                        idx.extend_from_slice(&[a, c, b, a, d, c]);
                    }
                }
            }
        }
        let orig_tris = idx.len() / 3;
        assert_eq!(orig_tris, 8192);
        let mut mesh = Mesh3D::new(
            "ThinCuff".into(),
            pos,
            vec![],
            uv,
            idx,
            vec![0; orig_tris],
            vec![],
            vec![],
        );
        let after = mesh.decimate(1200);
        assert!(after <= 1350 && after >= 900, "Expected ~1200 tris after QEM decimation, got {after}");

        // Verify ZERO Swiss-cheese interior holes: every boundary edge (used by 1 tri) must lie on the open cuff rims (z ≈ 0 or z ≈ 19.2)!
        let mut ec: HashMap<(u32, u32), u32> = HashMap::new();
        for t in 0..(mesh.indices.len() / 3) {
            let [a, b, c] = [mesh.indices[t * 3], mesh.indices[t * 3 + 1], mesh.indices[t * 3 + 2]];
            for &(p, q) in &[(a, b), (b, c), (c, a)] {
                let k = if p < q { (p, q) } else { (q, p) };
                *ec.entry(k).or_insert(0) += 1;
            }
        }
        let z_max = rings as f32 * 0.6;
        let interior_holes = ec
            .iter()
            .filter(|&(&(u, v), &cnt)| {
                if cnt != 1 { return false; }
                let zu = mesh.base_pos[u as usize].z;
                let zv = mesh.base_pos[v as usize].z;
                let on_rim = (zu < 0.5 && zv < 0.5) || (zu > z_max - 0.5 && zv > z_max - 0.5);
                !on_rim
            })
            .count();
        assert_eq!(interior_holes, 0, "QEM decimation must produce ZERO interior holes on thin double-walled cuffs!");
    }

    #[test]
    fn auto_jbm_dyes_and_slider_sweep_autofix_keep_vanilla_neutral_untouched() {
        // Simple body plate at Y = 10.0 facing +Y, with a morph `JBM_F_BreastVolume` pushing it forward +4 cm to Y = 14.0
        let body_pos = vec![
            Vec3::new(-12.0, 10.0, 120.0), Vec3::new(12.0, 10.0, 120.0),
            Vec3::new(12.0, 10.0, 136.0), Vec3::new(-12.0, 10.0, 136.0),
        ];
        let mut body = Mesh3D::new(
            "Body".into(),
            body_pos,
            vec![Vec3::new(0.0, 1.0, 0.0); 4],
            vec![Vec2::ZERO; 4],
            vec![0, 1, 2, 0, 2, 3],
            vec![0, 0],
            vec![],
            vec![SparseMorph {
                name: "JBM_F_BreastVolume".into(),
                indices: vec![0, 1, 2, 3],
                deltas: vec![[0.0, 4.0, 0.0]; 4],
            }],
        );
        body.rebuild_bvh();

        // Armor sits cleanly at Y = 11.5 (1.5 cm outside Vanilla Neutral!) with 4 distinct material slots
        let armor_pos = vec![
            Vec3::new(-8.0, 11.5, 122.0), Vec3::new(8.0, 11.5, 122.0),
            Vec3::new(8.0, 11.5, 134.0), Vec3::new(-8.0, 11.5, 134.0),
        ];
        let mats = vec![
            MaterialData { name: "MI_Armor_Plate".into(), base_color: [0.6, 0.6, 0.6, 1.0], texture: None },
            MaterialData { name: "MI_Armor_GoldTrim".into(), base_color: [0.9, 0.8, 0.3, 1.0], texture: None },
            MaterialData { name: "MI_Armor_ClothBelt".into(), base_color: [0.3, 0.2, 0.2, 1.0], texture: None },
            MaterialData { name: "MI_Armor_RubyGem".into(), base_color: [0.9, 0.1, 0.2, 1.0], texture: None },
        ];
        let armor = Mesh3D::new(
            "TestCuirass".into(),
            armor_pos.clone(),
            vec![Vec3::new(0.0, 1.0, 0.0); 4],
            vec![Vec2::ZERO; 4],
            vec![0, 1, 2, 0, 2, 3],
            vec![0, 1],
            mats,
            vec![],
        );
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', Some("/Game/Mods/Test/SK_F_Cuirass".into()));
        let assigned = ws.auto_assign_jbm_dyes(&[(0, "BaseColorTint".into())]);
        assert_eq!(assigned, 4);
        assert_eq!(ws.config.material_slots[0].dye_channel, 1);
        assert_eq!(ws.config.material_slots[0].color_param_name, "BaseColorTint");
        assert_eq!(ws.config.material_slots[1].dye_channel, 3); // GoldTrim -> Trim
        assert_eq!(ws.config.material_slots[2].dye_channel, 2); // ClothBelt -> Secondary
        assert_eq!(ws.config.material_slots[3].dye_channel, 4); // RubyGem -> Accent

        // Sweep sliders: BreastVolume +100% pushes body to Y=14.0 while armor stays at Y=11.5 -> MUST flag all 4 verts!
        let sweep = ws.sweep_all_sliders(&body, false, &["JBM_F_BreastVolume".into()]);
        assert_eq!(sweep.len(), 1);
        assert_eq!(sweep[0].clipping_verts, 4, "Expected all 4 armor verts to clip at BreastVolume +100%");

        // Auto-fix ONLY the BreastVolume slider layer -> clipping becomes 0 while Neutral stays 100% untouched!
        let fixed = ws.auto_fix_slider_clipping(&body, false, "JBM_F_BreastVolume", 1.0, 0.6);
        assert_eq!(fixed, 4);
        assert!(!ws.neutral.has_effect(), "Auto-fixing a JBM slider must NEVER modify Vanilla Neutral!");

        let sweep_after = ws.sweep_all_sliders(&body, false, &["JBM_F_BreastVolume".into()]);
        assert_eq!(sweep_after[0].clipping_verts, 0, "Expected 0 clipping after slider auto-fix!");

        // Override export must include both the morph edit AND the 4 JBM dye channel bindings
        let (_, ov) = ws.export_override_entry().expect("override entry should exist");
        assert!(ov["morphs"]["JBM_F_BreastVolume"].is_object());
        assert_eq!(ov["dyes"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn m465_knn_transfer_conforms_chest_and_prunes_zero_delta_garments() {
        // Female body with +X=Left chest anchor and groin anchor
        let body_pos = vec![
            Vec3::new(6.0, 10.0, 134.0),  // Left breast (+X)
            Vec3::new(-6.0, 10.0, 134.0), // Right breast (-X)
            Vec3::new(0.0, 8.0, 90.0),    // Front groin
        ];
        let body_morphs = vec![
            SparseMorph {
                name: "JBM_S_FlatChestLeft".into(),
                indices: vec![0],
                deltas: vec![[0.0, -3.5, 0.0]],
            },
            SparseMorph {
                name: "JBM_S_FemaleGroin".into(),
                indices: vec![2],
                deltas: vec![[0.0, 3.2, 0.0]],
            },
        ];
        let body = Mesh3D::new(
            "SK_F_MED_Body_A_01".into(),
            body_pos,
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            body_morphs,
        );

        // Chest cuirass near left breast (+X), plus a back-only vertex (-Y) that must stay 0,
        // and NO vertices in the groin window so JBM_S_FemaleGroin must prune gracefully!
        let armor = Mesh3D::new(
            "TestCuirass".into(),
            vec![
                Vec3::new(6.0, 11.5, 134.0),  // Front left chest -> receives FlatChestLeft
                Vec3::new(6.0, -8.0, 134.0),  // Back of cuirass (y < 0) -> MUST be 0
                Vec3::new(28.0, 10.0, 134.0), // Sleeve (|x| > 20.5) -> MUST be 0
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![],
        );
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);
        ws.project_jbm_morphs_from_body(&body, 'F');

        let flat_l = ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_FlatChestLeft").expect("FlatChestLeft should transfer");
        assert_eq!(flat_l.indices, vec![0], "Only front left chest vertex should move (back & sleeve must stay 0)");
        assert!(flat_l.deltas[0][1] < -2.0, "FlatChestLeft must pull inward (-Y)");
        assert!(
            ws.mesh.morphs.iter().all(|m| m.name != "JBM_S_FemaleGroin"),
            "Zero-delta groin morph on a chest piece must be pruned gracefully"
        );
    }

    #[test]
    fn m478_flat_chest_v4b_enforces_zero_bleed_clearance_and_transfers_breast_cancels() {
        // Female body with post-V4 bare skin at Y = 12.0 - 3.5 = 8.5 on left breast (+6, 12, 134)
        let body_pos = vec![
            Vec3::new(6.0, 12.0, 134.0),
            Vec3::new(-6.0, 12.0, 134.0),
            Vec3::new(0.0, 10.5, 134.0),
        ];
        let body_morphs = vec![
            SparseMorph {
                name: "JBM_S_FlatChestLeft".into(),
                indices: vec![0, 2],
                deltas: vec![[0.0, -3.5, 0.0], [0.0, -1.0, 0.0]],
            },
            SparseMorph {
                name: "JBM_S_FlatChestRight".into(),
                indices: vec![1, 2],
                deltas: vec![[0.0, -3.5, 0.0], [0.0, -1.0, 0.0]],
            },
            SparseMorph {
                name: "JBM_S_NoBstVol_L".into(),
                indices: vec![0],
                deltas: vec![[0.0, -2.2, 0.0]],
            },
            SparseMorph {
                name: "JBM_S_NoBstVol_R".into(),
                indices: vec![1],
                deltas: vec![[0.0, -2.2, 0.0]],
            },
        ];
        let body = Mesh3D::new(
            "SK_F_MED_Body_A_01".into(),
            body_pos,
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            body_morphs,
        );

        // Thin tunic at Y=12.2 (just +0.2cm over rest body 12.0; post-V4 bare skin is 8.5,
        // so hard +0.95cm zero-bleed clearance floor MUST keep post-V4 tunic Y >= 8.5 + 0.95 = 9.45!)
        let armor = Mesh3D::new(
            "ThinTunic".into(),
            vec![
                Vec3::new(6.0, 12.2, 134.0),   // Thin tunic over left breast
                Vec3::new(0.0, 11.2, 134.0),   // Midline sternum (must split 50/50 L+R)
                Vec3::new(26.0, 10.0, 134.0),  // Sleeve (must stay 0)
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![],
        );
        let mut ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);
        ws.project_jbm_morphs_from_body(&body, 'F');

        let fl = ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_FlatChestLeft").expect("FlatChestLeft");
        let fr = ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_FlatChestRight").expect("FlatChestRight");
        let v0_dl = fl.indices.iter().position(|&i| i == 0).map(|k| fl.deltas[k][1]).unwrap_or(0.0);
        let v0_dr = fr.indices.iter().position(|&i| i == 0).map(|k| fr.deltas[k][1]).unwrap_or(0.0);
        let post_v4_y = 12.2 + v0_dl + v0_dr;
        assert!(post_v4_y >= 8.5 + 0.95 - 1e-3, "V4b zero-bleed floor violated: post_v4_y={post_v4_y}");

        let mid_l = fl.indices.iter().position(|&i| i == 1).map(|k| fl.deltas[k][1]).unwrap_or(0.0);
        let mid_r = fr.indices.iter().position(|&i| i == 1).map(|k| fr.deltas[k][1]).unwrap_or(0.0);
        assert!((mid_l - mid_r).abs() < 1e-4, "Midline X=0 must split 50/50 symmetrically (L={mid_l}, R={mid_r})");

        let no_vol_l = ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_NoBstVol_L").expect("NoBstVol_L");
        assert!(no_vol_l.indices.contains(&0) && !no_vol_l.indices.contains(&2), "NoBstVol_L must hit chest and stay 0 on sleeve");
    }

    #[test]
    fn m480_male_true_breasts_and_female_bulge_enforce_zero_bleed_clearance() {
        // 1. Male body with sculpted true breasts at (+6, 11.5 -> 16.0, 136) + JBM_F_BreastVolume + JBM_S_NoBstVol_L
        let m_body = Mesh3D::new(
            "SK_M_MED_Body_A_01".into(),
            vec![
                Vec3::new(6.0, 11.5, 136.0),
                Vec3::new(-6.0, 11.5, 136.0),
                Vec3::new(6.0, 11.5, 144.0), // Upper chest anchor with smaller delta to pull KNN average down
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![
                SparseMorph {
                    name: "JBM_S_MaleBreastsLeft".into(),
                    indices: vec![0, 2],
                    deltas: vec![[0.0, 4.5, 0.0], [0.0, 0.4, 0.0]],
                },
                SparseMorph {
                    name: "JBM_S_MaleBreastsRight".into(),
                    indices: vec![1],
                    deltas: vec![[0.0, 4.5, 0.0]],
                },
                SparseMorph {
                    name: "JBM_F_BreastVolume".into(),
                    indices: vec![0, 1],
                    deltas: vec![[0.0, 3.0, 0.0], [0.0, 3.0, 0.0]],
                },
                SparseMorph {
                    name: "JBM_S_NoBstVol_L".into(),
                    indices: vec![0],
                    deltas: vec![[0.0, -3.0, 0.0]],
                },
            ],
        );

        // Tight male tunic over left chest at Y=12.0 (only +0.5cm over rest chest; bare breast peak is 16.0,
        // so hard +1.05cm default clearance floor MUST push post-morph tunic Y >= 16.0 + 1.05 = 17.05!)
        let m_armor = Mesh3D::new(
            "MaleTunic".into(),
            vec![
                Vec3::new(6.0, 12.0, 136.5),  // Front left chest
                Vec3::new(28.0, 11.0, 136.0), // Sleeve (must stay 0)
                Vec3::new(6.0, -8.0, 136.0),  // Back (must stay 0)
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![],
        );
        let mut m_ws = ArmorWorkspace::from_mesh(m_armor, ArmorSlot::Torso, 'M', None);
        m_ws.project_jbm_morphs_from_body(&m_body, 'M');

        let mb_l = m_ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_MaleBreastsLeft").expect("MaleBreastsLeft");
        assert_eq!(mb_l.indices, vec![0], "MaleBreastsLeft must only move front chest vert");
        let post_m_y = 12.0 + mb_l.deltas[0][1];
        assert!(post_m_y >= 16.0 + 1.05 - 1e-3, "M480 MaleBreasts clearance violated: post_m_y={post_m_y}");

        let m_bvol = m_ws.mesh.morphs.iter().find(|m| m.name == "JBM_F_BreastVolume").expect("Male JBM_F_BreastVolume");
        assert!(m_bvol.indices.contains(&0) && !m_bvol.indices.contains(&1), "Male JBM_F_BreastVolume must isolate sleeves");
        let m_cancel = m_ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_NoBstVol_L").expect("Male NoBstVol_L");
        assert!(m_cancel.indices.contains(&0) && m_cancel.deltas[0][1] < -0.5, "Male NoBstVol_L must cancel left breast volume");

        // 2. Female body with JBM_S_FemaleGroin (+2.0 Y) + GB_Bulge (+3.0 Y) -> bare bulge peak at Y = 7.0 + 2.0 + 3.0 = 12.0
        let f_body = Mesh3D::new(
            "SK_F_MED_Body_A_01".into(),
            vec![
                Vec3::new(0.0, 7.0, 90.0),
                Vec3::new(0.0, 7.0, 96.0), // Nearby smaller-delta anchor to make raw KNN fall short of peak
                Vec3::new(5.0, 7.0, 90.0),
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![
                SparseMorph {
                    name: "JBM_S_FemaleGroin".into(),
                    indices: vec![0, 1],
                    deltas: vec![[0.0, 2.0, 0.0], [0.0, 0.2, 0.0]],
                },
                SparseMorph {
                    name: "GB_Bulge".into(),
                    indices: vec![0, 1],
                    deltas: vec![[0.0, 3.0, 0.0], [0.0, 0.2, 0.0]],
                },
            ],
        );

        let f_legs = Mesh3D::new(
            "FemLeggings".into(),
            vec![
                Vec3::new(0.0, 7.4, 90.5),  // Tight groin cloth (+0.4cm over rest)
                Vec3::new(0.0, -7.0, 90.0), // Back (must stay 0)
                Vec3::new(0.0, 7.4, 140.0), // Far above pelvis (must stay 0)
            ],
            vec![Vec3::new(0.0, 1.0, 0.0); 3],
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![],
        );
        let mut f_ws = ArmorWorkspace::from_mesh(f_legs, ArmorSlot::Legs, 'F', None);
        f_ws.project_jbm_morphs_from_body(&f_body, 'F');

        let fg = f_ws.mesh.morphs.iter().find(|m| m.name == "JBM_S_FemaleGroin").expect("FemaleGroin");
        let fb = f_ws.mesh.morphs.iter().find(|m| m.name == "GB_Bulge").expect("Female GB_Bulge");
        assert_eq!(fb.indices, vec![0], "Female GB_Bulge must stay isolated to front groin");
        let post_fg_y = 7.4 + fg.deltas[0][1];
        let post_fb_y = post_fg_y + fb.deltas[0][1];
        assert!(post_fg_y >= 9.0 + 0.95 - 1e-3, "M480 FemaleGroin clearance violated: post_fg_y={post_fg_y}");
        assert!(post_fb_y >= 12.0 + 0.95 - 1e-3, "M480 Female GB_Bulge clearance violated: post_fb_y={post_fb_y}");
    }
}
