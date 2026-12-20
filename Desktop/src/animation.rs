use crate::math::{Mat4, Vec3};
use crate::mesh::Mesh3D;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

pub const BONE_COUNT: usize = 18;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
#[repr(usize)]
pub enum BoneId {
    Pelvis = 0,
    Spine1 = 1,
    Spine2 = 2,
    Chest = 3,
    Neck = 4,
    Head = 5,
    UpperArmL = 6,
    ForearmL = 7,
    HandL = 8,
    UpperArmR = 9,
    ForearmR = 10,
    HandR = 11,
    ThighL = 12,
    CalfL = 13,
    FootL = 14,
    ThighR = 15,
    CalfR = 16,
    FootR = 17,
}

pub const BONE_NAMES: [&str; BONE_COUNT] = [
    "Pelvis", "Spine_01", "Spine_02", "Chest", "Neck", "Head",
    "UpperArm_L", "Forearm_L", "Hand_L",
    "UpperArm_R", "Forearm_R", "Hand_R",
    "Thigh_L", "Calf_L", "Foot_L",
    "Thigh_R", "Calf_R", "Foot_R",
];

pub const BONE_PARENT: [Option<usize>; BONE_COUNT] = [
    None,    // 0 Pelvis
    Some(0), // 1 Spine1
    Some(1), // 2 Spine2
    Some(2), // 3 Chest
    Some(3), // 4 Neck
    Some(4), // 5 Head
    Some(3), // 6 UpperArmL
    Some(6), // 7 ForearmL
    Some(7), // 8 HandL
    Some(3), // 9 UpperArmR
    Some(9), // 10 ForearmR
    Some(10),// 11 HandR
    Some(0), // 12 ThighL
    Some(12),// 13 CalfL
    Some(13),// 14 FootL
    Some(0), // 15 ThighR
    Some(15),// 16 CalfR
    Some(16),// 17 FootR
];

/// Dragonwilds A-pose humanoid joint rest positions (cm, Z-up, front = +Y, left = +X, right = -X).
pub const BONE_REST_POS: [[f32; 3]; BONE_COUNT] = [
    [0.0, 0.0, 94.0],    // 0 Pelvis
    [0.0, -1.0, 108.0],  // 1 Spine1
    [0.0, -1.5, 124.0],  // 2 Spine2
    [0.0, -1.5, 141.0],  // 3 Chest
    [0.0, -1.0, 154.0],  // 4 Neck
    [0.0, 0.0, 165.0],   // 5 Head
    [16.0, -2.0, 143.0], // 6 UpperArmL
    [36.0, -3.0, 121.0], // 7 ForearmL
    [54.0, -1.0, 101.0], // 8 HandL
    [-16.0, -2.0, 143.0],// 9 UpperArmR
    [-36.0, -3.0, 121.0],// 10 ForearmR
    [-54.0, -1.0, 101.0],// 11 HandR
    [10.0, 0.0, 88.0],   // 12 ThighL
    [11.0, -1.0, 47.0],  // 13 CalfL
    [11.0, 1.0, 8.0],    // 14 FootL
    [-10.0, 0.0, 88.0],  // 15 ThighR
    [-11.0, -1.0, 47.0], // 16 CalfR
    [-11.0, 1.0, 8.0],   // 17 FootR
];

/// Capsule end point for each bone used for smooth automatic proximity skinning.
const BONE_CAPSULE_END: [[f32; 3]; BONE_COUNT] = [
    [0.0, 0.0, 104.0],   // Pelvis
    [0.0, -1.0, 122.0],  // Spine1
    [0.0, -1.5, 139.0],  // Spine2
    [0.0, -1.5, 153.0],  // Chest
    [0.0, -1.0, 164.0],  // Neck
    [0.0, 0.0, 195.0],   // Head (includes tall helmets)
    [35.0, -3.0, 122.0], // UpperArmL
    [53.0, -1.0, 102.0], // ForearmL
    [70.0, 0.0, 86.0],   // HandL
    [-35.0, -3.0, 122.0],// UpperArmR
    [-53.0, -1.0, 102.0],// ForearmR
    [-70.0, 0.0, 86.0],  // HandR
    [11.0, -1.0, 48.0],  // ThighL
    [11.0, 1.0, 9.0],    // CalfL
    [11.0, 14.0, 2.0],   // FootL
    [-11.0, -1.0, 48.0], // ThighR
    [-11.0, 1.0, 9.0],   // CalfR
    [-11.0, 14.0, 2.0],  // FootR
];

#[derive(Clone, Debug)]
pub struct SkinWeights {
    pub indices: Vec<[u8; 4]>,
    pub weights: Vec<[f32; 4]>,
}

fn dist_to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let l2 = ab.len_sq();
    let t = if l2 < 1e-6 { 0.0 } else { ((p - a).dot(ab) / l2).clamp(0.0, 1.0) };
    (p - (a + ab * t)).len()
}

