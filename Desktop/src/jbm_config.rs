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

    /// Smartly assigns a JBM Dye Channel (0..4) and canonical UE5 shader color parameter name
    /// from the material name & any detected `VectorParameterValues` parameter on the cooked asset.
    pub fn auto_assign_jbm_dye(&mut self, idx: usize, detected_param: Option<&str>) {
        let low = self.name.to_ascii_lowercase();
        if low.contains("skin")
            || low.contains("body")
            || low.contains("face")
            || low.contains("hair")
            || low.contains("eye")
        {
            self.dye_channel = 0;
            if let Some(p) = detected_param.filter(|s| !s.is_empty()) {
                self.color_param_name = p.to_string();
            }
            return;
        }
        let (ch, default_param) = if low.contains("trim")
            || low.contains("gold")
            || low.contains("buckle")
            || low.contains("clasp")
            || low.contains("rivet")
            || low.contains("border")
            || low.contains("filigree")
            || low.contains("ornament")
        {
            (3, "Trim Tint")
        } else if low.contains("gem")
            || low.contains("jewel")
            || low.contains("glow")
            || low.contains("emissive")
            || low.contains("accent")
            || low.contains("crest")
            || low.contains("emblem")
            || low.contains("feather")
            || low.contains("leaf")
            || low.contains("ruby")
        {
            (4, "Accent Tint")
        } else if low.contains("secondary")
            || low.contains("strap")
            || low.contains("belt")
            || low.contains("cloth")
            || low.contains("fabric")
            || low.contains("lining")
            || low.contains("under")
            || low.contains("inner")
            || low.contains("cape")
            || low.contains("cloak")
        {
            (2, "Secondary Tint")
        } else {
            match idx % 4 {
                0 => (1, "Primary Tint"),
                1 => (3, "Trim Tint"),
                2 => (2, "Secondary Tint"),
                _ => (4, "Accent Tint"),
            }
        };
        self.dye_channel = ch;
        self.color_param_name = detected_param
            .filter(|s| !s.is_empty())
            .unwrap_or(default_param)
            .to_string();
    }
}

/// Live 4-channel JBM Dye Palette preset for instant Armor Studio visual testing.
#[derive(Clone, Copy, Debug)]
pub struct JbmDyePalette {
    pub name: &'static str,
    pub strength: f32,
    /// RGB colors for Channels 1 (Primary), 2 (Secondary), 3 (Trim), 4 (Accent).
    pub channels: [[f32; 3]; 4],
}

pub const JBM_DYE_PALETTES: &[JbmDyePalette] = &[
    JbmDyePalette {
        name: "Vanilla (Off)",
        strength: 0.0,
        channels: [[1.0, 1.0, 1.0]; 4],
    },
    JbmDyePalette {
        name: "Royal Amethyst",
        strength: 0.78,
        channels: [
            [0.44, 0.20, 0.68],
            [0.18, 0.14, 0.28],
            [0.92, 0.74, 0.28],
            [0.88, 0.28, 0.56],
        ],
    },
    JbmDyePalette {
        name: "Emerald Ranger",
        strength: 0.78,
        channels: [
            [0.16, 0.48, 0.28],
            [0.36, 0.25, 0.16],
            [0.82, 0.68, 0.34],
            [0.45, 0.88, 0.42],
        ],
    },
    JbmDyePalette {
        name: "Crimson Knight",
        strength: 0.80,
        channels: [
            [0.64, 0.12, 0.16],
            [0.16, 0.15, 0.18],
            [0.90, 0.76, 0.36],
            [0.96, 0.38, 0.18],
        ],
    },
    JbmDyePalette {
        name: "Obsidian Gold",
        strength: 0.82,
        channels: [
            [0.13, 0.14, 0.18],
            [0.24, 0.20, 0.26],
            [0.96, 0.78, 0.30],
            [0.24, 0.86, 0.88],
        ],
    },
    JbmDyePalette {
        name: "Frost Silver",
        strength: 0.76,
        channels: [
            [0.74, 0.82, 0.90],
            [0.24, 0.38, 0.56],
            [0.92, 0.95, 1.00],
            [0.36, 0.88, 0.98],
        ],
    },
];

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
