use crate::armor_set::{ArmorComponent, ArmorSet, BodyAnchor};
use crate::jbm_config::JbmArmorConfig;
use crate::math::{Vec2, Vec3};
use crate::mesh::{ArmorWorkspace, MaterialData, Mesh3D, TextureData, TransformLayer, compute_smooth_normals};
use crate::renderer::StudioLighting;
use crate::smart_fit::FitStyle;
use crate::updater::APP_VERSION;
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use image::ImageEncoder;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub const PROJECT_SCHEMA: &str = "jbm-studio-project-v1";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedMaterial {
    pub name: String,
    pub base_color: [f32; 4],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_png_b64: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedFullComponent {
    pub name: String,
    pub set_group: String,
    pub visible: bool,
    pub highlight_enabled: bool,
    pub highlight_color: [f32; 3],
    pub anchor: BodyAnchor,
    #[serde(default)]
    pub source_file: Option<String>,
    #[serde(default)]
    pub source_mod_mesh_path: Option<String>,
    #[serde(default)]
    pub mirrored_x: bool,
    #[serde(default)]
    pub flipped_yz: bool,
    pub config: JbmArmorConfig,
    pub neutral: TransformLayer,
    #[serde(default)]
    pub morph_edits: HashMap<String, TransformLayer>,
    #[serde(default)]
    pub deleted_tri_indices: Vec<u32>,
    // Full embedded geometry so split, detached, cleaned, decimated & sculpted sets reload 100% identically!
    pub base_pos: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u32>,
    pub tri_materials: Vec<u32>,
    pub materials: Vec<SavedMaterial>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StudioProject {
    pub schema: String,
    pub app_version: String,
    pub set_name: String,
    pub body_mode: String,
    #[serde(default)]
    pub sliders: HashMap<String, f32>,
    #[serde(default = "default_fit_style_str")]
    pub fit_style: String,
    #[serde(default = "default_clearance")]
    pub form_clearance_cm: f32,
    #[serde(default = "default_rigidity")]
    pub arap_rigidity: f32,
    #[serde(default = "default_strength")]
    pub form_strength: f32,
    #[serde(default = "default_details")]
    pub form_preserve_details: f32,
    #[serde(default = "default_true")]
    pub skin_stop_clamp: bool,
    #[serde(default)]
    pub lighting: StudioLighting,
    #[serde(default)]
    pub show_highlight: bool,
    #[serde(default = "default_hl_str")]
    pub highlight_strength: f32,
    #[serde(default)]
    pub show_stretch_map: bool,
    #[serde(default = "default_true")]
    pub show_outline: bool,
    #[serde(default)]
    pub show_skeleton: bool,
    #[serde(default)]
    pub active_idx: Option<usize>,
    pub components: Vec<SavedFullComponent>,
}

fn default_fit_style_str() -> String { "balanced".into() }
fn default_clearance() -> f32 { 0.55 }
fn default_rigidity() -> f32 { 0.72 }
fn default_strength() -> f32 { 0.85 }
fn default_details() -> f32 { 0.85 }
fn default_hl_str() -> f32 { 0.78 }
fn default_true() -> bool { true }

pub struct ProjectCaptureState<'a> {
    pub armor_set: &'a ArmorSet,
    pub body_mode: &'a str,
    pub sliders: &'a HashMap<String, f32>,
    pub fit_style: FitStyle,
    pub form_clearance_cm: f32,
    pub arap_rigidity: f32,
    pub form_strength: f32,
    pub form_preserve_details: f32,
    pub skin_stop_clamp: bool,
    pub lighting: StudioLighting,
    pub show_highlight: bool,
    pub highlight_strength: f32,
    pub show_stretch_map: bool,
    pub show_outline: bool,
    pub show_skeleton: bool,
}

impl StudioProject {
    pub fn capture(st: ProjectCaptureState<'_>) -> Self {
        let components = st
            .armor_set
            .components
            .iter()
            .map(capture_component)
            .collect();
        let fit_style = match st.fit_style {
            FitStyle::Balanced => "balanced",
            FitStyle::RigidPlate => "rigid_plate",
            FitStyle::TightCloth => "tight_cloth",
        }
        .to_string();
        Self {
            schema: PROJECT_SCHEMA.into(),
            app_version: APP_VERSION.into(),
            set_name: st.armor_set.name.clone(),
            body_mode: st.body_mode.into(),
            sliders: st.sliders.clone(),
            fit_style,
            form_clearance_cm: st.form_clearance_cm,
            arap_rigidity: st.arap_rigidity,
            form_strength: st.form_strength,
            form_preserve_details: st.form_preserve_details,
            skin_stop_clamp: st.skin_stop_clamp,
            lighting: st.lighting,
            show_highlight: st.show_highlight,
            highlight_strength: st.highlight_strength,
            show_stretch_map: st.show_stretch_map,
            show_outline: st.show_outline,
            show_skeleton: st.show_skeleton,
            active_idx: st.armor_set.active_idx,
            components,
        }
    }

    /// Saves as gzip-compressed `.jbmproj` by default (compact & fast), or readable pretty JSON if `.json`.
    pub fn save_to_path(&self, path: &Path) -> Result<usize, String> {
        let lower = path.to_string_lossy().to_ascii_lowercase();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent).map_err(|e| format!("Create folder: {e}"))?;
            }
        }
        if lower.ends_with(".json") {
            let bytes = serde_json::to_vec_pretty(self).map_err(|e| format!("Serialize project: {e}"))?;
            fs::write(path, &bytes).map_err(|e| format!("Write project: {e}"))?;
            Ok(bytes.len())
        } else {
            let json_bytes = serde_json::to_vec(self).map_err(|e| format!("Serialize project: {e}"))?;
            let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
            enc.write_all(&json_bytes).map_err(|e| format!("Compress project: {e}"))?;
            let gz = enc.finish().map_err(|e| format!("Finish project compression: {e}"))?;
            fs::write(path, &gz).map_err(|e| format!("Write project: {e}"))?;
            Ok(gz.len())
        }
    }

    /// Loads either gzip-compressed `.jbmproj` or plain JSON `.jbmproj.json` (auto-detects magic bytes).
    pub fn load_from_path(path: &Path) -> Result<Self, String> {
        let raw = fs::read(path).map_err(|e| format!("Read project '{}': {e}", path.display()))?;
        let json_bytes = if raw.len() >= 2 && raw[0] == 0x1f && raw[1] == 0x8b {
            let mut dec = GzDecoder::new(&raw[..]);
            let mut out = Vec::new();
            dec.read_to_end(&mut out).map_err(|e| format!("Decompress project: {e}"))?;
            out
        } else {
            raw
        };
        let proj: Self = serde_json::from_slice(&json_bytes).map_err(|e| format!("Invalid .jbmproj project file: {e}"))?;
        if !proj.schema.starts_with("jbm-studio-project") {
            return Err(format!("Unsupported project schema '{}'", proj.schema));
        }
        Ok(proj)
    }

    /// Reconstructs the live `ArmorSet` (re-projecting M429/M438 morphs if `body` is available,
    /// and restoring every sculpt delta, transform, cut face, highlight color, and material texture).
    pub fn into_armor_set(
        &self,
        body_opt: Option<&Mesh3D>,
        sex: char,
        jbm_f: bool,
    ) -> ArmorSet {
        let mut set = ArmorSet::default();
        set.name = self.set_name.clone();
        for sc in &self.components {
            let pos: Vec<Vec3> = sc.base_pos.iter().map(|&a| Vec3::from_array(a)).collect();
            let uvs: Vec<Vec2> = sc.uvs.iter().map(|&a| Vec2::new(a[0], a[1])).collect();
            let norms = compute_smooth_normals(&pos, &sc.indices, None);
            let mats: Vec<MaterialData> = sc
                .materials
                .iter()
                .map(|m| MaterialData {
                    name: m.name.clone(),
                    base_color: m.base_color,
                    texture: m.texture_png_b64.as_deref().and_then(decode_png_b64),
                })
                .collect();
            let mut mesh = Mesh3D::new(
                sc.name.clone(),
                pos,
                norms,
                uvs,
                sc.indices.clone(),
                sc.tri_materials.clone(),
                mats,
                Vec::new(),
            );
            for &ti in &sc.deleted_tri_indices {
                if let Some(slot) = mesh.deleted_tris.get_mut(ti as usize) {
                    *slot = true;
                }
            }
            mesh.rebuild_bvh();
            let mut ws = ArmorWorkspace::from_mesh(mesh, sc.config.slot, sex, sc.source_mod_mesh_path.clone());
            ws.config = sc.config.clone();
            ws.neutral = sc.neutral.clone();
            ws.morph_edits = sc.morph_edits.clone();
            if let Some(body) = body_opt {
                ws.project_jbm_morphs_from_body(body, sex);
            }
            ws.evaluate(jbm_f, &self.sliders, true);

            let idx = set.add_component(
                sc.name.clone(),
                sc.anchor,
                sc.source_file.as_ref().map(PathBuf::from),
                ws,
            );
            let comp = &mut set.components[idx];
            comp.set_group = sc.set_group.clone();
            comp.visible = sc.visible;
            comp.highlight_enabled = sc.highlight_enabled;
            comp.highlight_color = sc.highlight_color;
            comp.mirrored_x = sc.mirrored_x;
            comp.flipped_yz = sc.flipped_yz;
        }
        if let Some(ai) = self.active_idx {
            if ai < set.components.len() {
                set.active_idx = Some(ai);
            }
        }
        set
    }
}

