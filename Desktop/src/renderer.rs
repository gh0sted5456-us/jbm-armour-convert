use crate::jbm_config::MaterialSlotConfig;
use crate::math::{Mat4, Ray, Vec3};
use crate::mesh::{Mesh3D, TextureData};
use bytemuck::{Pod, Zeroable};
use egui_wgpu::{CallbackResources, CallbackTrait, ScreenDescriptor};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use wgpu::util::DeviceExt;

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub(crate) struct GpuVertex {
    pos: [f32; 3],
    norm: [f32; 3],
    uv: [f32; 2],
    selected: f32,
    stretch: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LightPreset {
    StudioBright,
    NeutralDaylight,
    DramaticHero,
    DungeonTorch,
}

impl LightPreset {
    pub const ALL: &'static [Self] = &[
        Self::StudioBright,
        Self::NeutralDaylight,
        Self::DramaticHero,
        Self::DungeonTorch,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::StudioBright => "Studio Bright",
            Self::NeutralDaylight => "Daylight",
            Self::DramaticHero => "Dramatic Rim",
            Self::DungeonTorch => "Torchlight",
        }
    }
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize)]
pub struct StudioLighting {
    pub preset: LightPreset,
    pub exposure: f32,
    pub yaw_deg: f32,
    pub rim_boost: f32,
}

impl Default for StudioLighting {
    fn default() -> Self {
        Self {
            preset: LightPreset::StudioBright,
            exposure: 1.25,
            yaw_deg: 0.0,
            rim_boost: 1.15,
        }
    }
}

impl StudioLighting {
    fn rot_z(v: [f32; 3], deg: f32) -> [f32; 3] {
        let (s, c) = deg.to_radians().sin_cos();
        [v[0] * c - v[1] * s, v[0] * s + v[1] * c, v[2]]
    }

    pub fn clear_color(self) -> wgpu::Color {
        match self.preset {
            LightPreset::StudioBright => wgpu::Color { r: 0.036, g: 0.058, b: 0.088, a: 1.0 },
            LightPreset::NeutralDaylight => wgpu::Color { r: 0.068, g: 0.095, b: 0.130, a: 1.0 },
            LightPreset::DramaticHero => wgpu::Color { r: 0.016, g: 0.028, b: 0.048, a: 1.0 },
            LightPreset::DungeonTorch => wgpu::Color { r: 0.030, g: 0.022, b: 0.018, a: 1.0 },
        }
    }

