use crate::jbm_config::{ArmorSlot, MaterialSlotConfig};
use crate::math::{Vec2, Vec3};
use crate::mesh::{ArmorWorkspace, MaterialData, Mesh3D, SparseMorph, apply_layer_to_positions, compute_smooth_normals};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Anatomical body anchors for 1-click Meshy / 3D asset fitting on Dragonwilds characters (Z-up cm).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum BodyAnchor {
    Torso,
    DressTunic,
    Head,
    Legs,
    LeftShoulder,
    RightShoulder,
    WaistBelt,
    LeftBracer,
    RightBracer,
    LeftBoot,
    RightBoot,
    BackCape,
    FullBody,
}

impl BodyAnchor {
    pub const ALL: &'static [Self] = &[
        Self::Torso,
        Self::DressTunic,
        Self::Head,
        Self::Legs,
        Self::LeftShoulder,
        Self::RightShoulder,
        Self::WaistBelt,
        Self::LeftBracer,
        Self::RightBracer,
        Self::LeftBoot,
        Self::RightBoot,
        Self::BackCape,
        Self::FullBody,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Torso => "Chest / Cuirass",
            Self::DressTunic => "Dress / Tunic",
            Self::Head => "Head / Helmet",
            Self::Legs => "Legs / Greaves",
            Self::LeftShoulder => "L Shoulder",
            Self::RightShoulder => "R Shoulder",
            Self::WaistBelt => "Waist / Belt",
            Self::LeftBracer => "L Bracer",
            Self::RightBracer => "R Bracer",
            Self::LeftBoot => "L Boot",
            Self::RightBoot => "R Boot",
            Self::BackCape => "Back / Cape",
            Self::FullBody => "Full Body",
        }
    }

    pub fn default_slot(self) -> ArmorSlot {
        match self {
            Self::Head => ArmorSlot::Head,
            Self::Legs | Self::LeftBoot | Self::RightBoot => ArmorSlot::Legs,
            _ => ArmorSlot::Torso,
        }
    }

    pub fn mirror_lr(self) -> Self {
        match self {
            Self::LeftShoulder => Self::RightShoulder,
            Self::RightShoulder => Self::LeftShoulder,
            Self::LeftBracer => Self::RightBracer,
            Self::RightBracer => Self::LeftBracer,
            Self::LeftBoot => Self::RightBoot,
            Self::RightBoot => Self::LeftBoot,
            other => other,
        }
    }

    /// Guess best anchor from a Meshy / GLB / FBX filename!
    #[allow(dead_code)]
    pub fn infer_from_name(name: &str) -> Self {
        let s = name.to_ascii_lowercase();
        if s.contains("helm") || s.contains("head") || s.contains("hood") || s.contains("crown") || s.contains("mask") || s.contains("hat") {
            return Self::Head;
        }
        if s.contains("pauldron") || s.contains("shoulder") {
            return if s.contains("_r") || s.contains("right") { Self::RightShoulder } else { Self::LeftShoulder };
        }
        if s.contains("belt") || s.contains("waist") || s.contains("tasset") || s.contains("sash") {
            return Self::WaistBelt;
        }
        if s.contains("bracer") || s.contains("gauntlet") || s.contains("glove") || s.contains("vambrace") {
            return if s.contains("_r") || s.contains("right") { Self::RightBracer } else { Self::LeftBracer };
        }
        if s.contains("boot") || s.contains("shoe") || s.contains("sabaton") || s.contains("foot") {
            return if s.contains("_r") || s.contains("right") { Self::RightBoot } else { Self::LeftBoot };
        }
        if s.contains("cape") || s.contains("cloak") || s.contains("wings") || s.contains("backpack") {
            return Self::BackCape;
        }
        if s.contains("leg") || s.contains("pant") || s.contains("greave") || s.contains("chap") || s.contains("skirt") || s.contains("lower") {
            return Self::Legs;
        }
        Self::Torso
    }

    /// Recommended UE5 / Dragonwilds game-ready triangle budget per anatomical piece for `max_tex_dim` (512 / 1024 / 2048).
    pub fn game_tri_budget(self, max_tex_dim: u32) -> usize {
        let scale = if max_tex_dim <= 512 {
            0.60f32
        } else if max_tex_dim >= 2048 {
            1.45f32
        } else {
            1.0f32
        };
        let base: f32 = match self {
            Self::Head | Self::WaistBelt => 8_000.0,
            Self::LeftShoulder | Self::RightShoulder | Self::LeftBracer | Self::RightBracer | Self::LeftBoot | Self::RightBoot => 6_500.0,
            Self::Torso | Self::Legs | Self::BackCape => 15_000.0,
            Self::DressTunic | Self::FullBody => 18_000.0,
        };
        ((base * scale).round() as usize).clamp(2_500, 32_000)
    }

    /// Dragonwilds humanoid bounding box (cm, Z-up, front = +Y, right = -X, left = +X) for 1-click snapping.
    pub fn target_box(self, male: bool) -> (Vec3, Vec3, bool) {
        let sx = if male { 1.07 } else { 1.0 };
        match self {
            Self::Torso => (Vec3::new(-21.0 * sx, -13.0, 92.0), Vec3::new(21.0 * sx, 13.5, 154.0), false),
            Self::DressTunic => (Vec3::new(-23.0 * sx, -15.0, 34.0), Vec3::new(23.0 * sx, 15.5, 156.0), false),
            Self::Head => (Vec3::new(-12.5, -14.0, 156.0), Vec3::new(12.5, 13.0, 191.0), true),
            Self::Legs => (Vec3::new(-21.0 * sx, -13.0, 2.0), Vec3::new(21.0 * sx, 13.0, 102.0), false),
            Self::LeftShoulder => (Vec3::new(12.0 * sx, -11.0, 132.0), Vec3::new(30.0 * sx, 11.0, 154.0), true),
            Self::RightShoulder => (Vec3::new(-30.0 * sx, -11.0, 132.0), Vec3::new(-12.0 * sx, 11.0, 154.0), true),
            Self::WaistBelt => (Vec3::new(-18.5 * sx, -13.0, 88.0), Vec3::new(18.5 * sx, 13.5, 107.0), true),
            // Real Dragonwilds A-pose forearm + hand envelope (angled ~42° downward from elbow to fingertips!)
            Self::LeftBracer => (Vec3::new(38.0 * sx, -8.5, 86.0), Vec3::new(66.0 * sx, 7.5, 120.0), true),
            Self::RightBracer => (Vec3::new(-66.0 * sx, -8.5, 86.0), Vec3::new(-38.0 * sx, 7.5, 120.0), true),
            Self::LeftBoot => (Vec3::new(2.0, -9.0, 0.0), Vec3::new(19.0, 17.0, 40.0), true),
            Self::RightBoot => (Vec3::new(-19.0, -9.0, 0.0), Vec3::new(-2.0, 17.0, 40.0), true),
            Self::BackCape => (Vec3::new(-26.0 * sx, -26.0, 28.0), Vec3::new(26.0 * sx, -8.0, 152.0), false),
            Self::FullBody => (Vec3::new(-68.0, -16.0, 0.0), Vec3::new(68.0, 16.0, 186.0), false),
        }
    }
}