fn capture_component(c: &ArmorComponent) -> SavedFullComponent {
    let m = &c.workspace.mesh;
    let deleted_tri_indices: Vec<u32> = m
        .deleted_tris
        .iter()
        .enumerate()
        .filter_map(|(i, &d)| if d { Some(i as u32) } else { None })
        .collect();
    let materials: Vec<SavedMaterial> = m
        .materials
        .iter()
        .map(|mat| SavedMaterial {
            name: mat.name.clone(),
            base_color: mat.base_color,
            texture_png_b64: mat.texture.as_deref().and_then(encode_png_b64),
        })
        .collect();
    SavedFullComponent {
        name: c.name.clone(),
        set_group: c.set_group.clone(),
        visible: c.visible,
        highlight_enabled: c.highlight_enabled,
        highlight_color: c.highlight_color,
        anchor: c.anchor,
        source_file: c.source_file.as_ref().map(|p| p.to_string_lossy().into_owned()),
        source_mod_mesh_path: c.workspace.source_mod_mesh_path.clone(),
        mirrored_x: c.mirrored_x,
        flipped_yz: c.flipped_yz,
        config: c.workspace.config.clone(),
        neutral: c.workspace.neutral.clone(),
        morph_edits: c.workspace.morph_edits.clone(),
        deleted_tri_indices,
        base_pos: m.base_pos.iter().map(|v| v.to_array()).collect(),
        uvs: m.uvs.iter().map(|u| [u.x, u.y]).collect(),
        indices: m.indices.clone(),
        tri_materials: m.tri_materials.clone(),
        materials,
    }
}