    fn resolved(self) -> ([f32; 4], [f32; 4], [f32; 4], [f32; 4], [f32; 4], [f32; 4], [f32; 4], [f32; 4]) {
        // Linear-space 3-point + camera soft-fill studio rig (calibrated so dark armor details pop clearly!)
        let (kdir, kint, kcol, fdir, fint, fcol, cam_fill, rdir, rint, rcol, sky, gnd) = match self.preset {
            LightPreset::StudioBright => (
                [0.45, 0.80, 0.56], 1.85, [1.00, 0.97, 0.92],
                [-0.78, 0.48, 0.36], 0.85, [0.76, 0.89, 1.00],
                0.48,
                [-0.22, -0.90, 0.55], 1.25, [0.76, 0.94, 1.00],
                [0.165, 0.195, 0.235], [0.068, 0.068, 0.080],
            ),
            LightPreset::NeutralDaylight => (
                [0.35, 0.72, 0.78], 2.05, [1.00, 1.00, 0.98],
                [-0.72, 0.55, 0.45], 1.05, [0.90, 0.94, 1.00],
                0.55,
                [0.15, -0.82, 0.60], 0.80, [0.92, 0.96, 1.00],
                [0.240, 0.270, 0.310], [0.105, 0.105, 0.115],
            ),
            LightPreset::DramaticHero => (
                [0.64, 0.66, 0.48], 2.15, [1.00, 0.86, 0.64],
                [-0.82, 0.30, 0.25], 0.42, [0.42, 0.68, 0.98],
                0.28,
                [-0.35, -0.88, 0.45], 1.65, [0.36, 0.96, 0.90],
                [0.080, 0.105, 0.145], [0.032, 0.034, 0.046],
            ),
            LightPreset::DungeonTorch => (
                [0.52, 0.76, 0.42], 2.00, [1.00, 0.60, 0.28],
                [-0.75, 0.35, 0.45], 0.52, [0.44, 0.58, 0.88],
                0.34,
                [-0.20, -0.88, 0.50], 1.10, [0.96, 0.52, 0.22],
                [0.095, 0.075, 0.082], [0.048, 0.030, 0.022],
            ),
        };
        let kd = Self::rot_z(kdir, self.yaw_deg);
        let fd = Self::rot_z(fdir, self.yaw_deg);
        let rd = Self::rot_z(rdir, self.yaw_deg);
        (
            [kd[0], kd[1], kd[2], kint],
            [kcol[0], kcol[1], kcol[2], self.rim_boost],
            [fd[0], fd[1], fd[2], fint],
            [fcol[0], fcol[1], fcol[2], cam_fill],
            [rd[0], rd[1], rd[2], rint],
            [rcol[0], rcol[1], rcol[2], 0.0],
            [sky[0], sky[1], sky[2], 0.0],
            [gnd[0], gnd[1], gnd[2], 0.0],
        )
    }
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct MeshUniforms {
    mvp: [f32; 16],
    cam_pos: [f32; 4],
    base_color: [f32; 4],
    dye_color_str: [f32; 4],
    highlight_col_str: [f32; 4],
    pbr_flags: [f32; 4],
    key_dir_int: [f32; 4],
    key_col: [f32; 4],
    fill_dir_int: [f32; 4],
    fill_col: [f32; 4],
    rim_dir_int: [f32; 4],
    rim_col: [f32; 4],
    hemi_sky: [f32; 4],
    hemi_gnd: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct OutlineUniforms {
    mvp: [f32; 16],
    color: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
struct LineUniforms {
    mvp: [f32; 16],
    color: [f32; 4],
}

#[derive(Copy, Clone, Debug)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target: Vec3,
}

impl Default for Camera {
    fn default() -> Self {
        Self { yaw: 0.24, pitch: 0.05, dist: 312.0, target: Vec3::new(0.0, 0.0, 102.0) }
    }
}

impl Camera {
    pub fn eye(self) -> Vec3 {
        let (sp, cp) = self.pitch.sin_cos();
        let (sy, cy) = self.yaw.sin_cos();
        // Character faces +Y, so yaw=0 puts camera on +Y looking toward -Y
        Vec3::new(
            self.target.x + self.dist * cp * sy,
            self.target.y + self.dist * cp * cy,
            self.target.z + self.dist * sp,
        )
    }

    pub fn basis(self) -> (Vec3, Vec3, Vec3, Vec3) {
        let eye = self.eye();
        let fwd = (self.target - eye).normalize_or_zero();
        let right = Vec3::new(fwd.y, -fwd.x, 0.0).normalize_or_zero();
        let up = right.cross(fwd).normalize_or_zero();
        (eye, fwd, right, up)
    }

    pub fn view_proj(self, aspect: f32) -> Mat4 {
        let proj = Mat4::perspective_rh(38.0f32.to_radians(), aspect, 1.0, 2200.0);
        let view = Mat4::look_at_rh(self.eye(), self.target, Vec3::new(0.0, 0.0, 1.0));
        proj.mul(view)
    }

    pub fn screen_ray(self, nx: f32, ny: f32, aspect: f32) -> Ray {
        let tan_half = (38.0f32.to_radians() * 0.5).tan();
        let (eye, fwd, right, up) = self.basis();
        let dir = (fwd + right * (nx * aspect * tan_half) + up * (ny * tan_half)).normalize_or_zero();
        Ray { origin: eye, dir }
    }

    /// Projects a 3D world point into NDC `[-1..1]` (`Some((nx, ny, depth))` if in front of camera).
    pub fn project_ndc(self, world: Vec3, aspect: f32) -> Option<(f32, f32, f32)> {
        let vp = self.view_proj(aspect).m;
        let x = vp[0] * world.x + vp[4] * world.y + vp[8] * world.z + vp[12];
        let y = vp[1] * world.x + vp[5] * world.y + vp[9] * world.z + vp[13];
        let z = vp[2] * world.x + vp[6] * world.y + vp[10] * world.z + vp[14];
        let w = vp[3] * world.x + vp[7] * world.y + vp[11] * world.z + vp[15];
        if w <= 0.05 {
            return None;
        }
        Some((x / w, y / w, z / w))
    }

    pub fn frame(&mut self, preset: &str) {
        match preset.to_ascii_lowercase().as_str() {
            "full" => { self.yaw = 0.24; self.pitch = 0.05; self.dist = 312.0; self.target = Vec3::new(0.0, 0.0, 102.0); }
            "torso" => { self.yaw = 0.16; self.pitch = 0.05; self.dist = 122.0; self.target = Vec3::new(0.0, 0.0, 124.0); }
            "bust" => { self.yaw = 0.18; self.pitch = 0.04; self.dist = 92.0; self.target = Vec3::new(0.0, 0.0, 128.0); }
            "waist" => { self.yaw = 0.18; self.pitch = 0.03; self.dist = 104.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            "hips" => { self.yaw = 0.22; self.pitch = 0.03; self.dist = 112.0; self.target = Vec3::new(0.0, 0.0, 92.0); }
            "back_waist" | "back_hips" | "back_butt" => { self.yaw = std::f32::consts::PI - 0.18; self.pitch = 0.04; self.dist = 112.0; self.target = Vec3::new(0.0, 0.0, 98.0); }
            "head" => { self.yaw = 0.12; self.pitch = 0.04; self.dist = 64.0; self.target = Vec3::new(0.0, 0.0, 174.0); }
            "legs" => { self.yaw = 0.18; self.pitch = 0.05; self.dist = 148.0; self.target = Vec3::new(0.0, 0.0, 56.0); }
            "front" => { self.yaw = 0.0; self.pitch = 0.05; self.dist = 240.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            "back" => { self.yaw = std::f32::consts::PI; self.pitch = 0.05; self.dist = 240.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            "3q_front" => { self.yaw = 0.45; self.pitch = 0.06; self.dist = 220.0; self.target = Vec3::new(0.0, 0.0, 106.0); }
            "3q_back" => { self.yaw = std::f32::consts::PI - 0.48; self.pitch = 0.06; self.dist = 220.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            "side" | "left" => { self.yaw = std::f32::consts::FRAC_PI_2; self.pitch = 0.05; self.dist = 220.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            "right" => { self.yaw = -std::f32::consts::FRAC_PI_2; self.pitch = 0.05; self.dist = 220.0; self.target = Vec3::new(0.0, 0.0, 104.0); }
            _ => {}
        }
    }
}

/// CPU-side snapshot of one mesh to render, shared cheaply with the wgpu callback via `Arc`.
pub struct RenderMeshInput {
    pub key: String,
    pub version: u64,
    pub is_body: bool,
    pub is_active: bool,
    pub textured: bool,
    pub clip_tint: bool,
    pub highlight_col_str: [f32; 4],
    pub show_stretch: bool,
    pub(crate) verts: Vec<GpuVertex>,
    pub sections: Vec<RenderSection>,
    pub wire_verts: Option<Vec<[f32; 3]>>,
}

pub struct RenderSection {
    pub start_vert: u32,
    pub vert_count: u32,
    pub base_color: [f32; 4],
    pub dye_rgb: [f32; 3],
    pub dye_str: f32,
    pub metallic: f32,
    pub roughness: f32,
    pub tex_key: Option<String>,
    pub texture: Option<Arc<TextureData>>,
}

pub fn build_render_input(
    key: &str,
    mesh: &Mesh3D,
    slot_cfgs: Option<&[MaterialSlotConfig]>,
    is_body: bool,
    is_active: bool,
    textured: bool,
    clip_tint: bool,
    wireframe: bool,
    highlight_col_str: [f32; 4],
    show_stretch: bool,
) -> RenderMeshInput {
    // Group active non-deleted triangles by material index for clean batched draw calls
    let nt = mesh.indices.len() / 3;
    let mat_count = mesh.materials.len().max(1);
    let mut by_mat: Vec<Vec<usize>> = vec![Vec::new(); mat_count];
    for t in 0..nt {
        if mesh.deleted_tris[t] {
            continue;
        }
        let m = (mesh.tri_materials[t] as usize).min(mat_count - 1);
        by_mat[m].push(t);
    }
    let mut verts = Vec::with_capacity(nt * 3);
    let mut wire_verts = if wireframe { Some(Vec::with_capacity(nt * 6)) } else { None };
    let mut sections = Vec::new();
    let rigid_set: std::collections::HashSet<u32> = if !is_body && !mesh.rigid_props.is_empty() {
        mesh.rigid_props.iter().flat_map(|g| g.iter().copied()).collect()
    } else {
        std::collections::HashSet::new()
    };
    let vert_flag = |t: usize, vi: usize| -> f32 {
        if is_body {
            return 0.0;
        }
        if rigid_set.contains(&(vi as u32)) {
            2.0
        } else if mesh.selected_tris[t] {
            1.0
        } else {
            let m = mesh.masked_verts.get(vi).copied().unwrap_or(0.0);
            if m > 0.05 { -m } else { 0.0 }
        }
    };
    for (m_idx, tris) in by_mat.into_iter().enumerate() {
        if tris.is_empty() {
            continue;
        }
        let start_vert = verts.len() as u32;
        if tris.len() >= 2048 && wire_verts.is_none() {
            let chunk: Vec<[GpuVertex; 3]> = tris
                .par_iter()
                .map(|&t| {
                    let ia = mesh.indices[t * 3] as usize;
                    let ib = mesh.indices[t * 3 + 1] as usize;
                    let ic = mesh.indices[t * 3 + 2] as usize;
                    let stretch = if !is_body && show_stretch {
                        let r_perim = (mesh.base_pos[ib] - mesh.base_pos[ia]).len()
                            + (mesh.base_pos[ic] - mesh.base_pos[ib]).len()
                            + (mesh.base_pos[ia] - mesh.base_pos[ic]).len();
                        let c_perim = (mesh.working_pos[ib] - mesh.working_pos[ia]).len()
                            + (mesh.working_pos[ic] - mesh.working_pos[ib]).len()
                            + (mesh.working_pos[ia] - mesh.working_pos[ic]).len();
                        if r_perim > 1e-5 { (c_perim / r_perim) - 1.0 } else { 0.0 }
                    } else {
                        0.0
                    };
                    let mk = |vi: usize| GpuVertex {
                        pos: mesh.working_pos[vi].to_array(),
                        norm: mesh.working_norm[vi].to_array(),
                        uv: [mesh.uvs[vi].x, mesh.uvs[vi].y],
                        selected: vert_flag(t, vi),
                        stretch,
                    };
                    [mk(ia), mk(ib), mk(ic)]
                })
                .collect();
            for tri in chunk {
                verts.extend_from_slice(&tri);
            }
        } else {
            for t in tris {
                let ia = mesh.indices[t * 3] as usize;
                let ib = mesh.indices[t * 3 + 1] as usize;
                let ic = mesh.indices[t * 3 + 2] as usize;
                let stretch = if !is_body && show_stretch {
                    let r_perim = (mesh.base_pos[ib] - mesh.base_pos[ia]).len()
                        + (mesh.base_pos[ic] - mesh.base_pos[ib]).len()
                        + (mesh.base_pos[ia] - mesh.base_pos[ic]).len();
                    let c_perim = (mesh.working_pos[ib] - mesh.working_pos[ia]).len()
                        + (mesh.working_pos[ic] - mesh.working_pos[ib]).len()
                        + (mesh.working_pos[ia] - mesh.working_pos[ic]).len();
                    if r_perim > 1e-5 { (c_perim / r_perim) - 1.0 } else { 0.0 }
                } else {
                    0.0
                };
                for &vi in &[ia, ib, ic] {
                    verts.push(GpuVertex {
                        pos: mesh.working_pos[vi].to_array(),
                        norm: mesh.working_norm[vi].to_array(),
                        uv: [mesh.uvs[vi].x, mesh.uvs[vi].y],
                        selected: vert_flag(t, vi),
                        stretch,
                    });
                }
                if let Some(ref mut wv) = wire_verts {
                    let pa = mesh.working_pos[ia].to_array();
                    let pb = mesh.working_pos[ib].to_array();
                    let pc = mesh.working_pos[ic].to_array();
                    wv.extend_from_slice(&[pa, pb, pb, pc, pc, pa]);
                }
            }
        }
        let vert_count = verts.len() as u32 - start_vert;
        let mat = &mesh.materials[m_idx];
        let cfg = slot_cfgs.and_then(|s| s.get(m_idx));
        let base_color = if is_body {
            mat.base_color
        } else if textured {
            if mat.texture.is_some() { [1.0, 1.0, 1.0, 1.0] } else { cfg.map(|c| c.base_color).unwrap_or(mat.base_color) }
        } else {
            [0.64, 0.78, 0.82, 1.0]
        };
        let tex_key = mat.texture.as_ref().map(|t| {
            let mut h: u64 = 0xcbf29ce484222325 ^ ((t.width as u64) << 32) ^ (t.height as u64);
            let step = (t.rgba.len() / 64).max(1);
            for &b in t.rgba.iter().step_by(step) {
                h = (h ^ b as u64).wrapping_mul(0x100000001b3);
            }
            format!("{key}::mat{m_idx}::{h:016x}")
        });
        sections.push(RenderSection {
            start_vert,
            vert_count,
            base_color,
            dye_rgb: cfg.map(|c| c.preview_dye_rgb).unwrap_or([0.6, 0.3, 0.85]),
            dye_str: cfg.map(|c| c.preview_dye_strength).unwrap_or(0.0),
            metallic: cfg.map(|c| c.metallic).unwrap_or(if is_body { 0.08 } else { 0.35 }),
            roughness: cfg.map(|c| c.roughness).unwrap_or(if is_body { 0.65 } else { 0.45 }),
            tex_key,
            texture: mat.texture.clone(),
        });
    }
    RenderMeshInput {
        key: key.to_string(),
        version: mesh.gpu_version,
        is_body,
        is_active,
        textured,
        clip_tint,
        highlight_col_str,
        show_stretch,
        verts,
        sections,
        wire_verts,
    }
}

struct GpuSection {
    start_vert: u32,
    vert_count: u32,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
}

struct GpuMesh {
    version: u64,
    show_stretch: bool,
    vert_count: usize,
    vbuf: wgpu::Buffer,
    wire_buf: Option<(wgpu::Buffer, u32)>,
    sections: Vec<GpuSection>,
    tex_keys: Vec<Option<String>>,
}

pub struct StudioGpuState {
    target_format: wgpu::TextureFormat,
    mesh_pipeline: wgpu::RenderPipeline,
    mesh_bgl: wgpu::BindGroupLayout,
    outline_pipeline: wgpu::RenderPipeline,
    outline_active_ubuf: wgpu::Buffer,
    outline_active_bg: wgpu::BindGroup,
    outline_sub_ubuf: wgpu::Buffer,
    outline_sub_bg: wgpu::BindGroup,
    line_pipeline: wgpu::RenderPipeline,
    blit_pipeline: wgpu::RenderPipeline,
    blit_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    white_view: wgpu::TextureView,
    grid_buf: wgpu::Buffer,
    grid_verts: u32,
    grid_ubuf: wgpu::Buffer,
    grid_bg: wgpu::BindGroup,
    overlay_ubuf: wgpu::Buffer,
    overlay_bg: wgpu::BindGroup,
    wire_ubuf: wgpu::Buffer,
    wire_bg: wgpu::BindGroup,
    offscreen_size: [u32; 2],
    color_view: Option<wgpu::TextureView>,
    depth_view: Option<wgpu::TextureView>,
    blit_bg: Option<wgpu::BindGroup>,
    textures: HashMap<String, wgpu::TextureView>,
    meshes: HashMap<String, GpuMesh>,
}

impl StudioGpuState {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue, target_format: wgpu::TextureFormat) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("jbm_studio_wgsl"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
        });

        let mesh_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mesh_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let mesh_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mesh_pl"),
            bind_group_layouts: &[Some(&mesh_bgl)],
            immediate_size: 0,
        });

        let mesh_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("mesh_pipe"),
            layout: Some(&mesh_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_mesh"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GpuVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 24, shader_location: 2 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 32, shader_location: 3 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 36, shader_location: 4 },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_mesh"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let line_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("line_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let line_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("line_pl"),
            bind_group_layouts: &[Some(&line_bgl)],
            immediate_size: 0,
        });
        let outline_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("outline_pipe"),
            layout: Some(&line_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_outline"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<GpuVertex>() as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 0, shader_location: 0 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x3, offset: 12, shader_location: 1 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32x2, offset: 24, shader_location: 2 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 32, shader_location: 3 },
                        wgpu::VertexAttribute { format: wgpu::VertexFormat::Float32, offset: 36, shader_location: 4 },
                    ],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                front_face: wgpu::FrontFace::Cw,
                cull_mode: Some(wgpu::Face::Front),
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_outline"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let make_outline_bg = |label: &str| {
            let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&OutlineUniforms {
                    mvp: Mat4::IDENTITY.m,
                    color: [0.40, 0.95, 0.88, 0.90],
                    params: [0.35, 0.0, 0.0, 0.0],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &line_bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
            });
            (ubuf, bg)
        };
        let (outline_active_ubuf, outline_active_bg) = make_outline_bg("outline_active_u");
        let (outline_sub_ubuf, outline_sub_bg) = make_outline_bg("outline_sub_u");
        let line_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("line_pipe"),
            layout: Some(&line_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_line"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: 12,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    }],
                })],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::LineList,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_line"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let blit_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("blit_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let blit_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("blit_pl"),
            bind_group_layouts: &[Some(&blit_bgl)],
            immediate_size: 0,
        });
        let blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("blit_pipe"),
            layout: Some(&blit_pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_blit"),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_blit"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let white_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("white_1x1"),
            size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &white_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(4), rows_per_image: Some(1) },
            wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        );
        let white_view = white_tex.create_view(&Default::default());

        let mut gpts = Vec::<[f32; 3]>::new();
        for i in (-80..=80).step_by(20) {
            let f = i as f32;
            gpts.extend_from_slice(&[[f, -80.0, 0.0], [f, 80.0, 0.0], [-80.0, f, 0.0], [80.0, f, 0.0]]);
        }
        let grid_verts = gpts.len() as u32;
        let grid_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("grid_vb"),
            contents: bytemuck::cast_slice(&gpts),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let make_line_bg = |label: &str| {
            let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::bytes_of(&LineUniforms { mvp: Mat4::IDENTITY.m, color: [1.0; 4] }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &line_bgl,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() }],
            });
            (ubuf, bg)
        };
        let (grid_ubuf, grid_bg) = make_line_bg("grid_u");
        let (overlay_ubuf, overlay_bg) = make_line_bg("overlay_u");
        let (wire_ubuf, wire_bg) = make_line_bg("wire_u");

        Self {
            target_format,
            mesh_pipeline,
            mesh_bgl,
            outline_pipeline,
            outline_active_ubuf,
            outline_active_bg,
            outline_sub_ubuf,
            outline_sub_bg,
            line_pipeline,
            blit_pipeline,
            blit_bgl,
            sampler,
            white_view,
            grid_buf,
            grid_verts,
            grid_ubuf,
            grid_bg,
            overlay_ubuf,
            overlay_bg,
            wire_ubuf,
            wire_bg,
            offscreen_size: [0, 0],
            color_view: None,
            depth_view: None,
            blit_bg: None,
            textures: HashMap::new(),
            meshes: HashMap::new(),
        }
    }

    fn ensure_offscreen(&mut self, device: &wgpu::Device, w: u32, h: u32) {
        let w = w.max(1);
        let h = h.max(1);
        if self.offscreen_size == [w, h] && self.color_view.is_some() {
            return;
        }
        self.offscreen_size = [w, h];
        let color = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio_color"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.target_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let color_view = color.create_view(&Default::default());
        let depth = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("studio_depth"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let depth_view = depth.create_view(&Default::default());
        let blit_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("blit_bg"),
            layout: &self.blit_bgl,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&color_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            ],
        });
        self.color_view = Some(color_view);
        self.depth_view = Some(depth_view);
        self.blit_bg = Some(blit_bg);
    }

    fn ensure_texture(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, key: &str, tex: &TextureData) {
        if self.textures.contains_key(key) {
            return;
        }
        let t = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(key),
            size: wgpu::Extent3d { width: tex.width, height: tex.height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &t,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &tex.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tex.width * 4),
                rows_per_image: Some(tex.height),
            },
            wgpu::Extent3d { width: tex.width, height: tex.height, depth_or_array_layers: 1 },
        );
        self.textures.insert(key.to_string(), t.create_view(&Default::default()));
    }

    fn sync_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        input: &RenderMeshInput,
        mvp: Mat4,
        eye: Vec3,
        lighting: StudioLighting,
    ) {
        let (key_dir_int, key_col, fill_dir_int, fill_col, rim_dir_int, rim_col, mut hemi_sky, hemi_gnd) = lighting.resolved();
        hemi_sky[3] = if !input.is_body && input.show_stretch { 1.0 } else { 0.0 };
        for sec in &input.sections {
            if let (Some(k), Some(t)) = (&sec.tex_key, &sec.texture) {
                self.ensure_texture(device, queue, k, t);
            }
        }
        let cur_tex_keys: Vec<Option<String>> = input.sections.iter().map(|s| s.tex_key.clone()).collect();
        let can_fast_update = match self.meshes.get(&input.key) {
            Some(gm) => {
                gm.vert_count == input.verts.len()
                    && gm.sections.len() == input.sections.len()
                    && gm.tex_keys == cur_tex_keys
                    && (gm.wire_buf.is_some() == input.wire_verts.is_some())
            }
            None => false,
        };
        if !can_fast_update && !input.verts.is_empty() {
            let vbuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(&input.key),
                contents: bytemuck::cast_slice(&input.verts),
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            });
            let wire_buf = input.wire_verts.as_ref().filter(|v| !v.is_empty()).map(|wv| {
                (
                    device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("wire_vb"),
                        contents: bytemuck::cast_slice(wv),
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                    }),
                    wv.len() as u32,
                )
            });
            let mut sections = Vec::with_capacity(input.sections.len());
            for sec in &input.sections {
                let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("sec_u"),
                    contents: bytemuck::bytes_of(&MeshUniforms {
                        mvp: mvp.m,
                        cam_pos: [eye.x, eye.y, eye.z, lighting.exposure],
                        base_color: sec.base_color,
                        dye_color_str: [sec.dye_rgb[0], sec.dye_rgb[1], sec.dye_rgb[2], sec.dye_str],
                        highlight_col_str: input.highlight_col_str,
                        pbr_flags: [
                            sec.metallic,
                            sec.roughness,
                            if input.textured && sec.tex_key.is_some() { 1.0 } else { 0.0 },
                            if input.is_body && input.clip_tint { 1.0 } else { 0.0 },
                        ],
                        key_dir_int,
                        key_col,
                        fill_dir_int,
                        fill_col,
                        rim_dir_int,
                        rim_col,
                        hemi_sky,
                        hemi_gnd,
                    }),
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                });
                let tv = sec
                    .tex_key
                    .as_ref()
                    .and_then(|k| self.textures.get(k))
                    .unwrap_or(&self.white_view);
                let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("sec_bg"),
                    layout: &self.mesh_bgl,
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(tv) },
                        wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    ],
                });
                sections.push(GpuSection {
                    start_vert: sec.start_vert,
                    vert_count: sec.vert_count,
                    uniform_buf: ubuf,
                    bind_group: bg,
                });
            }
            self.meshes.insert(
                input.key.clone(),
                GpuMesh {
                    version: input.version,
                    show_stretch: input.show_stretch,
                    vert_count: input.verts.len(),
                    vbuf,
                    wire_buf,
                    sections,
                    tex_keys: cur_tex_keys,
                },
            );
        } else if let Some(gm) = self.meshes.get_mut(&input.key) {
            // Fast in-place GPU vertex upload when sculpting, animating, or toggling stretch map!
            if (gm.version != input.version || gm.show_stretch != input.show_stretch) && !input.verts.is_empty() {
                queue.write_buffer(&gm.vbuf, 0, bytemuck::cast_slice(&input.verts));
                if let (Some((wb, _)), Some(wv)) = (&gm.wire_buf, &input.wire_verts) {
                    if !wv.is_empty() {
                        queue.write_buffer(wb, 0, bytemuck::cast_slice(wv));
                    }
                }
                gm.version = input.version;
                gm.show_stretch = input.show_stretch;
            }
            for (gsec, sec) in gm.sections.iter().zip(input.sections.iter()) {
                let u = MeshUniforms {
                    mvp: mvp.m,
                    cam_pos: [eye.x, eye.y, eye.z, lighting.exposure],
                    base_color: sec.base_color,
                    dye_color_str: [sec.dye_rgb[0], sec.dye_rgb[1], sec.dye_rgb[2], sec.dye_str],
                    highlight_col_str: input.highlight_col_str,
                    pbr_flags: [
                        sec.metallic,
                        sec.roughness,
                        if input.textured && sec.tex_key.is_some() { 1.0 } else { 0.0 },
                        if input.is_body && input.clip_tint { 1.0 } else { 0.0 },
                    ],
                    key_dir_int,
                    key_col,
                    fill_dir_int,
                    fill_col,
                    rim_dir_int,
                    rim_col,
                    hemi_sky,
                    hemi_gnd,
                };
                queue.write_buffer(&gsec.uniform_buf, 0, bytemuck::bytes_of(&u));
            }
        }
    }
}