/// Computes smooth, anatomy-aware 4-bone proximity skinning weights for any Dragonwilds body, head,
/// or Meshy/GLB/FBX armor mesh in parallel via Rayon.
pub fn compute_auto_skin(positions: &[Vec3]) -> SkinWeights {
    let pairs: Vec<([u8; 4], [f32; 4])> = positions
        .par_iter()
        .map(|&p| {
            let mut best: [(f32, u8); 4] = [(0.0, 0); 4];
            for bi in 0..BONE_COUNT {
                // Keep L/R limbs cleanly isolated across the midline so thighs/arms never cross-pull!
                let is_l = matches!(bi, 6 | 7 | 8 | 12 | 13 | 14);
                let is_r = matches!(bi, 9 | 10 | 11 | 15 | 16 | 17);
                if (is_l && p.x < -1.5) || (is_r && p.x > 1.5) {
                    continue;
                }
                // Keep arm bones from pulling torso ribs below shoulder line
                let is_arm = matches!(bi, 6 | 7 | 8 | 9 | 10 | 11);
                if is_arm && p.x.abs() < 11.0 && p.z < 136.0 {
                    continue;
                }
                let a = Vec3::from_array(BONE_REST_POS[bi]);
                let b = Vec3::from_array(BONE_CAPSULE_END[bi]);
                let mut d = dist_to_segment(p, a, b);
                // Slightly favor head/neck above Z=156 so helmets stay rigid on Head!
                if bi == 5 && p.z > 158.0 {
                    d *= 0.45;
                }
                // Smooth inverse-distance weight
                let w = 1.0 / (d * d + 12.0).powi(2);
                if w > best[3].0 {
                    best[3] = (w, bi as u8);
                    for k in (1..4).rev() {
                        if best[k].0 > best[k - 1].0 {
                            best.swap(k, k - 1);
                        }
                    }
                }
            }
            let sum: f32 = best.iter().map(|x| x.0).sum();
            if sum > 1e-12 {
                (
                    [best[0].1, best[1].1, best[2].1, best[3].1],
                    [best[0].0 / sum, best[1].0 / sum, best[2].0 / sum, best[3].0 / sum],
                )
            } else {
                ([0, 0, 0, 0], [1.0, 0.0, 0.0, 0.0])
            }
        })
        .collect();

    let mut indices = Vec::with_capacity(pairs.len());
    let mut weights = Vec::with_capacity(pairs.len());
    for (idx, w) in pairs {
        indices.push(idx);
        weights.push(w);
    }
    SkinWeights { indices, weights }
}

/// One bone's keyframed rotation/translation track (imported from glTF or procedural).
#[derive(Clone, Debug)]
pub struct BoneTrack {
    pub bone: usize,
    pub rot_times: Vec<f32>,
    /// Local delta rotation quaternions [x, y, z, w] in Dragonwilds Z-up space.
    pub rot_values: Vec<[f32; 4]>,
    pub pos_times: Vec<f32>,
    /// Pelvis/root translation offset in cm (Dragonwilds Z-up space).
    pub pos_values: Vec<Vec3>,
}

#[derive(Clone, Debug)]
pub enum AnimSource {
    RestPose,
    IdleBreathe,
    WalkCycle,
    RunSprint,
    CombatSwing,
    CrouchSneak,
    Imported(Vec<BoneTrack>),
}

#[derive(Clone, Debug)]
pub struct AnimationClip {
    pub name: String,
    pub duration: f32,
    pub source: AnimSource,
}

impl AnimationClip {
    pub fn built_ins() -> Vec<Self> {
        vec![
            Self { name: "A-Pose (Rest)".into(), duration: 1.0, source: AnimSource::RestPose },
            Self { name: "Idle Breathe".into(), duration: 3.2, source: AnimSource::IdleBreathe },
            Self { name: "Walk Cycle".into(), duration: 1.15, source: AnimSource::WalkCycle },
            Self { name: "Run / Sprint".into(), duration: 0.72, source: AnimSource::RunSprint },
            Self { name: "Combat Swing".into(), duration: 1.40, source: AnimSource::CombatSwing },
            Self { name: "Crouch / Sneak".into(), duration: 2.00, source: AnimSource::CrouchSneak },
        ]
    }

    pub fn is_rest(&self) -> bool {
        matches!(self.source, AnimSource::RestPose)
    }

