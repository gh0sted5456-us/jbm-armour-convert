use crate::smart_fit::FitStyle;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::path::Path;

/// A portable, shareable, deterministic JBM Armour Studio fitting recipe (`.jbmscript.json`).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FitScript {
    #[serde(default = "default_schema")]
    pub schema: u32,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub steps: Vec<ScriptStep>,
}

fn default_schema() -> u32 {
    1
}

fn default_clearance() -> f32 {
    0.55
}

fn default_rigidity() -> f32 {
    0.68
}

fn default_conform() -> f32 {
    0.55
}

fn default_details() -> f32 {
    0.88
}

fn default_iters() -> usize {
    4
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum ScriptStep {
    ImportMesh {
        path: String,
    },
    SelectPiece {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        index: Option<usize>,
    },
    SetAnchor {
        anchor: String,
    },
    SplitParts,
    Transform {
        #[serde(default)]
        translate: Option<[f32; 3]>,
        #[serde(default)]
        rotate_deg: Option<[f32; 3]>,
        #[serde(default)]
        scale: Option<[f32; 3]>,
        #[serde(default)]
        inflate: Option<f32>,
    },
    SmartFit {
        #[serde(default)]
        style: Option<String>,
        #[serde(default = "default_clearance")]
        clearance_cm: f32,
        #[serde(default = "default_true")]
        conform: bool,
        #[serde(default)]
        fit_all: bool,
    },
    ConformArap {
        #[serde(default = "default_clearance")]
        clearance_cm: f32,
        #[serde(default = "default_rigidity")]
        rigidity: f32,
        #[serde(default = "default_conform")]
        conform_strength: f32,
        #[serde(default = "default_details")]
        preserve_details: f32,
        #[serde(default = "default_iters")]
        iterations: usize,
        #[serde(default)]
        fit_all: bool,
    },
    RestoreDetails {
        #[serde(default = "default_details")]
        amount: f32,
    },
    SetMorphPreset {
        preset: String,
    },
    SetMorphSlider {
        name: String,
        value: f32,
    },
    SetView {
        #[serde(default)]
        camera: Option<String>,
        #[serde(default)]
        highlight: Option<bool>,
        #[serde(default)]
        stretch_map: Option<bool>,
        #[serde(default)]
        outline: Option<bool>,
        #[serde(default)]
        skeleton: Option<bool>,
        #[serde(default)]
        body_mode: Option<String>,
    },
    ExportGlb {
        out_path: String,
        #[serde(default = "default_true")]
        sidecar_textures: bool,
    },
}

#[allow(dead_code)]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScriptRunLog {
    pub script_name: String,
    pub steps_ok: usize,
    pub steps_total: usize,
    pub logs: Vec<String>,
    pub final_diagnostics: Option<Value>,
}