/// Infers a clean Armor Set name from any imported mesh/mod filename (e.g.
/// `Torva_Platebody` -> `Torva`, `SK_F_MED_BODY_BlackKnight` -> `BlackKnight`, `DragonKnight_Pauldron_L` -> `DragonKnight`).
pub fn detect_set_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    // Strip common Unreal / Meshy prefixes
    for pref in [
        "SK_F_MED_BODY_", "SK_M_MED_BODY_", "SK_F_MED_LEGS_", "SK_M_MED_LEGS_",
        "SK_F_MED_HEAD_", "SK_M_MED_HEAD_", "SK_F_MED_", "SK_M_MED_",
        "SK_F_", "SK_M_", "SM_", "MI_", "Meshy_", "meshy_",
    ] {
        if let Some(rest) = s.strip_prefix(pref) {
            s = rest.to_string();
            break;
        }
    }
    // Remove parenthetical variant tags like "(f)" or "(Mirrored)"
    if let Some(idx) = s.find('(') {
        s.truncate(idx);
    }
    let stop_words: &[&str] = &[
        "helm", "helmet", "full", "hood", "mask", "crown", "hat", "coif",
        "platebody", "chestplate", "chest", "cuirass", "body", "torso", "robe", "top", "hauberk", "tunic", "vest", "chainbody",
        "platelegs", "plateskirt", "legs", "greaves", "greave", "chaps", "pants", "skirt", "tassets", "tasset", "lower",
        "pauldron", "pauldrons", "shoulder", "shoulders", "bracer", "bracers", "gauntlet", "gauntlets", "glove", "gloves", "vambrace",
        "boot", "boots", "sabaton", "sabatons", "foot", "belt", "waist", "sash", "cape", "cloak", "wings",
        "left", "right", "l", "r", "f", "m", "copy", "mirrored", "mesh", "armor", "armour", "set",
    ];
    let tokens: Vec<&str> = s
        .split(|c: char| c == '_' || c == '-' || c == ' ' || c == '.')
        .filter(|t| !t.is_empty())
        .collect();
    let mut kept = Vec::new();
    for tok in &tokens {
        let low = tok.to_ascii_lowercase();
        if stop_words.contains(&low.as_str()) {
            continue;
        }
        kept.push(*tok);
    }
    if kept.is_empty() {
        tokens.first().copied().unwrap_or("Custom").to_string()
    } else {
        kept.join(" ")
    }
}