    /// Evaluates local bone delta rotations & pelvis root offset at time `t_sec` (used both for playback and archiving).
    fn sample_local_pose(&self, t_sec: f32) -> ([[f32; 4]; BONE_COUNT], Vec3) {
        let mut local_rot = [[0.0f32, 0.0, 0.0, 1.0]; BONE_COUNT];
        let mut root_offset = Vec3::ZERO;
        let dur = self.duration.max(0.05);
        let phase = ((t_sec % dur) + dur) % dur;
        let u = (phase / dur) * std::f32::consts::TAU;

        match &self.source {
            AnimSource::RestPose => {}
            AnimSource::IdleBreathe => {
                let s = u.sin();
                let c = (u * 0.5).sin();
                root_offset = Vec3::new(c * 0.6, 0.0, s * 0.45);
                local_rot[1] = euler_q(s * 1.6, 0.0, c * 1.4);
                local_rot[2] = euler_q(s * 2.2, 0.0, 0.0);
                local_rot[3] = euler_q(s * 2.0, 0.0, 0.0);
                local_rot[5] = euler_q(-s * 1.8, 0.0, c * 3.5);
                local_rot[6] = euler_q(4.0, 16.0 - s * 1.8, -4.0);
                local_rot[7] = euler_q(12.0, 0.0, 14.0);
                local_rot[9] = euler_q(4.0, -16.0 + s * 1.8, 4.0);
                local_rot[10] = euler_q(12.0, 0.0, -14.0);
            }
            AnimSource::WalkCycle => {
                let s = u.sin();
                let c = u.cos();
                let bounce = (u * 2.0).cos().abs() * 2.4;
                root_offset = Vec3::new(s * 1.8, 0.0, -1.6 + bounce);
                local_rot[0] = euler_q(-3.0, s * 3.2, -s * 6.5);
                local_rot[1] = euler_q(2.0, -s * 2.0, s * 5.0);
                local_rot[2] = euler_q(2.5, 0.0, s * 6.0);
                local_rot[5] = euler_q(-2.0, 0.0, -s * 4.5);
                local_rot[6] = euler_q(-s * 26.0, 22.0, 0.0);
                local_rot[7] = euler_q(14.0 + (-s).max(0.0) * 18.0, 0.0, 12.0);
                local_rot[9] = euler_q(s * 26.0, -22.0, 0.0);
                local_rot[10] = euler_q(14.0 + s.max(0.0) * 18.0, 0.0, -12.0);
                local_rot[12] = euler_q(s * 28.0, 0.0, 0.0);
                local_rot[13] = euler_q(-((-c).max(0.0) * 44.0 + 6.0), 0.0, 0.0);
                local_rot[14] = euler_q(c * 14.0, 0.0, 0.0);
                local_rot[15] = euler_q(-s * 28.0, 0.0, 0.0);
                local_rot[16] = euler_q(-(c.max(0.0) * 44.0 + 6.0), 0.0, 0.0);
                local_rot[17] = euler_q(-c * 14.0, 0.0, 0.0);
            }
            AnimSource::RunSprint => {
                let s = u.sin();
                let c = u.cos();
                let bounce = (u * 2.0).sin().abs() * 5.5;
                root_offset = Vec3::new(s * 2.2, 2.5, -5.5 + bounce);
                local_rot[0] = euler_q(-10.0, s * 4.5, -s * 10.0);
                local_rot[1] = euler_q(-5.0, -s * 2.5, s * 8.0);
                local_rot[2] = euler_q(-4.0, 0.0, s * 9.0);
                local_rot[5] = euler_q(12.0, 0.0, -s * 6.0);
                local_rot[6] = euler_q(-s * 46.0, 26.0, 10.0);
                local_rot[7] = euler_q(52.0 + (-s).max(0.0) * 26.0, 0.0, 16.0);
                local_rot[9] = euler_q(s * 46.0, -26.0, -10.0);
                local_rot[10] = euler_q(52.0 + s.max(0.0) * 26.0, 0.0, -16.0);
                local_rot[12] = euler_q(s * 46.0 + 8.0, 0.0, 0.0);
                local_rot[13] = euler_q(-((-c).max(0.0) * 76.0 + 14.0), 0.0, 0.0);
                local_rot[14] = euler_q(c * 18.0, 0.0, 0.0);
                local_rot[15] = euler_q(-s * 46.0 + 8.0, 0.0, 0.0);
                local_rot[16] = euler_q(-(c.max(0.0) * 76.0 + 14.0), 0.0, 0.0);
                local_rot[17] = euler_q(-c * 18.0, 0.0, 0.0);
            }
            AnimSource::CombatSwing => {
                let s = u.sin();
                let swing = (u - 0.6).sin();
                root_offset = Vec3::new(0.0, 2.0, -7.5 + s * 1.5);
                local_rot[0] = euler_q(-6.0, 0.0, -14.0 + swing * 18.0);
                local_rot[1] = euler_q(-5.0, 0.0, swing * 16.0);
                local_rot[2] = euler_q(-4.0, 0.0, swing * 18.0);
                local_rot[5] = euler_q(8.0, 0.0, -swing * 18.0);
                local_rot[6] = euler_q(26.0, 14.0, 22.0);
                local_rot[7] = euler_q(48.0, 0.0, 32.0);
                local_rot[9] = euler_q(35.0 + swing * 62.0, -28.0 - swing * 18.0, -16.0 + swing * 22.0);
                local_rot[10] = euler_q(36.0 + (-swing).max(0.0) * 38.0, 0.0, -18.0);
                local_rot[12] = euler_q(22.0, -8.0, 6.0);
                local_rot[13] = euler_q(-34.0, 0.0, 0.0);
                local_rot[15] = euler_q(-16.0, 8.0, -6.0);
                local_rot[16] = euler_q(-24.0, 0.0, 0.0);
            }
            AnimSource::CrouchSneak => {
                let s = u.sin();
                let crouch = 0.72 + 0.28 * s;
                root_offset = Vec3::new(0.0, 4.0 * crouch, -30.0 * crouch);
                local_rot[0] = euler_q(-18.0 * crouch, 0.0, 0.0);
                local_rot[1] = euler_q(-8.0 * crouch, 0.0, 0.0);
                local_rot[2] = euler_q(-6.0 * crouch, 0.0, 0.0);
                local_rot[5] = euler_q(24.0 * crouch, 0.0, 0.0);
                local_rot[6] = euler_q(18.0 * crouch, 22.0, 8.0);
                local_rot[7] = euler_q(42.0 * crouch, 0.0, 18.0);
                local_rot[9] = euler_q(18.0 * crouch, -22.0, -8.0);
                local_rot[10] = euler_q(42.0 * crouch, 0.0, -18.0);
                local_rot[12] = euler_q(56.0 * crouch, -6.0, 0.0);
                local_rot[13] = euler_q(-88.0 * crouch, 0.0, 0.0);
                local_rot[14] = euler_q(32.0 * crouch, 0.0, 0.0);
                local_rot[15] = euler_q(56.0 * crouch, 6.0, 0.0);
                local_rot[16] = euler_q(-88.0 * crouch, 0.0, 0.0);
                local_rot[17] = euler_q(32.0 * crouch, 0.0, 0.0);
            }
            AnimSource::Imported(tracks) => {
                for tr in tracks {
                    if tr.bone >= BONE_COUNT {
                        continue;
                    }
                    if !tr.rot_times.is_empty() && !tr.rot_values.is_empty() {
                        local_rot[tr.bone] = sample_quat(&tr.rot_times, &tr.rot_values, phase);
                    }
                    if tr.bone == 0 && !tr.pos_times.is_empty() && !tr.pos_values.is_empty() {
                        root_offset = sample_vec3(&tr.pos_times, &tr.pos_values, phase);
                    }
                }
            }
        }
        (local_rot, root_offset)
    }