pub struct ViewportCallback {
    pub width_px: u32,
    pub height_px: u32,
    pub camera: Camera,
    pub lighting: StudioLighting,
    pub show_outline: bool,
    pub meshes: Vec<Arc<RenderMeshInput>>,
    pub overlay_lines: Vec<[f32; 3]>,
    pub overlay_color: [f32; 4],
}

impl CallbackTrait for ViewportCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen_descriptor: &ScreenDescriptor,
        egui_encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let Some(state) = resources.get_mut::<StudioGpuState>() else {
            return Vec::new();
        };
        state.ensure_offscreen(device, self.width_px, self.height_px);
        let aspect = self.width_px.max(1) as f32 / self.height_px.max(1) as f32;
        let mvp = self.camera.view_proj(aspect);
        let eye = self.camera.eye();

        queue.write_buffer(
            &state.grid_ubuf,
            0,
            bytemuck::bytes_of(&LineUniforms { mvp: mvp.m, color: [0.55, 0.82, 0.90, 0.16] }),
        );
        queue.write_buffer(
            &state.wire_ubuf,
            0,
            bytemuck::bytes_of(&LineUniforms { mvp: mvp.m, color: [0.55, 0.95, 0.86, 0.30] }),
        );
        queue.write_buffer(
            &state.overlay_ubuf,
            0,
            bytemuck::bytes_of(&LineUniforms { mvp: mvp.m, color: self.overlay_color }),
        );
        // Scale 3D outline thickness proportionally to camera distance so it stays ~1.5-2px sharp at any zoom!
        let active_thick = (self.camera.dist * 0.0022).clamp(0.18, 0.85);
        let sub_thick = (self.camera.dist * 0.0014).clamp(0.12, 0.55);
        queue.write_buffer(
            &state.outline_active_ubuf,
            0,
            bytemuck::bytes_of(&OutlineUniforms {
                mvp: mvp.m,
                color: [0.35, 0.96, 0.88, 0.95], // Bright Aqua-Cyan active selection outline
                params: [active_thick, 0.0, 0.0, 0.0],
            }),
        );
        queue.write_buffer(
            &state.outline_sub_ubuf,
            0,
            bytemuck::bytes_of(&OutlineUniforms {
                mvp: mvp.m,
                color: [0.94, 0.78, 0.44, 0.65], // Subtle warm-gold mesh boundary outline
                params: [sub_thick, 0.0, 0.0, 0.0],
            }),
        );

        for m in &self.meshes {
            state.sync_mesh(device, queue, m, mvp, eye, self.lighting);
        }

        let overlay_vb = if !self.overlay_lines.is_empty() {
            Some((
                device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("overlay_vb"),
                    contents: bytemuck::cast_slice(&self.overlay_lines),
                    usage: wgpu::BufferUsages::VERTEX,
                }),
                self.overlay_lines.len() as u32,
            ))
        } else {
            None
        };

        let (Some(cv), Some(dv)) = (&state.color_view, &state.depth_view) else {
            return Vec::new();
        };
        let mut rpass = egui_encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("studio_3d_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: cv,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(self.lighting.clear_color()),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: dv,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });

        // Floor grid
        rpass.set_pipeline(&state.line_pipeline);
        rpass.set_bind_group(0, &state.grid_bg, &[]);
        rpass.set_vertex_buffer(0, state.grid_buf.slice(..));
        rpass.draw(0..state.grid_verts, 0..1);

        // 3D Meshes first (writes exact depth), then silhouette outline pass around edges!
        for m in &self.meshes {
            if let Some(gm) = state.meshes.get(&m.key) {
                rpass.set_pipeline(&state.mesh_pipeline);
                rpass.set_vertex_buffer(0, gm.vbuf.slice(..));
                for sec in &gm.sections {
                    rpass.set_bind_group(0, &sec.bind_group, &[]);
                    rpass.draw(sec.start_vert..(sec.start_vert + sec.vert_count), 0..1);
                }
                if self.show_outline && !m.is_body {
                    rpass.set_pipeline(&state.outline_pipeline);
                    rpass.set_bind_group(
                        0,
                        if m.is_active { &state.outline_active_bg } else { &state.outline_sub_bg },
                        &[],
                    );
                    rpass.set_vertex_buffer(0, gm.vbuf.slice(..));
                    for sec in &gm.sections {
                        rpass.draw(sec.start_vert..(sec.start_vert + sec.vert_count), 0..1);
                    }
                }
                if let Some((ref wb, wc)) = gm.wire_buf {
                    rpass.set_pipeline(&state.line_pipeline);
                    rpass.set_bind_group(0, &state.wire_bg, &[]);
                    rpass.set_vertex_buffer(0, wb.slice(..));
                    rpass.draw(0..wc, 0..1);
                }
            }
        }

        // Brush ring / plane-cut visual guide
        if let Some((ref ob, oc)) = overlay_vb {
            rpass.set_pipeline(&state.line_pipeline);
            rpass.set_bind_group(0, &state.overlay_bg, &[]);
            rpass.set_vertex_buffer(0, ob.slice(..));
            rpass.draw(0..oc, 0..1);
        }

        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        resources: &CallbackResources,
    ) {
        let Some(state) = resources.get::<StudioGpuState>() else { return; };
        let Some(ref bg) = state.blit_bg else { return; };
        render_pass.set_pipeline(&state.blit_pipeline);
        render_pass.set_bind_group(0, bg, &[]);
        render_pass.draw(0..3, 0..1);
    }
}