#[derive(Clone, Debug)]
pub struct DetectedSetSummary {
    pub name: String,
    pub component_indices: Vec<usize>,
    pub has_head: bool,
    pub has_torso: bool,
    pub has_legs: bool,
    pub total_tris: usize,
}

/// Distinct vivid highlight palette auto-assigned to imported armor components.
pub fn default_highlight_color(id: u64) -> [f32; 3] {
    const PALETTE: &[[f32; 3]] = &[
        [0.24, 0.88, 0.82], // Aqua
        [0.96, 0.74, 0.26], // Gold
        [0.95, 0.42, 0.44], // Coral Red
        [0.64, 0.46, 0.96], // Violet
        [0.36, 0.88, 0.48], // Emerald
        [0.36, 0.68, 0.98], // Sky Blue
    ];
    PALETTE[((id.saturating_sub(1)) as usize) % PALETTE.len()]
}

#[derive(Clone, Debug)]
pub struct ArmorComponent {
    pub id: u64,
    pub name: String,
    pub set_group: String,
    pub visible: bool,
    pub highlight_enabled: bool,
    pub highlight_color: [f32; 3],
    pub anchor: BodyAnchor,
    pub source_file: Option<PathBuf>,
    pub mirrored_x: bool,
    pub flipped_yz: bool,
    pub workspace: ArmorWorkspace,
}

#[derive(Clone, Debug)]
pub struct ArmorSet {
    pub name: String,
    pub components: Vec<ArmorComponent>,
    pub active_idx: Option<usize>,
    next_id: u64,
}

impl Default for ArmorSet {
    fn default() -> Self {
        Self {
            name: "CustomArmorSet".into(),
            components: Vec::new(),
            active_idx: None,
            next_id: 1,
        }
    }
}

impl ArmorSet {
    pub fn active(&self) -> Option<&ArmorComponent> {
        self.active_idx.and_then(|i| self.components.get(i))
    }

    pub fn active_mut(&mut self) -> Option<&mut ArmorComponent> {
        self.active_idx.and_then(|i| self.components.get_mut(i))
    }

