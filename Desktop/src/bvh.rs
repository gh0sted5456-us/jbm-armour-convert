use crate::math::{Aabb, Ray, Vec3, closest_point_on_triangle, ray_triangle};

#[derive(Clone, Debug)]
struct BvhNode {
    bounds: Aabb,
    /// When count > 0, leaf starting at `left_or_first` in `tri_order`.
    /// When count == 0, internal node with children `left_or_first` and `left_or_first + 1`.
    left_or_first: u32,
    count: u32,
}

#[derive(Copy, Clone, Debug)]
#[allow(dead_code)]
pub struct RayHit {
    pub t: f32,
    pub tri_idx: usize,
    pub pos: Vec3,
    pub normal: Vec3,
    pub bary: [f32; 3],
}

#[derive(Copy, Clone, Debug)]
pub struct NearestHit {
    pub tri_idx: usize,
    pub point: Vec3,
    pub dist_sq: f32,
    pub bary: [f32; 3],
}

/// Cache-friendly binary BVH for sub-millisecond raycasting and nearest-surface projection.
#[derive(Clone, Debug)]
pub struct Bvh {
    nodes: Vec<BvhNode>,
    tri_order: Vec<u32>,
}

impl Bvh {
    pub fn build(positions: &[Vec3], indices: &[u32], deleted: Option<&[bool]>) -> Self {
        let n_tris = indices.len() / 3;
        let mut tri_order = Vec::with_capacity(n_tris);
        let mut tri_bounds = Vec::with_capacity(n_tris);
        let mut tri_centers = Vec::with_capacity(n_tris);
        for t in 0..n_tris {
            if deleted.is_some_and(|d| d.get(t).copied().unwrap_or(false)) {
                tri_bounds.push(Aabb::EMPTY);
                tri_centers.push(Vec3::ZERO);
                continue;
            }
            let a = positions[indices[t * 3] as usize];
            let b = positions[indices[t * 3 + 1] as usize];
            let c = positions[indices[t * 3 + 2] as usize];
            let mut bb = Aabb::EMPTY;
            bb.expand_point(a);
            bb.expand_point(b);
            bb.expand_point(c);
            tri_bounds.push(bb);
            tri_centers.push((a + b + c) * (1.0 / 3.0));
            tri_order.push(t as u32);
        }
        if tri_order.is_empty() {
            return Self { nodes: Vec::new(), tri_order };
        }
        let mut nodes = Vec::with_capacity(tri_order.len().max(1) * 2);
        nodes.push(BvhNode {
            bounds: Aabb::EMPTY,
            left_or_first: 0,
            count: tri_order.len() as u32,
        });
        Self::subdivide(0, &mut nodes, &mut tri_order, &tri_bounds, &tri_centers);
        Self { nodes, tri_order }
    }

    fn subdivide(
        node_idx: usize,
        nodes: &mut Vec<BvhNode>,
        order: &mut [u32],
        bounds: &[Aabb],
        centers: &[Vec3],
    ) {
        let first = nodes[node_idx].left_or_first as usize;
        let count = nodes[node_idx].count as usize;
        let mut bb = Aabb::EMPTY;
        let mut cb = Aabb::EMPTY;
        for &t in &order[first..first + count] {
            bb.expand_aabb(bounds[t as usize]);
            cb.expand_point(centers[t as usize]);
        }
        nodes[node_idx].bounds = bb;
        if count <= 6 {
            return;
        }
        let ext = cb.extent();
        let axis = if ext.x >= ext.y && ext.x >= ext.z {
            0
        } else if ext.y >= ext.z {
            1
        } else {
            2
        };
        if ext.axis(axis) < 1e-6 {
            return;
        }
        let split = cb.center().axis(axis);
        let slice = &mut order[first..first + count];
        let mut i = 0usize;
        let mut j = slice.len();
        while i < j {
            if centers[slice[i] as usize].axis(axis) < split {
                i += 1;
            } else {
                j -= 1;
                slice.swap(i, j);
            }
        }
        if i == 0 || i == count {
            i = count / 2;
        }
        let left_idx = nodes.len();
        nodes.push(BvhNode { bounds: Aabb::EMPTY, left_or_first: first as u32, count: i as u32 });
        nodes.push(BvhNode {
            bounds: Aabb::EMPTY,
            left_or_first: (first + i) as u32,
            count: (count - i) as u32,
        });
        nodes[node_idx].left_or_first = left_idx as u32;
        nodes[node_idx].count = 0;
        Self::subdivide(left_idx, nodes, order, bounds, centers);
        Self::subdivide(left_idx + 1, nodes, order, bounds, centers);
    }