    /// Bakes any animation (imported or built-in procedural) into portable keyframe tracks for standalone archiving.
    pub fn to_portable_tracks(&self, fps: f32) -> Vec<BoneTrack> {
        if let AnimSource::Imported(tracks) = &self.source {
            return tracks.clone();
        }
        let steps = ((self.duration * fps).ceil() as usize).clamp(8, 240);
        let mut times = Vec::with_capacity(steps + 1);
        let mut rots = vec![Vec::with_capacity(steps + 1); BONE_COUNT];
        let mut root_pos = Vec::with_capacity(steps + 1);
        for s in 0..=steps {
            let t = (s as f32 / steps as f32) * self.duration;
            times.push(t);
            let (lr, ro) = self.sample_local_pose(t);
            for b in 0..BONE_COUNT {
                rots[b].push(lr[b]);
            }
            root_pos.push(ro);
        }
        let mut tracks = Vec::new();
        for b in 0..BONE_COUNT {
            let moved_rot = rots[b].iter().any(|q| (q[3] - 1.0).abs() > 1e-4 || q[0].abs() > 1e-4 || q[1].abs() > 1e-4 || q[2].abs() > 1e-4);
            let moved_pos = b == 0 && root_pos.iter().any(|p| p.len_sq() > 1e-4);
            if moved_rot || moved_pos {
                tracks.push(BoneTrack {
                    bone: b,
                    rot_times: if moved_rot { times.clone() } else { Vec::new() },
                    rot_values: if moved_rot { rots[b].clone() } else { Vec::new() },
                    pos_times: if moved_pos { times.clone() } else { Vec::new() },
                    pos_values: if moved_pos { root_pos.clone() } else { Vec::new() },
                });
            }
        }
        tracks
    }

    /// Evaluates skinning matrices `skin[i] = WorldAnim[i] * InvRest[i]` for all 18 bones at time `t`.
    pub fn evaluate_skin_matrices(&self, t_sec: f32) -> [Mat4; BONE_COUNT] {
        if self.is_rest() {
            return [Mat4::IDENTITY; BONE_COUNT];
        }
        let (local_rot, root_offset) = self.sample_local_pose(t_sec);

        // Forward kinematics in Dragonwilds Z-up space: WorldAnim[i] = ParentWorld * T(local_off) * R(local_rot)
        let mut world = [Mat4::IDENTITY; BONE_COUNT];
        for i in 0..BONE_COUNT {
            let rest = Vec3::from_array(BONE_REST_POS[i]);
            let (parent_m, local_off) = if let Some(p) = BONE_PARENT[i] {
                let prest = Vec3::from_array(BONE_REST_POS[p]);
                (world[p], rest - prest)
            } else {
                (Mat4::IDENTITY, rest + root_offset)
            };
            let local = Mat4::from_quat_trs(local_off, local_rot[i], Vec3::ONE);
            world[i] = parent_m.mul(local);
        }

        // Skin matrix: WorldAnim[i] * T(-Rest[i])
        let mut skin = [Mat4::IDENTITY; BONE_COUNT];
        for i in 0..BONE_COUNT {
            let rest = Vec3::from_array(BONE_REST_POS[i]);
            let inv_rest = Mat4::from_quat_trs(rest * -1.0, [0.0, 0.0, 0.0, 1.0], Vec3::ONE);
            skin[i] = world[i].mul(inv_rest);
        }
        skin
    }

    /// Returns live 3D world-space joint positions for rendering the X-ray Skeleton overlay!
    pub fn evaluate_joint_world_positions(&self, t_sec: f32) -> [Vec3; BONE_COUNT] {
        let skin = self.evaluate_skin_matrices(t_sec);
        let mut out = [Vec3::ZERO; BONE_COUNT];
        for i in 0..BONE_COUNT {
            out[i] = skin[i].transform_point(Vec3::from_array(BONE_REST_POS[i]));
        }
        out
    }
}