/// Offscreen `wgpu` PNG renderer for Visual MCP (`studio_screenshot`) — renders crisp Front,
/// Back, Side, or 3/4 views directly on the GPU without touching or stealing the user's window!
pub fn render_offscreen_png_with_device(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    width: u32,
    height: u32,
    camera: Camera,
    lighting: StudioLighting,
    show_outline: bool,
    meshes: &[Arc<RenderMeshInput>],
    out_path: &std::path::Path,
) -> Result<(), String> {
    let w = width.clamp(128, 2048);
    let h = height.clamp(128, 2048);
    // shader.wgsl outputs sRGB-encoded gamma values directly (matching egui_wgpu Unorm swapchain)
    let fmt = wgpu::TextureFormat::Rgba8Unorm;
    let mut gpu = StudioGpuState::new(device, queue, fmt);

    let color_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("snap_color"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: fmt,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let color_view = color_tex.create_view(&Default::default());
    let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("snap_depth"),
        size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Depth32Float,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    });
    let depth_view = depth_tex.create_view(&Default::default());

    let aspect = w as f32 / h as f32;
    let mvp = camera.view_proj(aspect);
    let eye = camera.eye();
    queue.write_buffer(&gpu.grid_ubuf, 0, bytemuck::bytes_of(&LineUniforms { mvp: mvp.m, color: [0.55, 0.82, 0.90, 0.16] }));
    let active_thick = (camera.dist * 0.0022).clamp(0.18, 0.85);
    let sub_thick = (camera.dist * 0.0014).clamp(0.12, 0.55);
    queue.write_buffer(&gpu.outline_active_ubuf, 0, bytemuck::bytes_of(&OutlineUniforms { mvp: mvp.m, color: [0.35, 0.96, 0.88, 0.95], params: [active_thick, 0.0, 0.0, 0.0] }));
    queue.write_buffer(&gpu.outline_sub_ubuf, 0, bytemuck::bytes_of(&OutlineUniforms { mvp: mvp.m, color: [0.94, 0.78, 0.44, 0.65], params: [sub_thick, 0.0, 0.0, 0.0] }));

    for m in meshes {
        gpu.sync_mesh(device, queue, m, mvp, eye, lighting);
    }

    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("snap_enc") });
    {
        let mut rpass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("snap_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &color_view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations { load: wgpu::LoadOp::Clear(lighting.clear_color()), store: wgpu::StoreOp::Store },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &depth_view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
            multiview_mask: None,
        });
        rpass.set_pipeline(&gpu.line_pipeline);
        rpass.set_bind_group(0, &gpu.grid_bg, &[]);
        rpass.set_vertex_buffer(0, gpu.grid_buf.slice(..));
        rpass.draw(0..gpu.grid_verts, 0..1);
        for m in meshes {
            if let Some(gm) = gpu.meshes.get(&m.key) {
                rpass.set_pipeline(&gpu.mesh_pipeline);
                rpass.set_vertex_buffer(0, gm.vbuf.slice(..));
                for sec in &gm.sections {
                    rpass.set_bind_group(0, &sec.bind_group, &[]);
                    rpass.draw(sec.start_vert..(sec.start_vert + sec.vert_count), 0..1);
                }
                if show_outline && !m.is_body {
                    rpass.set_pipeline(&gpu.outline_pipeline);
                    rpass.set_bind_group(0, if m.is_active { &gpu.outline_active_bg } else { &gpu.outline_sub_bg }, &[]);
                    rpass.set_vertex_buffer(0, gm.vbuf.slice(..));
                    for sec in &gm.sections {
                        rpass.draw(sec.start_vert..(sec.start_vert + sec.vert_count), 0..1);
                    }
                }
            }
        }
    }

    let bytes_per_pixel = 4u32;
    let unpadded_row = w * bytes_per_pixel;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded_row = unpadded_row.div_ceil(align) * align;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("snap_readback"),
        size: (padded_row * h) as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &color_tex,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_row),
                rows_per_image: Some(h),
            },
        },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    queue.submit(Some(enc.finish()));

    let slice = readback.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); });
    let _ = device.poll(wgpu::PollType::wait_indefinitely());
    rx.recv()
        .map_err(|e| format!("GPU readback channel error: {e}"))?
        .map_err(|e| format!("GPU readback map failed: {e}"))?;

    let mapped = slice.get_mapped_range().map_err(|e| format!("GPU readback range error: {e}"))?;
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        let start = (y * padded_row) as usize;
        rgba.extend_from_slice(&mapped[start..start + unpadded_row as usize]);
    }
    drop(mapped);
    readback.unmap();

    if let Some(parent) = out_path.parent() {
        if !parent.as_os_str().is_empty() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let img = image::RgbaImage::from_raw(w, h, rgba).ok_or("Invalid RGBA image dimensions")?;
    img.save(out_path).map_err(|e| format!("Save PNG '{}': {e}", out_path.display()))
}