/// Built-in AAA fitting scripts ready to run in 1 click or edit live in the Studio Script Editor.
pub fn builtin_scripts() -> Vec<FitScript> {
    vec![
        FitScript {
            schema: 1,
            name: "AAA Warp-Free Full Fit".into(),
            description: "Orients, scales, runs Multi-Slice Z-Cage + ARAP edge-preserving conform across every piece, restores crisp relief, projects M429/M438 morphs, and enables Stretch Map to verify low warp.".into(),
            steps: vec![
                ScriptStep::SmartFit {
                    style: Some("balanced".into()),
                    clearance_cm: 0.55,
                    conform: true,
                    fit_all: true,
                },
                ScriptStep::ConformArap {
                    clearance_cm: 0.55,
                    rigidity: 0.72,
                    conform_strength: 0.40,
                    preserve_details: 0.90,
                    iterations: 4,
                    fit_all: true,
                },
                ScriptStep::SetView {
                    camera: Some("full".into()),
                    highlight: Some(false),
                    stretch_map: Some(true),
                    outline: Some(true),
                    skeleton: None,
                    body_mode: None,
                },
            ],
        },
        FitScript {
            schema: 1,
            name: "Rigid Plate Armor Fit".into(),
            description: "High-rigidity fit for steel/Torva/plate armor: locks hard plates & spikes against collapse while aligning to the body silhouette and pushing out all skin clipping.".into(),
            steps: vec![
                ScriptStep::SmartFit {
                    style: Some("rigid_plate".into()),
                    clearance_cm: 0.70,
                    conform: true,
                    fit_all: true,
                },
                ScriptStep::RestoreDetails { amount: 0.92 },
            ],
        },
        FitScript {
            schema: 1,
            name: "Tight Cloth / Bodysuit Conform".into(),
            description: "Snug body-hugging fit for tunics, robes, and leather armor with ARAP stretch regularization to minimize polygon warping.".into(),
            steps: vec![
                ScriptStep::SmartFit {
                    style: Some("tight_cloth".into()),
                    clearance_cm: 0.35,
                    conform: true,
                    fit_all: true,
                },
                ScriptStep::ConformArap {
                    clearance_cm: 0.35,
                    rigidity: 0.38,
                    conform_strength: 0.75,
                    preserve_details: 0.80,
                    iterations: 5,
                    fit_all: true,
                },
            ],
        },
        FitScript {
            schema: 1,
            name: "Split Combined Set & Smart Fit".into(),
            description: "Automatically splits a single combined full-body armor mesh into selectable Helmet / Torso / Legs / Pauldron parts, then runs Warp-Free Smart Fit on every piece.".into(),
            steps: vec![
                ScriptStep::SplitParts,
                ScriptStep::SmartFit {
                    style: Some("balanced".into()),
                    clearance_cm: 0.55,
                    conform: true,
                    fit_all: true,
                },
                ScriptStep::SetView {
                    camera: Some("full".into()),
                    highlight: Some(true),
                    stretch_map: Some(false),
                    outline: Some(true),
                    skeleton: None,
                    body_mode: None,
                },
            ],
        },
        FitScript {
            schema: 1,
            name: "Curvy Morph Stress-Test (Stretch Map)".into(),
            description: "Switches to JBM Female Curvy morph preset and activates Highlight + Stretch Map so you can inspect morph stretch & compression across the entire set.".into(),
            steps: vec![
                ScriptStep::SetView {
                    camera: Some("full".into()),
                    highlight: Some(true),
                    stretch_map: Some(true),
                    outline: Some(true),
                    skeleton: None,
                    body_mode: Some("jbm_female".into()),
                },
                ScriptStep::SetMorphPreset { preset: "Curvy".into() },
            ],
        },
    ]
}

pub fn parse_script_json(src: &str) -> Result<FitScript, String> {
    serde_json::from_str::<FitScript>(src).map_err(|e| format!("Invalid script JSON: {e}"))
}

pub fn load_script_file(path: &Path) -> Result<FitScript, String> {
    let txt = fs::read_to_string(path).map_err(|e| format!("Read script {}: {e}", path.display()))?;
    parse_script_json(&txt)
}

pub fn save_script_file(script: &FitScript, path: &Path) -> Result<(), String> {
    let txt = serde_json::to_string_pretty(script).map_err(|e| format!("Serialize script: {e}"))?;
    fs::write(path, txt).map_err(|e| format!("Write script {}: {e}", path.display()))
}

pub fn parse_style(opt: Option<&str>) -> FitStyle {
    opt.map(FitStyle::from_str).unwrap_or(FitStyle::Balanced)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_scripts_roundtrip_cleanly() {
        let scripts = builtin_scripts();
        assert!(scripts.len() >= 4);
        for s in scripts {
            let txt = serde_json::to_string_pretty(&s).unwrap();
            let back = parse_script_json(&txt).unwrap();
            assert_eq!(back.name, s.name);
            assert_eq!(back.steps.len(), s.steps.len());
        }
    }
}