/// Applies Linear Blend Skinning (LBS) in parallel directly onto `mesh.working_pos` & `working_norm`.
pub fn apply_skin_to_mesh(mesh: &mut Mesh3D, skin: &SkinWeights, mats: &[Mat4; BONE_COUNT]) {
    if skin.indices.len() != mesh.working_pos.len() {
        return;
    }
    mesh.working_pos
        .par_iter_mut()
        .zip(mesh.working_norm.par_iter_mut())
        .enumerate()
        .for_each(|(vi, (pos, norm))| {
            let bi = skin.indices[vi];
            let bw = skin.weights[vi];
            let p = *pos;
            let n = *norm;
            let mut op = Vec3::ZERO;
            let mut on = Vec3::ZERO;
            for k in 0..4 {
                let w = bw[k];
                if w > 1e-4 {
                    let m = &mats[bi[k] as usize];
                    op += m.transform_point(p) * w;
                    on += m.transform_dir(n) * w;
                }
            }
            *pos = op;
            *norm = on.normalize_or_zero();
        });
    mesh.gpu_version += 1;
}

/// Maps Mixamo, UE5/Dragonwilds, Blender, and VRM bone names onto our 18-bone humanoid skeleton.
pub fn map_bone_name(raw: &str) -> Option<usize> {
    let s = raw
        .to_ascii_lowercase()
        .replace("mixamorig:", "")
        .replace("mixamorig_", "")
        .replace("bip01_", "")
        .replace("bip001_", "");
    let is_l = s.contains("left") || s.ends_with("_l") || s.ends_with(".l") || s.contains("_l_");
    let is_r = s.contains("right") || s.ends_with("_r") || s.ends_with(".r") || s.contains("_r_");

    if s == "hips" || s == "pelvis" || s == "root_pelvis" {
        return Some(BoneId::Pelvis as usize);
    }
    if s.contains("spine_03") || s.contains("spine2") || s.contains("upperchest") || s == "chest" {
        return Some(BoneId::Chest as usize);
    }
    if s.contains("spine_02") || s.contains("spine1") {
        return Some(BoneId::Spine2 as usize);
    }
    if s.contains("spine") {
        return Some(BoneId::Spine1 as usize);
    }
    if s.contains("neck") {
        return Some(BoneId::Neck as usize);
    }
    if s == "head" || s.ends_with("_head") || s.starts_with("head_") {
        return Some(BoneId::Head as usize);
    }
    if (s.contains("upperarm") || s.contains("upper_arm") || s.ends_with("arm")) && !s.contains("fore") && !s.contains("lower") {
        if is_l { return Some(BoneId::UpperArmL as usize); }
        if is_r { return Some(BoneId::UpperArmR as usize); }
    }
    if s.contains("forearm") || s.contains("lowerarm") || s.contains("lower_arm") {
        if is_l { return Some(BoneId::ForearmL as usize); }
        if is_r { return Some(BoneId::ForearmR as usize); }
    }
    if s.contains("hand") && !s.contains("finger") && !s.contains("thumb") && !s.contains("index") {
        if is_l { return Some(BoneId::HandL as usize); }
        if is_r { return Some(BoneId::HandR as usize); }
    }
    if s.contains("thigh") || s.contains("upleg") || s.contains("upper_leg") || s.contains("upperleg") {
        if is_l { return Some(BoneId::ThighL as usize); }
        if is_r { return Some(BoneId::ThighR as usize); }
    }
    if s.contains("calf") || s.contains("shin") || s.contains("lower_leg") || s.contains("lowerleg") || (s.ends_with("leg") && !s.contains("up")) {
        if is_l { return Some(BoneId::CalfL as usize); }
        if is_r { return Some(BoneId::CalfR as usize); }
    }
    if s.contains("foot") && !s.contains("toe") {
        if is_l { return Some(BoneId::FootL as usize); }
        if is_r { return Some(BoneId::FootR as usize); }
    }
    None
}