    pub fn raycast(&self, positions: &[Vec3], normals: &[Vec3], indices: &[u32], ray: Ray) -> Option<RayHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let inv_d = Vec3::new(
            if ray.dir.x.abs() > 1e-9 { 1.0 / ray.dir.x } else { 1e9 },
            if ray.dir.y.abs() > 1e-9 { 1.0 / ray.dir.y } else { 1e9 },
            if ray.dir.z.abs() > 1e-9 { 1.0 / ray.dir.z } else { 1e9 },
        );
        let mut best_t = f32::INFINITY;
        let mut best: Option<RayHit> = None;
        let mut stack = [0usize; 64];
        let mut sp = 0usize;
        if self.nodes[0].bounds.intersect_ray(ray.origin, inv_d, best_t).is_some() {
            stack[sp] = 0;
            sp += 1;
        }
        while sp > 0 {
            sp -= 1;
            let n = &self.nodes[stack[sp]];
            if n.count > 0 {
                let first = n.left_or_first as usize;
                let end = first + n.count as usize;
                for &ti in &self.tri_order[first..end] {
                    let t = ti as usize;
                    let ia = indices[t * 3] as usize;
                    let ib = indices[t * 3 + 1] as usize;
                    let ic = indices[t * 3 + 2] as usize;
                    if let Some((hit_t, u, v)) = ray_triangle(ray, positions[ia], positions[ib], positions[ic]) {
                        if hit_t < best_t {
                            best_t = hit_t;
                            let w = 1.0 - u - v;
                            let nrm = (normals[ia] * w + normals[ib] * u + normals[ic] * v).normalize_or_zero();
                            best = Some(RayHit {
                                t: hit_t,
                                tri_idx: t,
                                pos: ray.origin + ray.dir * hit_t,
                                normal: nrm,
                                bary: [w, u, v],
                            });
                        }
                    }
                }
            } else {
                let l = n.left_or_first as usize;
                let r = l + 1;
                let tl = self.nodes[l].bounds.intersect_ray(ray.origin, inv_d, best_t);
                let tr = self.nodes[r].bounds.intersect_ray(ray.origin, inv_d, best_t);
                match (tl, tr) {
                    (Some(dl), Some(dr)) => {
                        if dl < dr {
                            if sp + 2 <= stack.len() { stack[sp] = r; stack[sp + 1] = l; sp += 2; }
                        } else if sp + 2 <= stack.len() {
                            stack[sp] = l; stack[sp + 1] = r; sp += 2;
                        }
                    }
                    (Some(_), None) => if sp < stack.len() { stack[sp] = l; sp += 1; },
                    (None, Some(_)) => if sp < stack.len() { stack[sp] = r; sp += 1; },
                    (None, None) => {}
                }
            }
        }
        best
    }

    pub fn nearest_surface(&self, positions: &[Vec3], indices: &[u32], query: Vec3) -> Option<NearestHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_d2 = f32::INFINITY;
        let mut best: Option<NearestHit> = None;
        let mut stack = [(0usize, 0.0f32); 64];
        let mut sp = 0usize;
        stack[sp] = (0, self.nodes[0].bounds.dist_sq_to_point(query));
        sp += 1;
        while sp > 0 {
            sp -= 1;
            let (idx, d2) = stack[sp];
            if d2 >= best_d2 {
                continue;
            }
            let n = &self.nodes[idx];
            if n.count > 0 {
                let first = n.left_or_first as usize;
                let end = first + n.count as usize;
                for &ti in &self.tri_order[first..end] {
                    let t = ti as usize;
                    let ia = indices[t * 3] as usize;
                    let ib = indices[t * 3 + 1] as usize;
                    let ic = indices[t * 3 + 2] as usize;
                    let (pt, bary) = closest_point_on_triangle(query, positions[ia], positions[ib], positions[ic]);
                    let dd = (pt - query).len_sq();
                    if dd < best_d2 {
                        best_d2 = dd;
                        best = Some(NearestHit { tri_idx: t, point: pt, dist_sq: dd, bary });
                    }
                }
            } else {
                let l = n.left_or_first as usize;
                let r = l + 1;
                let dl = self.nodes[l].bounds.dist_sq_to_point(query);
                let dr = self.nodes[r].bounds.dist_sq_to_point(query);
                if dl < dr {
                    if dr < best_d2 && sp < stack.len() { stack[sp] = (r, dr); sp += 1; }
                    if dl < best_d2 && sp < stack.len() { stack[sp] = (l, dl); sp += 1; }
                } else {
                    if dl < best_d2 && sp < stack.len() { stack[sp] = (l, dl); sp += 1; }
                    if dr < best_d2 && sp < stack.len() { stack[sp] = (r, dr); sp += 1; }
                }
            }
        }
        best
    }
}