/// Headless convenience wrapper creating a temporary offscreen wgpu device for `--mcp` screenshot rendering.
pub fn render_offscreen_png_headless(
    width: u32,
    height: u32,
    camera: Camera,
    lighting: StudioLighting,
    show_outline: bool,
    meshes: &[Arc<RenderMeshInput>],
    out_path: &std::path::Path,
) -> Result<(), String> {
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .map_err(|e| format!("No wgpu adapter for screenshot: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))
        .map_err(|e| format!("No wgpu device for screenshot: {e}"))?;
    render_offscreen_png_with_device(&device, &queue, width, height, camera, lighting, show_outline, meshes, out_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::Vec2;

    #[test]
    fn stretch_map_detects_triangle_stretch_and_compression() {
        let base = vec![
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(10.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 10.0),
        ];
        let norms = vec![Vec3::new(0.0, 1.0, 0.0); 3];
        let mut mesh = Mesh3D::new(
            "TestPatch".into(),
            base.clone(),
            norms,
            vec![Vec2::ZERO; 3],
            vec![0, 1, 2],
            vec![0],
            vec![],
            vec![],
        );

        // Stretch 1.25x -> +25% perimeter stretch
        mesh.working_pos = base.iter().map(|&p| p * 1.25).collect();
        let stretched = build_render_input(
            "t", &mesh, None, false, true, false, false, false, [0.24, 0.88, 0.82, 0.75], true,
        );
        assert_eq!(stretched.verts.len(), 3);
        assert!(stretched.verts[0].stretch > 0.24 && stretched.verts[0].stretch < 0.26);

        // Compress 0.80x -> -20% perimeter stretch
        mesh.working_pos = base.iter().map(|&p| p * 0.80).collect();
        let compressed = build_render_input(
            "t", &mesh, None, false, true, false, false, false, [0.24, 0.88, 0.82, 0.75], true,
        );
        assert!(compressed.verts[0].stretch < -0.19 && compressed.verts[0].stretch > -0.21);
    }
}