/// Imports skeletal animation clips from a `.glb` or `.gltf` file (Mixamo, Blender, UE5 export)
/// and retargets recognized humanoid bone tracks onto Dragonwilds Z-up space!
pub fn load_glb_animations(path: &Path) -> Result<Vec<AnimationClip>, String> {
    let bytes = fs::read(path).map_err(|e| format!("Cannot read animation file: {e}"))?;
    let (doc, bin_chunk): (Value, Vec<u8>) = if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        let mut off = 12usize;
        let mut jb: Option<&[u8]> = None;
        let mut bin = Vec::new();
        while off + 8 <= bytes.len() {
            let clen = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
            let ctype = &bytes[off + 4..off + 8];
            off += 8;
            if off + clen > bytes.len() { return Err("Truncated GLB chunk.".into()); }
            if ctype == b"JSON" { jb = Some(&bytes[off..off + clen]); }
            else if ctype == b"BIN\0" { bin = bytes[off..off + clen].to_vec(); }
            off += clen;
        }
        let doc: Value = serde_json::from_slice(jb.ok_or("GLB missing JSON.")?)
            .map_err(|e| format!("Invalid GLB JSON: {e}"))?;
        (doc, bin)
    } else {
        let doc: Value = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Invalid glTF JSON: {e}"))?;
        (doc, Vec::new())
    };

    let anims = doc
        .get("animations")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
        .ok_or("This .glb/.gltf file does not contain any animations.")?;

    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(arr) = doc.get("buffers").and_then(|v| v.as_array()) {
        for (i, b) in arr.iter().enumerate() {
            if let Some(uri) = b.get("uri").and_then(|v| v.as_str()) {
                if let Some(b64) = uri.strip_prefix("data:").and_then(|s| s.split_once(",")).map(|x| x.1) {
                    buffers.push(decode_b64_simple(b64)?);
                } else {
                    buffers.push(fs::read(base_dir.join(uri)).map_err(|e| format!("Missing buffer {uri}: {e}"))?);
                }
            } else if i == 0 && !bin_chunk.is_empty() {
                buffers.push(bin_chunk.clone());
            } else {
                buffers.push(Vec::new());
            }
        }
    } else if !bin_chunk.is_empty() {
        buffers.push(bin_chunk);
    }

    let views = doc.get("bufferViews").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let accessors = doc.get("accessors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let nodes = doc.get("nodes").and_then(|v| v.as_array()).cloned().unwrap_or_default();

    let read_floats = |acc_idx: usize, comps: usize| -> Result<Vec<f32>, String> {
        let acc = accessors.get(acc_idx).ok_or("Invalid animation accessor.")?;
        let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bvi = acc.get("bufferView").and_then(|v| v.as_u64()).ok_or("Accessor missing bufferView.")? as usize;
        let ao = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bv = views.get(bvi).ok_or("Invalid bufferView.")?;
        let bi = bv.get("buffer").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bo = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let step = if stride > 0 { stride } else { comps * 4 };
        let buf = buffers.get(bi).ok_or("Invalid buffer index.")?;
        let mut out = Vec::with_capacity(count * comps);
        for i in 0..count {
            let o = bo + ao + i * step;
            if o + comps * 4 > buf.len() { return Err("Animation accessor out of bounds.".into()); }
            for c in 0..comps {
                let f = f32::from_le_bytes(buf[o + c * 4..o + c * 4 + 4].try_into().unwrap());
                out.push(f);
            }
        }
        Ok(out)
    };

    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let mut clips = Vec::new();
    for (ai, anim) in anims.iter().enumerate() {
        let cname = anim
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| format!("{stem}: {s}"))
            .unwrap_or_else(|| if anims.len() == 1 { stem.clone() } else { format!("{stem} #{ai}") });
        let samplers = anim.get("samplers").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        let channels = anim.get("channels").and_then(|v| v.as_array()).cloned().unwrap_or_default();

        let mut tracks: Vec<BoneTrack> = Vec::new();
        let mut max_t = 0.0f32;

        for ch in &channels {
            let Some(si) = ch.get("sampler").and_then(|v| v.as_u64()) else { continue; };
            let Some(target) = ch.get("target") else { continue; };
            let Some(ni) = target.get("node").and_then(|v| v.as_u64()) else { continue; };
            let Some(path_str) = target.get("path").and_then(|v| v.as_str()) else { continue; };
            let Some(node) = nodes.get(ni as usize) else { continue; };
            let node_name = node.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let Some(bone_idx) = map_bone_name(node_name) else { continue; };
            let Some(samp) = samplers.get(si as usize) else { continue; };
            let Some(in_acc) = samp.get("input").and_then(|v| v.as_u64()) else { continue; };
            let Some(out_acc) = samp.get("output").and_then(|v| v.as_u64()) else { continue; };

            let times = read_floats(in_acc as usize, 1)?;
            if let Some(&last) = times.last() {
                max_t = max_t.max(last);
            }
            let track = if let Some(pos) = tracks.iter().position(|t| t.bone == bone_idx) {
                &mut tracks[pos]
            } else {
                tracks.push(BoneTrack {
                    bone: bone_idx,
                    rot_times: Vec::new(),
                    rot_values: Vec::new(),
                    pos_times: Vec::new(),
                    pos_values: Vec::new(),
                });
                tracks.last_mut().unwrap()
            };

            if path_str == "rotation" {
                let raw = read_floats(out_acc as usize, 4)?;
                // Node rest rotation in glTF space so we extract pure relative delta motion!
                let rest_q = node
                    .get("rotation")
                    .and_then(|v| v.as_array())
                    .filter(|a| a.len() == 4)
                    .map(|a| {
                        quat_norm([
                            a[0].as_f64().unwrap_or(0.0) as f32,
                            a[1].as_f64().unwrap_or(0.0) as f32,
                            a[2].as_f64().unwrap_or(0.0) as f32,
                            a[3].as_f64().unwrap_or(1.0) as f32,
                        ])
                    })
                    .unwrap_or_else(|| {
                        if raw.len() >= 4 { quat_norm([raw[0], raw[1], raw[2], raw[3]]) } else { [0.0, 0.0, 0.0, 1.0] }
                    });
                let rest_inv = quat_conj(rest_q);
                track.rot_times = times;
                track.rot_values = raw
                    .chunks_exact(4)
                    .map(|c| {
                        let q = quat_norm([c[0], c[1], c[2], c[3]]);
                        let dq = quat_mul(q, rest_inv);
                        // Convert glTF Y-up quaternion -> Dragonwilds Z-up: (-x, z, y, w)
                        quat_norm([-dq[0], dq[2], dq[1], dq[3]])
                    })
                    .collect();
            } else if path_str == "translation" && bone_idx == 0 {
                let raw = read_floats(out_acc as usize, 3)?;
                if raw.len() >= 3 {
                    let base = Vec3::new(-raw[0] * 100.0, raw[2] * 100.0, raw[1] * 100.0);
                    track.pos_times = times;
                    track.pos_values = raw
                        .chunks_exact(3)
                        .map(|c| Vec3::new(-c[0] * 100.0, c[2] * 100.0, c[1] * 100.0) - base)
                        .collect();
                }
            }
        }
        if !tracks.is_empty() {
            clips.push(AnimationClip {
                name: cname,
                duration: max_t.max(0.1),
                source: AnimSource::Imported(tracks),
            });
        }
    }
    if clips.is_empty() {
        return Err("Animation found, but no standard humanoid bone names (Mixamo/UE5/Blender) matched.".into());
    }
    Ok(clips)
}