    pub fn add_component(
        &mut self,
        name: String,
        anchor: BodyAnchor,
        source_file: Option<PathBuf>,
        workspace: ArmorWorkspace,
    ) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let set_group = detect_set_name(&name);
        if self.name == "CustomArmorSet" && !set_group.is_empty() && set_group != "Custom" {
            self.name = set_group.clone();
        }
        self.components.push(ArmorComponent {
            id,
            name,
            set_group,
            visible: true,
            highlight_enabled: true,
            highlight_color: default_highlight_color(id),
            anchor,
            source_file,
            mirrored_x: false,
            flipped_yz: false,
            workspace,
        });
        let idx = self.components.len() - 1;
        self.active_idx = Some(idx);
        idx
    }

    /// Groups all imported components by auto-detected Armor Set name, tracking slot completeness (Head/Torso/Legs).
    pub fn detected_sets(&self) -> Vec<DetectedSetSummary> {
        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<String, DetectedSetSummary> = HashMap::new();
        for (i, c) in self.components.iter().enumerate() {
            let key = c.set_group.to_ascii_lowercase();
            let entry = map.entry(key.clone()).or_insert_with(|| {
                order.push(key.clone());
                DetectedSetSummary {
                    name: c.set_group.clone(),
                    component_indices: Vec::new(),
                    has_head: false,
                    has_torso: false,
                    has_legs: false,
                    total_tris: 0,
                }
            });
            entry.component_indices.push(i);
            match c.workspace.config.slot {
                ArmorSlot::Head => entry.has_head = true,
                ArmorSlot::Torso => entry.has_torso = true,
                ArmorSlot::Legs => entry.has_legs = true,
            }
            if c.visible {
                entry.total_tris += c.workspace.mesh.active_tri_count();
            }
        }
        order.into_iter().filter_map(|k| map.remove(&k)).collect()
    }

    pub fn remove_component(&mut self, idx: usize) {
        if idx >= self.components.len() { return; }
        self.components.remove(idx);
        if self.components.is_empty() {
            self.active_idx = None;
        } else if let Some(cur) = self.active_idx {
            self.active_idx = Some(cur.min(self.components.len() - 1));
        }
    }

    pub fn duplicate_component(&mut self, idx: usize) -> Option<usize> {
        let src = self.components.get(idx)?.clone();
        let name = format!("{} Copy", src.name);
        let mut ws = src.workspace;
        ws.source_mod_mesh_path = None;
        let idx = self.add_component(name, src.anchor, src.source_file, ws);
        self.components[idx].mirrored_x = src.mirrored_x;
        self.components[idx].flipped_yz = src.flipped_yz;
        Some(idx)
    }

    /// Creates a perfectly X-mirrored (Left <-> Right) twin component (e.g. Left Pauldron -> Right Pauldron!).
    pub fn mirror_component_lr(&mut self, idx: usize) -> Option<usize> {
        let src = self.components.get(idx)?.clone();
        let new_anchor = src.anchor.mirror_lr();
        let new_name = if src.name.contains("_L") {
            src.name.replace("_L", "_R")
        } else if src.name.contains("_R") {
            src.name.replace("_R", "_L")
        } else if src.name.to_ascii_lowercase().contains("left") {
            src.name.replace("Left", "Right").replace("left", "right")
        } else if src.name.to_ascii_lowercase().contains("right") {
            src.name.replace("Right", "Left").replace("right", "left")
        } else {
            format!("{} (Mirrored)", src.name)
        };

        let mirrored_mesh = src.workspace.mesh.mirror_x_copy(new_name.clone());
        let mut ws = src.workspace;
        ws.mesh = mirrored_mesh;
        ws.source_mod_mesh_path = None;
        ws.config.asset_name = new_name.clone();
        ws.config.slot = new_anchor.default_slot();
        // Mirror neutral & morph transforms along X!
        ws.neutral.translate[0] = -ws.neutral.translate[0];
        ws.neutral.rotate_deg[1] = -ws.neutral.rotate_deg[1];
        ws.neutral.rotate_deg[2] = -ws.neutral.rotate_deg[2];
        for v in ws.neutral.sculpt.values_mut() { v[0] = -v[0]; }
        for l in ws.morph_edits.values_mut() {
            l.translate[0] = -l.translate[0];
            l.rotate_deg[1] = -l.rotate_deg[1];
            l.rotate_deg[2] = -l.rotate_deg[2];
            for v in l.sculpt.values_mut() { v[0] = -v[0]; }
        }
        ws.undo.clear();
        ws.redo.clear();
        let idx = self.add_component(new_name, new_anchor, src.source_file, ws);
        self.components[idx].mirrored_x = !src.mirrored_x;
        self.components[idx].flipped_yz = src.flipped_yz;
        Some(idx)
    }

    pub fn evaluate_all(&mut self, jbm_standard: bool, sliders: &HashMap<String, f32>, rebuild_bvh: bool) {
        for c in &mut self.components {
            if c.visible {
                c.workspace.evaluate(jbm_standard, sliders, rebuild_bvh);
            }
        }
    }

    pub fn total_visible_tris(&self) -> usize {
        self.components.iter().filter(|c| c.visible).map(|c| c.workspace.mesh.active_tri_count()).sum()
    }

    /// Merges all visible components assigned to a Dragonwilds equipment `slot` (`Torso`, `Legs`, or `Head`)
    /// into a single unified, vanilla-compatible `ArmorWorkspace` preserving every component's material slots,
    /// textures, JBM dye/shader parameter names, and M429/M438 morph targets!
    pub fn merge_slot(&self, slot: ArmorSlot, sex: char) -> Option<ArmorWorkspace> {
        let matching: Vec<&ArmorComponent> = self
            .components
            .iter()
            .filter(|c| c.visible && c.workspace.config.slot == slot && c.workspace.mesh.active_tri_count() > 0)
            .collect();
        if matching.is_empty() {
            return None;
        }

        let mut all_pos = Vec::<Vec3>::new();
        let mut all_uv = Vec::<Vec2>::new();
        let mut all_idx = Vec::<u32>::new();
        let mut all_tmat = Vec::<u32>::new();
        let mut all_mats = Vec::<MaterialData>::new();
        let mut all_slot_cfgs = Vec::<MaterialSlotConfig>::new();
        let mut morph_dense: HashMap<String, Vec<Vec3>> = HashMap::new();
        let mut vert_offsets = Vec::<(usize, usize)>::new();

        for comp in &matching {
            let ws = &comp.workspace;
            let base_v = all_pos.len();
            let nv = ws.mesh.base_pos.len();
            vert_offsets.push((base_v, nv));

            // Bake component's neutral transforms + sculpt into merged neutral positions
            let mut baked = ws.mesh.base_pos.clone();
            apply_layer_to_positions(
                &mut baked,
                &ws.mesh.base_pos,
                &ws.mesh.base_norm,
                ws.mesh.center,
                &ws.neutral,
                1.0,
            );
            all_pos.extend_from_slice(&baked);
            all_uv.extend_from_slice(&ws.mesh.uvs);

            let mat_base = all_mats.len() as u32;
            for (mi, mat) in ws.mesh.materials.iter().enumerate() {
                all_mats.push(mat.clone());
                let cfg = ws
                    .config
                    .material_slots
                    .get(mi)
                    .cloned()
                    .unwrap_or_else(|| MaterialSlotConfig::default_for_index(all_slot_cfgs.len(), mat.name.clone(), mat.base_color));
                all_slot_cfgs.push(cfg);
            }

            let nt = ws.mesh.indices.len() / 3;
            for t in 0..nt {
                if ws.mesh.deleted_tris[t] { continue; }
                all_idx.push(base_v as u32 + ws.mesh.indices[t * 3]);
                all_idx.push(base_v as u32 + ws.mesh.indices[t * 3 + 1]);
                all_idx.push(base_v as u32 + ws.mesh.indices[t * 3 + 2]);
                all_tmat.push(mat_base + ws.mesh.tri_materials[t]);
            }
        }

        let total_v = all_pos.len();
        for (ci, comp) in matching.iter().enumerate() {
            let ws = &comp.workspace;
            let (base_v, nv) = vert_offsets[ci];
            let mut names: Vec<String> = ws.mesh.morphs.iter().map(|m| m.name.clone()).collect();
            for k in ws.morph_edits.keys() {
                if !names.contains(k) && ws.morph_edits[k].has_effect() {
                    names.push(k.clone());
                }
            }
            for mname in names {
                let mut local = vec![Vec3::ZERO; nv];
                if let Some(&mi) = ws.mesh.morph_index.get(&mname) {
                    let sm = &ws.mesh.morphs[mi];
                    for (&vi, &dv) in sm.indices.iter().zip(sm.deltas.iter()) {
                        local[vi as usize] = Vec3::from_array(dv);
                    }
                }
                if let Some(layer) = ws.morph_edits.get(&mname) {
                    apply_layer_to_positions(
                        &mut local,
                        &ws.mesh.base_pos,
                        &ws.mesh.base_norm,
                        ws.mesh.center,
                        layer,
                        1.0,
                    );
                }
                if local.iter().any(|v| v.len_sq() > 1e-6) {
                    let entry = morph_dense.entry(mname).or_insert_with(|| vec![Vec3::ZERO; total_v]);
                    for i in 0..nv {
                        entry[base_v + i] = local[i];
                    }
                }
            }
        }

        let mut sparse_morphs: Vec<SparseMorph> = morph_dense
            .into_iter()
            .map(|(name, field)| {
                let mut indices = Vec::new();
                let mut deltas = Vec::new();
                for (i, d) in field.into_iter().enumerate() {
                    if d.len_sq() > 1e-6 {
                        indices.push(i as u32);
                        deltas.push(d.to_array());
                    }
                }
                SparseMorph { name, indices, deltas }
            })
            .collect();
        sparse_morphs.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(pos) = sparse_morphs.iter().position(|m| m.name == "JBM_F_StandardShape") {
            let std_m = sparse_morphs.remove(pos);
            sparse_morphs.insert(0, std_m);
        }

        let norm = compute_smooth_normals(&all_pos, &all_idx, None);
        let slot_tag = match slot { ArmorSlot::Head => "HEAD", ArmorSlot::Legs => "LEGS", ArmorSlot::Torso => "BODY" };
        let clean_set: String = self.name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
        let asset_name = format!("SK_{sex}_MED_{slot_tag}_{}", if clean_set.is_empty() { "CustomSet" } else { &clean_set });
        let mesh = Mesh3D::new(asset_name.clone(), all_pos, norm, all_uv, all_idx, all_tmat, all_mats, sparse_morphs);
        let mut ws = ArmorWorkspace::from_mesh(mesh, slot, sex, None);
        ws.config.asset_name = asset_name.clone();
        ws.config.target_mesh_path = format!("/Game/Mods/{}/{asset_name}", if clean_set.is_empty() { "CustomSet" } else { &clean_set });
        ws.config.material_slots = all_slot_cfgs;
        ws.config.jiggle_enabled = matching.iter().any(|c| c.workspace.config.jiggle_enabled);
        ws.config.hide_hair = matching.iter().any(|c| c.workspace.config.hide_hair);
        Some(ws)
    }

    pub fn save_project(&self, path: &Path) -> Result<(), String> {
        let comps: Vec<SavedComponent> = self
            .components
            .iter()
            .map(|c| SavedComponent {
                name: c.name.clone(),
                visible: c.visible,
                highlight_color: c.highlight_color,
                anchor: c.anchor,
                source_file: c.source_file.as_ref().map(|p| p.to_string_lossy().into_owned()),
                mirrored_x: c.mirrored_x,
                flipped_yz: c.flipped_yz,
                slot: c.workspace.config.slot,
                translate: c.workspace.neutral.translate,
                rotate_deg: c.workspace.neutral.rotate_deg,
                scale: c.workspace.neutral.scale,
                inflate: c.workspace.neutral.inflate,
                material_slots: c.workspace.config.material_slots.clone(),
                jiggle_enabled: c.workspace.config.jiggle_enabled,
                hide_hair: c.workspace.config.hide_hair,
            })
            .collect();
        let doc = SavedArmorSet { schema: 1, name: self.name.clone(), components: comps };
        let bytes = serde_json::to_vec_pretty(&doc).map_err(|e| e.to_string())?;
        fs::write(path, bytes).map_err(|e| format!("Save .jbmset.json failed: {e}"))
    }

    pub fn load_project_meta(path: &Path) -> Result<SavedArmorSet, String> {
        let bytes = fs::read(path).map_err(|e| format!("Read .jbmset.json: {e}"))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("Invalid .jbmset.json: {e}"))
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedArmorSet {
    pub schema: u32,
    pub name: String,
    pub components: Vec<SavedComponent>,
}