fn encode_png_b64(tex: &TextureData) -> Option<String> {
    if tex.width == 0 || tex.height == 0 || tex.rgba.len() != (tex.width * tex.height * 4) as usize {
        return None;
    }
    let mut png = Vec::new();
    let enc = image::codecs::png::PngEncoder::new(&mut png);
    enc.write_image(&tex.rgba, tex.width, tex.height, image::ExtendedColorType::Rgba8).ok()?;
    Some(b64_encode(&png))
}

fn decode_png_b64(b64: &str) -> Option<Arc<TextureData>> {
    let png = b64_decode(b64)?;
    let img = image::load_from_memory(&png).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some(Arc::new(TextureData { width: w, height: h, rgba: img.into_raw() }))
}

const B64_TBL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn b64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64_TBL[((n >> 18) & 63) as usize] as char);
        out.push(B64_TBL[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { B64_TBL[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64_TBL[(n & 63) as usize] as char } else { '=' });
    }
    out
}

fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut rev = [255u8; 256];
    for (i, &c) in B64_TBL.iter().enumerate() {
        rev[c as usize] = i as u8;
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if bytes.len() % 4 != 0 {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let a = rev[chunk[0] as usize];
        let b = rev[chunk[1] as usize];
        if a == 255 || b == 255 { return None; }
        let c = if chunk[2] == b'=' { 0 } else { rev[chunk[2] as usize] };
        let d = if chunk[3] == b'=' { 0 } else { rev[chunk[3] as usize] };
        if (chunk[2] != b'=' && c == 255) || (chunk[3] != b'=' && d == 255) { return None; }
        let n = ((a as u32) << 18) | ((b as u32) << 12) | ((c as u32) << 6) | (d as u32);
        out.push(((n >> 16) & 0xff) as u8);
        if chunk[2] != b'=' { out.push(((n >> 8) & 0xff) as u8); }
        if chunk[3] != b'=' { out.push((n & 0xff) as u8); }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;

    #[test]
    fn lossless_project_save_and_reload_preserves_sculpt_cuts_textures_and_settings() {
        let mut set = ArmorSet::default();
        set.name = "ElvenRangerTest".into();
        let tex = Arc::new(TextureData { width: 2, height: 2, rgba: vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255] });
        let mat = MaterialData { name: "Plate".into(), base_color: [0.8, 0.7, 0.5, 1.0], texture: Some(tex) };
        let mesh = Mesh3D::new(
            "RangerTop".into(),
            vec![
                Vec3::new(-5.0, 10.0, 120.0),
                Vec3::new(5.0, 10.0, 120.0),
                Vec3::new(0.0, 11.0, 130.0),
                Vec3::new(0.0, 10.0, 110.0),
            ],
            vec![],
            vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(0.5, 1.0), Vec2::new(0.5, 0.5)],
            vec![0, 1, 2, 0, 3, 1],
            vec![0, 0],
            vec![mat],
            vec![],
        );
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);
        ws.neutral.translate = [1.5, -2.0, 3.25];
        ws.neutral.sculpt.insert(2, [0.0, 1.25, 0.5]);
        ws.mesh.deleted_tris[1] = true;
        ws.evaluate(true, &HashMap::new(), true);

        let idx = set.add_component("RangerTop".into(), BodyAnchor::DressTunic, None, ws);
        set.components[idx].highlight_color = [0.95, 0.42, 0.44];
        set.components[idx].highlight_enabled = true;

        let mut sliders = HashMap::new();
        sliders.insert("JBM_F_BreastVolume".into(), 0.75);

        let proj = StudioProject::capture(ProjectCaptureState {
            armor_set: &set,
            body_mode: "jbm_female",
            sliders: &sliders,
            fit_style: FitStyle::RigidPlate,
            form_clearance_cm: 0.65,
            arap_rigidity: 0.88,
            form_strength: 0.80,
            form_preserve_details: 0.90,
            skin_stop_clamp: true,
            lighting: StudioLighting::default(),
            show_highlight: true,
            highlight_strength: 0.82,
            show_stretch_map: false,
            show_outline: true,
            show_skeleton: true,
        });

        let tmp = std::env::temp_dir().join("jbm_studio_roundtrip_test.jbmproj");
        let sz = proj.save_to_path(&tmp).expect("save .jbmproj");
        assert!(sz > 64);

        let loaded = StudioProject::load_from_path(&tmp).expect("load .jbmproj");
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded.set_name, "ElvenRangerTest");
        assert_eq!(loaded.body_mode, "jbm_female");
        assert_eq!(loaded.fit_style, "rigid_plate");
        assert!((loaded.sliders["JBM_F_BreastVolume"] - 0.75).abs() < 1e-5);
        assert!(loaded.show_highlight && loaded.show_skeleton && loaded.skin_stop_clamp);

        let restored = loaded.into_armor_set(None, 'F', true);
        assert_eq!(restored.components.len(), 1);
        let c = &restored.components[0];
        assert_eq!(c.anchor, BodyAnchor::DressTunic);
        assert_eq!(c.highlight_color, [0.95, 0.42, 0.44]);
        assert_eq!(c.workspace.mesh.active_tri_count(), 1);
        assert!((c.workspace.neutral.translate[2] - 3.25).abs() < 1e-5);
        assert_eq!(c.workspace.neutral.sculpt.get(&2), Some(&[0.0, 1.25, 0.5]));
        let rtex = c.workspace.mesh.materials[0].texture.as_ref().expect("embedded PNG texture restored");
        assert_eq!((rtex.width, rtex.height), (2, 2));
        assert_eq!(&rtex.rgba[0..4], &[255, 0, 0, 255]);
    }
}