fn euler_q(rx_deg: f32, ry_deg: f32, rz_deg: f32) -> [f32; 4] {
    let (sx, cx) = (rx_deg.to_radians() * 0.5).sin_cos();
    let (sy, cy) = (ry_deg.to_radians() * 0.5).sin_cos();
    let (sz, cz) = (rz_deg.to_radians() * 0.5).sin_cos();
    quat_norm([
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    ])
}

fn quat_norm(q: [f32; 4]) -> [f32; 4] {
    let l = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if l < 1e-8 { [0.0, 0.0, 0.0, 1.0] } else { [q[0] / l, q[1] / l, q[2] / l, q[3] / l] }
}

fn quat_conj(q: [f32; 4]) -> [f32; 4] {
    [-q[0], -q[1], -q[2], q[3]]
}

fn quat_mul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

fn quat_slerp(a: [f32; 4], mut b: [f32; 4], t: f32) -> [f32; 4] {
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    if dot < 0.0 {
        dot = -dot;
        b = [-b[0], -b[1], -b[2], -b[3]];
    }
    if dot > 0.9995 {
        return quat_norm([
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ]);
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let s = theta.sin();
    let w0 = ((1.0 - t) * theta).sin() / s;
    let w1 = (t * theta).sin() / s;
    quat_norm([
        a[0] * w0 + b[0] * w1,
        a[1] * w0 + b[1] * w1,
        a[2] * w0 + b[2] * w1,
        a[3] * w0 + b[3] * w1,
    ])
}

fn find_keyframe(times: &[f32], t: f32) -> (usize, usize, f32) {
    if times.len() <= 1 || t <= times[0] {
        return (0, 0, 0.0);
    }
    let last = times.len() - 1;
    if t >= times[last] {
        return (last, last, 0.0);
    }
    let i = times.partition_point(|&x| x <= t).saturating_sub(1).min(last - 1);
    let span = (times[i + 1] - times[i]).max(1e-6);
    (i, i + 1, ((t - times[i]) / span).clamp(0.0, 1.0))
}

fn sample_quat(times: &[f32], vals: &[[f32; 4]], t: f32) -> [f32; 4] {
    let (i0, i1, f) = find_keyframe(times, t);
    let a = vals[i0.min(vals.len() - 1)];
    let b = vals[i1.min(vals.len() - 1)];
    quat_slerp(a, b, f)
}

fn sample_vec3(times: &[f32], vals: &[Vec3], t: f32) -> Vec3 {
    let (i0, i1, f) = find_keyframe(times, t);
    let a = vals[i0.min(vals.len() - 1)];
    let b = vals[i1.min(vals.len() - 1)];
    a + (b - a) * f
}

fn decode_b64_simple(s: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u8;
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => return Err("Invalid base64 in glTF animation buffer.".into()),
        };
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedBoneTrack {
    pub bone: usize,
    pub rot_times: Vec<f32>,
    pub rot_values: Vec<[f32; 4]>,
    pub pos_times: Vec<f32>,
    pub pos_values: Vec<[f32; 3]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedAnimationArchive {
    pub schema: u32,
    pub name: String,
    pub duration: f32,
    pub skeleton: String,
    pub tracks: Vec<SavedBoneTrack>,
}

/// Saves any animation clip separately as a standalone `.jbmanim.json` archive file for sharing,
/// reuse across sessions, or downstream tooling!
pub fn save_animation_archive(clip: &AnimationClip, path: &Path) -> Result<(), String> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).map_err(|e| format!("Create animation dir: {e}"))?;
    }
    let tracks: Vec<SavedBoneTrack> = clip
        .to_portable_tracks(30.0)
        .into_iter()
        .map(|t| SavedBoneTrack {
            bone: t.bone,
            rot_times: t.rot_times,
            rot_values: t.rot_values,
            pos_times: t.pos_times,
            pos_values: t.pos_values.into_iter().map(|v| v.to_array()).collect(),
        })
        .collect();
    let doc = SavedAnimationArchive {
        schema: 1,
        name: clip.name.clone(),
        duration: clip.duration,
        skeleton: "Dragonwilds_18Bone_ZUp".into(),
        tracks,
    };
    let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
    fs::write(path, bytes).map_err(|e| format!("Write .jbmanim.json: {e}"))
}