fn default_saved_hl() -> [f32; 3] {
    [0.24, 0.88, 0.82]
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SavedComponent {
    pub name: String,
    pub visible: bool,
    #[serde(default = "default_saved_hl")]
    pub highlight_color: [f32; 3],
    pub anchor: BodyAnchor,
    pub source_file: Option<String>,
    #[serde(default)]
    pub mirrored_x: bool,
    #[serde(default)]
    pub flipped_yz: bool,
    pub slot: ArmorSlot,
    pub translate: [f32; 3],
    pub rotate_deg: [f32; 3],
    pub scale: [f32; 3],
    pub inflate: f32,
    pub material_slots: Vec<MaterialSlotConfig>,
    pub jiggle_enabled: bool,
    pub hide_hair: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::compute_smooth_normals;

    #[test]
    fn mirror_decimate_and_merge_multi_component_set() {
        let pos = vec![
            Vec3::new(14.0, 0.0, 140.0),
            Vec3::new(26.0, 0.0, 140.0),
            Vec3::new(20.0, 6.0, 152.0),
        ];
        let nrm = compute_smooth_normals(&pos, &[0, 1, 2], None);
        let mesh = Mesh3D::new("Pauldron_L".into(), pos, nrm, vec![Vec2::ZERO; 3], vec![0, 1, 2], vec![0], vec![], vec![]);
        let ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);
        let mut set = ArmorSet::default();
        set.name = "DragonKnight".into();
        let i0 = set.add_component("Pauldron_L".into(), BodyAnchor::LeftShoulder, None, ws);
        let i1 = set.mirror_component_lr(i0).unwrap();
        assert_eq!(set.components[i1].anchor, BodyAnchor::RightShoulder);
        assert!((set.components[i1].workspace.mesh.base_pos[0].x + 14.0).abs() < 1e-4);

        let merged = set.merge_slot(ArmorSlot::Torso, 'F').unwrap();
        assert_eq!(merged.mesh.base_pos.len(), 6);
        assert_eq!(merged.mesh.active_tri_count(), 2);
        assert_eq!(merged.config.material_slots.len(), 2);
        assert_eq!(merged.config.asset_name, "SK_F_MED_BODY_DragonKnight");
    }

    #[test]
    fn decimate_reduces_dense_grid_mesh_cleanly() {
        let n = 20usize;
        let mut pos = Vec::new();
        let mut uvs = Vec::new();
        for y in 0..=n {
            for x in 0..=n {
                pos.push(Vec3::new(x as f32 * 2.0 - 20.0, 10.0, 100.0 + y as f32 * 2.0));
                uvs.push(Vec2::new(x as f32 / n as f32, y as f32 / n as f32));
            }
        }
        let mut idx = Vec::new();
        let mut tmat = Vec::new();
        for y in 0..n {
            for x in 0..n {
                let i0 = (y * (n + 1) + x) as u32;
                let i1 = i0 + 1;
                let i2 = i0 + (n + 1) as u32;
                let i3 = i2 + 1;
                idx.extend_from_slice(&[i0, i1, i3, i0, i3, i2]);
                tmat.extend_from_slice(&[0, 0]);
            }
        }
        let nrm = compute_smooth_normals(&pos, &idx, None);
        let mut mesh = Mesh3D::new("DenseMeshy".into(), pos, nrm, uvs, idx, tmat, vec![], vec![]);
        assert_eq!(mesh.active_tri_count(), 800);
        let after = mesh.decimate(200);
        assert!(after < 500 && after >= 50, "Expected decimated tris in [50..500), got {after}");
        assert_eq!(mesh.active_tri_count(), after);
        assert_eq!(mesh.uvs.len(), mesh.base_pos.len());
    }

    #[test]
    fn detect_armor_sets_from_imported_filenames() {
        assert_eq!(detect_set_name("Torva_Helm"), "Torva");
        assert_eq!(detect_set_name("Torva_Platebody"), "Torva");
        assert_eq!(detect_set_name("Torva_Platelegs"), "Torva");
        assert_eq!(detect_set_name("DragonKnight_Pauldron_L"), "DragonKnight");
        assert_eq!(detect_set_name("Bandos Chestplate"), "Bandos");
        assert_eq!(detect_set_name("Masori Mask (f)"), "Masori");
    }
}
