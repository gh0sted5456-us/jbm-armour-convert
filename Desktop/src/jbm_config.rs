use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArmorSlot {
    Torso,
    Legs,
    Head,
}

impl ArmorSlot {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Torso => "Torso",
            Self::Legs => "Legs",
            Self::Head => "Head",
        }
    }
    pub fn from_str(s: &str) -> Self {
        match s {
            "Legs" => Self::Legs,
            "Head" => Self::Head,
            _ => Self::Torso,
        }
    }
}

/// Per-material-slot JBM shader & color configuration so JBM Armor Studio can dye and
/// finish each armor region cleanly while staying 100% vanilla-compatible when JBM is absent.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MaterialSlotConfig {
    pub name: String,
    /// 0 = Locked (no dye), 1 = Primary, 2 = Secondary, 3 = Trim, 4 = Accent.
    pub dye_channel: u8,
    /// Shader vector parameter name JBM drives (e.g. "Primary Tint", "Trim Tint", "DyeTint", "JBM_ArmorTint").
    pub color_param_name: String,
    /// Optional shader scalar/texture parameter names for UE5 / JBM material binding.
    pub base_color_tex_param: String,
    pub normal_tex_param: String,
    pub orm_tex_param: String,
    pub tint_mask_tex_param: String,
    /// Default base tint RGBA (0..1) for vanilla appearance & viewport fallback.
    pub base_color: [f32; 4],
    /// PBR preview finish values.
    pub metallic: f32,
    pub roughness: f32,
    /// Live JBM Armor Studio dye test preview in the 3D viewport (does not overwrite vanilla base).
    #[serde(skip)]
    pub preview_dye_rgb: [f32; 3],
    #[serde(skip)]
    pub preview_dye_strength: f32,
}

impl MaterialSlotConfig {
    pub fn default_for_index(idx: usize, name: String, base_color: [f32; 4]) -> Self {
        let (dye_channel, color_param_name) = match idx % 4 {
            0 => (1, "Primary Tint"),
            1 => (3, "Trim Tint"),
            2 => (2, "Secondary Tint"),
            _ => (4, "Accent Tint"),
        };
        Self {
            name,
            dye_channel,
            color_param_name: color_param_name.into(),
            base_color_tex_param: "BaseColor Map".into(),
            normal_tex_param: "Normal".into(),
            orm_tex_param: "ORM Map".into(),
            tint_mask_tex_param: "TintMask".into(),
            base_color,
            metallic: 0.35,
            roughness: 0.48,
            preview_dye_rgb: [0.62, 0.31, 0.87],
            preview_dye_strength: 0.0,
        }
    }
}

/// Complete JBM armor compatibility & metadata configuration attached to an authored armor mesh.
/// Neutral geometry stays 100% vanilla-compatible; JBM morphs, jiggle, and dye parameters only
/// activate when JBM is installed in the player's game.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct JbmArmorConfig {
    pub schema: u32,
    pub asset_name: String,
    pub target_mesh_path: String,
    pub slot: ArmorSlot,
    pub sex: char,
    pub vanilla_compatible: bool,
    pub jbm_standard_shape: bool,
    pub m429_morph_rules: bool,
    pub jiggle_enabled: bool,
    pub hide_hair: bool,
    pub clearance_cm: f32,
    pub material_slots: Vec<MaterialSlotConfig>,
}

impl Default for JbmArmorConfig {
    fn default() -> Self {
        Self {
            schema: 1,
            asset_name: "SK_F_MED_BODY_CustomArmor".into(),
            target_mesh_path: "/Game/Mods/CustomArmor/SK_F_MED_BODY_CustomArmor".into(),
            slot: ArmorSlot::Torso,
            sex: 'F',
            vanilla_compatible: true,
            jbm_standard_shape: true,
            m429_morph_rules: true,
            jiggle_enabled: true,
            hide_hair: false,
            clearance_cm: 0.35,
            material_slots: Vec::new(),
        }
    }
}

pub const COMMON_COLOR_PARAMS: &[&str] = &[
    "Primary Tint",
    "Trim Tint",
    "Secondary Tint",
    "Accent Tint",
    "DyeTint",
    "Pigment",
    "TintColor",
    "Tint",
    "BaseColorTint",
    "JBM_ArmorTint",
    "JBM_ArmorTint2",
    "JBM_ArmorTint3",
    "JBM_ArmorTint4",
];