/// Loads a standalone `.jbmanim.json` animation archive clip.
pub fn load_animation_archive(path: &Path) -> Result<AnimationClip, String> {
    let bytes = fs::read(path).map_err(|e| format!("Read animation archive: {e}"))?;
    let doc: SavedAnimationArchive =
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid .jbmanim.json: {e}"))?;
    let tracks: Vec<BoneTrack> = doc
        .tracks
        .into_iter()
        .filter(|t| t.bone < BONE_COUNT)
        .map(|t| BoneTrack {
            bone: t.bone,
            rot_times: t.rot_times,
            rot_values: t.rot_values,
            pos_times: t.pos_times,
            pos_values: t.pos_values.into_iter().map(Vec3::from_array).collect(),
        })
        .collect();
    Ok(AnimationClip {
        name: doc.name,
        duration: doc.duration.max(0.1),
        source: AnimSource::Imported(tracks),
    })
}

/// Scans `<AppData>/animations/*.jbmanim.json` so players' archived animations persist across sessions.
pub fn load_archived_animations_dir(dir: &Path) -> Vec<AnimationClip> {
    let mut out = Vec::new();
    let Ok(rd) = fs::read_dir(dir) else { return out; };
    let mut paths: Vec<_> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|s| s.to_ascii_lowercase().ends_with(".jbmanim.json"))
        {
            if let Ok(clip) = load_animation_archive(&p) {
                out.push(clip);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec2;
    use crate::mesh::compute_smooth_normals;
    use serde_json::json;

    #[test]
    fn glb_animation_import_and_skin_deform() {
        // Synthesize a minimal glTF animation targeting mixamorig:LeftArm
        let mut bin = Vec::new();
        for f in [0.0f32, 1.0f32] {
            bin.extend_from_slice(&f.to_le_bytes());
        }
        let q0 = [0.0f32, 0.0, 0.0, 1.0];
        let q1 = [0.0f32, 0.0, 0.3826834, 0.9238795]; // 45 deg rotation
        for q in [q0, q1] {
            for f in q { bin.extend_from_slice(&f.to_le_bytes()); }
        }
        let doc = json!({
            "asset": {"version": "2.0"},
            "nodes": [{"name": "mixamorig:LeftArm", "rotation": [0.0, 0.0, 0.0, 1.0]}],
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": [
                {"buffer": 0, "byteOffset": 0, "byteLength": 8},
                {"buffer": 0, "byteOffset": 8, "byteLength": 32}
            ],
            "accessors": [
                {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR"},
                {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"}
            ],
            "animations": [{
                "name": "WaveArm",
                "samplers": [{"input": 0, "output": 1}],
                "channels": [{"sampler": 0, "target": {"node": 0, "path": "rotation"}}]
            }]
        });
        let mut js = serde_json::to_vec(&doc).unwrap();
        while js.len() % 4 != 0 { js.push(b' '); }
        let mut glb = Vec::new();
        let total = (12 + 8 + js.len() + 8 + bin.len()) as u32;
        glb.extend_from_slice(b"glTF");
        glb.extend_from_slice(&2u32.to_le_bytes());
        glb.extend_from_slice(&total.to_le_bytes());
        glb.extend_from_slice(&(js.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"JSON");
        glb.extend_from_slice(&js);
        glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        glb.extend_from_slice(b"BIN\0");
        glb.extend_from_slice(&bin);

        let tmp = std::env::temp_dir().join("jbm_test_anim.glb");
        fs::write(&tmp, &glb).unwrap();
        let clips = load_glb_animations(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(clips.len(), 1);
        assert!(clips[0].name.contains("WaveArm"));

        let pos = vec![
            Vec3::new(36.0, 0.0, 122.0),
            Vec3::new(50.0, 0.0, 108.0),
            Vec3::new(42.0, 4.0, 116.0),
        ];
        let nrm = compute_smooth_normals(&pos, &[0, 1, 2], None);
        let mut mesh = Mesh3D::new("ArmArmor".into(), pos.clone(), nrm, vec![Vec2::ZERO; 3], vec![0, 1, 2], vec![0], vec![], vec![]);
        let skin = compute_auto_skin(&mesh.working_pos);
        let mats = clips[0].evaluate_skin_matrices(0.5);
        apply_skin_to_mesh(&mut mesh, &skin, &mats);
        assert!((mesh.working_pos[1] - pos[1]).len() > 2.0, "Expected arm vertex to animate!");
    }

    #[test]
    fn save_and_load_animation_archive_roundtrip() {
        let builtins = AnimationClip::built_ins();
        let walk = &builtins[2]; // Walk Cycle
        let tmp = std::env::temp_dir().join("jbm_test_walk.jbmanim.json");
        save_animation_archive(walk, &tmp).unwrap();
        let loaded = load_animation_archive(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);
        assert_eq!(loaded.name, walk.name);
        assert!((loaded.duration - walk.duration).abs() < 1e-4);
        let m_orig = walk.evaluate_skin_matrices(0.35);
        let m_load = loaded.evaluate_skin_matrices(0.35);
        for b in 0..BONE_COUNT {
            let p_orig = m_orig[b].transform_point(Vec3::from_array(BONE_REST_POS[b]));
            let p_load = m_load[b].transform_point(Vec3::from_array(BONE_REST_POS[b]));
            assert!((p_orig - p_load).len() < 1.2, "Bone {b} mismatch after archive roundtrip");
        }
    }
}
