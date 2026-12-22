use crate::armor_set::BodyAnchor;
use crate::mcp_bridge;
use crate::smart_fit::FitStyle;

/// Parsed interactive Studio `Cmd>` command for rapid geometry cleanup, fitting,
/// selection operations, viewport control, and saving/loading projects.
#[derive(Clone, Debug, PartialEq)]
pub enum StudioCommand {
    Help,
    List,
    Select(String),
    Clean { remove_tiny_islands: bool, all: bool },
    CleanClip { all: bool, clearance_cm: Option<f32> },
    StripInnerWall,
    Polish { all: bool },
    ReplaceMesh(String),
    ReloadMesh,
    DeleteSelected,
    KeepSelected,
    DetachSelected { name: Option<String> },
    RestoreCut,
    GrowSelection,
    InvertSelection,
    ClearSelection,
    PinRigid,
    ClearRigid,
    ClearMask,
    InvertMask,
    BlurMask,
    Screenshot { view: String, path: Option<String> },
    SelectBand { z_min: f32, z_max: f32 },
    RegionEdit { raise_z: f32, shrink_cm: f32, scale_xy: f32, feather_cm: f32 },
    SlicePlane { axis: usize, pos: f32, mode: String },
    SmartFit { style: Option<FitStyle>, all: bool },
    Arap { rigidity: Option<f32>, clearance_cm: Option<f32>, all: bool },
    FormShape,
    RestoreDetails,
    Snap(BodyAnchor),
    Decimate(usize),
    OptimizeBudget { max_tex_dim: u32, decimate: bool, all: bool },
    StickToBody { all: bool },
    SplitParts,
    Bake,
    Mirror,
    CenterX,
    Upright,
    Move([f32; 3]),
    Rotate([f32; 3]),
    Scale([f32; 3]),
    Inflate(f32),
    BodyMode(String),
    MorphPreset(String),
    SetToggle { key: String, val: Option<bool> },
    Camera(String),
    Measure,
    Save { path: Option<String> },
    Load(String),
    Export(String),
    Undo,
    Redo,
    ClearAll,
}

pub const CMD_HELP_TEXT: &str = "\
MASK/PIN: pin-rigid · clear-rigid · blur-mask · invert-mask · clear-mask · screenshot <front|back|side|3q_back> [path.png]
SLICE:    slice-split <x|y|z> <cm> · slice-below <x|y|z> <cm> · slice-above <x|y|z> <cm>
REGION:   select-band <z1> <z2> · raise-sel <cm> [feather] · shrink-sel <cm> [feather] · scale-sel <f> [feather]
CLEANUP:  clean [all] · strip-inner · clean-clip [all] [cm] · polish [all] · decimate <tris> · budget [512|1024|2048] [all] · split
UPDATE:   replace <path.glb|.fbx|.zip> · reload · smart-fit [balanced|rigid|cloth] [all] · stick [all] · arap · snap <anchor>
SELECT:   del | delete-sel · keep-sel · detach [name] · grow-sel · invert-sel · clear-sel · restore-cut
EDIT:     move <x> <y> <z> · rotate <z|x y z> · scale <s|x y z> · inflate <cm> · center · upright · mirror
VIEW:     body <jbm|female|male> · morph <neutral|curvy|athletic|heavy> · skin-stop [on|off] · highlight · stretch
PROJECT:  save [path.jbmproj] · open <path.jbmproj> · export <path.glb> · select <name|idx> · list · undo · redo";

fn split_args(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut quote_ch = '"';
    for ch in line.chars() {
        if in_quotes {
            if ch == quote_ch {
                in_quotes = false;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            in_quotes = true;
            quote_ch = ch;
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(ch);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_opt_bool(tok: Option<&str>) -> Option<bool> {
    match tok?.to_ascii_lowercase().as_str() {
        "on" | "1" | "true" | "yes" => Some(true),
        "off" | "0" | "false" | "no" => Some(false),
        _ => None,
    }
}

pub fn parse_command(raw: &str) -> Result<StudioCommand, String> {
    let trimmed = raw.trim().trim_start_matches('/');
    if trimmed.is_empty() {
        return Err("Empty command. Type 'help' to see available commands.".into());
    }
    let parts = split_args(trimmed);
    let cmd = parts[0].to_ascii_lowercase();
    let args = &parts[1..];

    match cmd.as_str() {
        "help" | "?" => Ok(StudioCommand::Help),
        "list" | "ls" => Ok(StudioCommand::List),
        "select" | "sel" | "pick" => {
            if args.is_empty() {
                return Err("Usage: select <piece-name or index>".into());
            }
            Ok(StudioCommand::Select(args.join(" ")))
        }
        "clean" | "cleanup" | "purge" => {
            let mut remove_tiny_islands = true;
            let mut all = false;
            for a in args {
                match a.to_ascii_lowercase().as_str() {
                    "all" => all = true,
                    "keep-islands" | "no-islands" => remove_tiny_islands = false,
                    _ => {}
                }
            }
            Ok(StudioCommand::Clean { remove_tiny_islands, all })
        }
        "clean-clip" | "unclip" | "push-clip" | "fix-clip" => {
            let mut all = false;
            let mut clearance_cm = None;
            for a in args {
                if a.eq_ignore_ascii_case("all") {
                    all = true;
                } else if let Ok(v) = a.parse::<f32>() {
                    clearance_cm = Some(v.clamp(0.15, 3.0));
                }
            }
            Ok(StudioCommand::CleanClip { all, clearance_cm })
        }
        "strip-inner" | "strip-hollow" | "remove-inner" => Ok(StudioCommand::StripInnerWall),
        "polish" | "fix-all" | "autofix" => {
            let all = args.iter().any(|a| a.eq_ignore_ascii_case("all") || a.eq_ignore_ascii_case("set"));
            Ok(StudioCommand::Polish { all })
        }
        "replace" | "replace-mesh" | "swap" => {
            if args.is_empty() {
                return Err("Usage: replace <path-to-updated.glb|.fbx>".into());
            }
            Ok(StudioCommand::ReplaceMesh(args.join(" ")))
        }
        "reload" | "reload-mesh" | "refresh" => Ok(StudioCommand::ReloadMesh),
        "del" | "delete" | "delete-sel" | "cut-sel" => Ok(StudioCommand::DeleteSelected),
        "keep-sel" | "crop" | "isolate" => Ok(StudioCommand::KeepSelected),
        "detach" | "extract" | "separate" => {
            let name = if args.is_empty() { None } else { Some(args.join(" ")) };
            Ok(StudioCommand::DetachSelected { name })
        }
        "restore-cut" | "uncut" => Ok(StudioCommand::RestoreCut),
        "grow-sel" | "grow" => Ok(StudioCommand::GrowSelection),
        "invert-sel" | "invert" => Ok(StudioCommand::InvertSelection),
        "clear-sel" | "deselect" => Ok(StudioCommand::ClearSelection),
        "pin-rigid" | "pin" | "lock-pouch" => Ok(StudioCommand::PinRigid),
        "clear-rigid" | "unpin" => Ok(StudioCommand::ClearRigid),
        "clear-mask" | "unmask" => Ok(StudioCommand::ClearMask),
        "invert-mask" => Ok(StudioCommand::InvertMask),
        "blur-mask" => Ok(StudioCommand::BlurMask),
        "screenshot" | "snap-png" | "capture" => {
            let view = args.first().cloned().unwrap_or_else(|| "front".into());
            let path = if args.len() > 1 { Some(args[1..].join(" ")) } else { None };
            Ok(StudioCommand::Screenshot { view, path })
        }
        "select-band" | "band" => {
            if args.len() != 2 {
                return Err("Usage: select-band <z_min_cm> <z_max_cm> (e.g. select-band 88 112)".into());
            }
            let z1: f32 = args[0].parse().map_err(|_| "Invalid z_min")?;
            let z2: f32 = args[1].parse().map_err(|_| "Invalid z_max")?;
            Ok(StudioCommand::SelectBand { z_min: z1, z_max: z2 })
        }
        "raise-sel" | "lift-sel" => {
            let dz: f32 = args.first().ok_or("Usage: raise-sel <cm> [feather_cm]")?.parse().map_err(|_| "Invalid cm")?;
            let f = args.get(1).and_then(|s| s.parse::<f32>().ok()).unwrap_or(5.0).clamp(0.5, 25.0);
            Ok(StudioCommand::RegionEdit { raise_z: dz, shrink_cm: 0.0, scale_xy: 1.0, feather_cm: f })
        }
        "shrink-sel" | "cinch-sel" => {
            let cm: f32 = args.first().ok_or("Usage: shrink-sel <cm> [feather_cm]")?.parse().map_err(|_| "Invalid cm")?;
            let f = args.get(1).and_then(|s| s.parse::<f32>().ok()).unwrap_or(5.0).clamp(0.5, 25.0);
            Ok(StudioCommand::RegionEdit { raise_z: 0.0, shrink_cm: cm, scale_xy: 1.0, feather_cm: f })
        }
        "scale-sel" | "taper-sel" => {
            let sc: f32 = args.first().ok_or("Usage: scale-sel <factor> [feather_cm] (e.g. scale-sel 0.88)")?.parse().map_err(|_| "Invalid factor")?;
            let f = args.get(1).and_then(|s| s.parse::<f32>().ok()).unwrap_or(5.0).clamp(0.5, 25.0);
            Ok(StudioCommand::RegionEdit { raise_z: 0.0, shrink_cm: 0.0, scale_xy: sc.clamp(0.4, 1.8), feather_cm: f })
        }
        "slice-split" | "slice-below" | "slice-above" => {
            if args.len() != 2 {
                return Err(format!("Usage: {cmd} <x|y|z> <pos_cm> (e.g. {cmd} z 102)"));
            }
            let axis = match args[0].to_ascii_lowercase().as_str() {
                "x" => 0,
                "y" => 1,
                "z" => 2,
                _ => return Err("Axis must be x, y, or z".into()),
            };
            let pos: f32 = args[1].parse().map_err(|_| "Invalid plane position in cm")?;
            let mode = match cmd.as_str() {
                "slice-split" => "split",
                "slice-below" => "trim_below",
                _ => "trim_above",
            };
            Ok(StudioCommand::SlicePlane { axis, pos, mode: mode.into() })
        }
        "smart-fit" | "fit" | "autofit" => {
            let mut style = None;
            let mut all = false;
            for a in args {
                let low = a.to_ascii_lowercase();
                if low == "all" || low == "set" {
                    all = true;
                } else if matches!(low.as_str(), "balanced" | "rigid" | "rigid_plate" | "plate" | "cloth" | "tight_cloth" | "tight") {
                    style = Some(FitStyle::from_str(&low));
                }
            }
            Ok(StudioCommand::SmartFit { style, all })
        }
        "arap" | "conform" => {
            let mut rigidity = None;
            let mut clearance_cm = None;
            let mut all = false;
            for a in args {
                if a.eq_ignore_ascii_case("all") {
                    all = true;
                } else if let Ok(v) = a.parse::<f32>() {
                    if rigidity.is_none() {
                        rigidity = Some(v.clamp(0.10, 0.98));
                    } else {
                        clearance_cm = Some(v.clamp(0.15, 3.0));
                    }
                }
            }
            Ok(StudioCommand::Arap { rigidity, clearance_cm, all })
        }
        "form" | "form-shape" => Ok(StudioCommand::FormShape),
        "restore-details" | "details" => Ok(StudioCommand::RestoreDetails),
        "snap" | "anchor" => {
            let target = args.join(" ");
            let Some(a) = mcp_bridge::parse_anchor_name(&target) else {
                return Err("Usage: snap <torso|dress|head|legs|waist|lshoulder|rshoulder|lbracer|rbracer|lboot|rboot|cape|full>".into());
            };
            Ok(StudioCommand::Snap(a))
        }
        "decimate" | "optimize" | "remesh" => {
            let tris = args
                .first()
                .and_then(|s| s.parse::<usize>().ok())
                .ok_or_else(|| "Usage: decimate <target_tris> (e.g. decimate 12000)".to_string())?;
            Ok(StudioCommand::Decimate(tris.clamp(500, 120_000)))
        }
        "budget" | "streamline" | "game-budget" | "tex-budget" => {
            let mut max_tex_dim = 1024u32;
            let mut decimate = cmd != "tex-budget";
            let mut all = false;
            for a in args {
                match a.to_ascii_lowercase().as_str() {
                    "all" | "set" => all = true,
                    "tex" | "tex-only" | "textures" => decimate = false,
                    "512" | "low" | "lean" => max_tex_dim = 512,
                    "1024" | "1k" | "std" | "standard" => max_tex_dim = 1024,
                    "2048" | "2k" | "hd" | "high" => max_tex_dim = 2048,
                    s => if let Ok(v) = s.parse::<u32>() { max_tex_dim = v.clamp(256, 4096); }
                }
            }
            Ok(StudioCommand::OptimizeBudget { max_tex_dim, decimate, all })
        }
        "stick" | "stick-to-body" | "snap-limb" => {
            let all = args.iter().any(|a| a.eq_ignore_ascii_case("all") || a.eq_ignore_ascii_case("set"));
            Ok(StudioCommand::StickToBody { all })
        }
        "split" | "split-parts" | "split-lr" => Ok(StudioCommand::SplitParts),
        "bake" => Ok(StudioCommand::Bake),
        "mirror" => Ok(StudioCommand::Mirror),
        "center" | "center-x" => Ok(StudioCommand::CenterX),
        "upright" | "flip-yz" => Ok(StudioCommand::Upright),
        "move" | "translate" | "mv" => {
            if args.len() != 3 {
                return Err("Usage: move <x_cm> <y_cm> <z_cm>".into());
            }
            let x: f32 = args[0].parse().map_err(|_| "Invalid X value")?;
            let y: f32 = args[1].parse().map_err(|_| "Invalid Y value")?;
            let z: f32 = args[2].parse().map_err(|_| "Invalid Z value")?;
            Ok(StudioCommand::Move([x, y, z]))
        }
        "rotate" | "rot" => {
            if args.len() == 1 {
                let z: f32 = args[0].parse().map_err(|_| "Invalid Z degrees")?;
                Ok(StudioCommand::Rotate([0.0, 0.0, z]))
            } else if args.len() == 3 {
                let x: f32 = args[0].parse().map_err(|_| "Invalid X degrees")?;
                let y: f32 = args[1].parse().map_err(|_| "Invalid Y degrees")?;
                let z: f32 = args[2].parse().map_err(|_| "Invalid Z degrees")?;
                Ok(StudioCommand::Rotate([x, y, z]))
            } else {
                Err("Usage: rotate <z_deg> OR rotate <x_deg> <y_deg> <z_deg>".into())
            }
        }
        "scale" | "sc" => {
            if args.len() == 1 {
                let s: f32 = args[0].parse().map_err(|_| "Invalid scale factor")?;
                let s = s.clamp(0.05, 4.0);
                Ok(StudioCommand::Scale([s, s, s]))
            } else if args.len() == 3 {
                let x: f32 = args[0].parse::<f32>().map_err(|_| "Invalid X scale")?.clamp(0.05, 4.0);
                let y: f32 = args[1].parse::<f32>().map_err(|_| "Invalid Y scale")?.clamp(0.05, 4.0);
                let z: f32 = args[2].parse::<f32>().map_err(|_| "Invalid Z scale")?.clamp(0.05, 4.0);
                Ok(StudioCommand::Scale([x, y, z]))
            } else {
                Err("Usage: scale <factor> OR scale <x> <y> <z>".into())
            }
        }
        "inflate" => {
            let v: f32 = args.first().ok_or("Usage: inflate <cm>")?.parse().map_err(|_| "Invalid inflate cm")?;
            Ok(StudioCommand::Inflate(v.clamp(-4.0, 6.0)))
        }
        "body" => {
            let m = args.first().map(|s| s.to_ascii_lowercase()).unwrap_or_default();
            let norm = match m.as_str() {
                "jbm" | "jbm_female" | "jbm-f" => "jbm_female",
                "female" | "vanilla_female" | "van-f" => "vanilla_female",
                "male" | "vanilla_male" | "van-m" => "vanilla_male",
                _ => return Err("Usage: body <jbm | female | male>".into()),
            };
            Ok(StudioCommand::BodyMode(norm.into()))
        }
        "morph" | "preset" => {
            let p = args.first().ok_or("Usage: morph <neutral | curvy | athletic | heavy>")?;
            Ok(StudioCommand::MorphPreset(p.clone()))
        }
        "highlight" | "hl" => Ok(StudioCommand::SetToggle { key: "highlight".into(), val: parse_opt_bool(args.first().map(|s| s.as_str())) }),
        "stretch" | "heatmap" => Ok(StudioCommand::SetToggle { key: "stretch".into(), val: parse_opt_bool(args.first().map(|s| s.as_str())) }),
        "outline" => Ok(StudioCommand::SetToggle { key: "outline".into(), val: parse_opt_bool(args.first().map(|s| s.as_str())) }),
        "skeleton" | "bones" => Ok(StudioCommand::SetToggle { key: "skeleton".into(), val: parse_opt_bool(args.first().map(|s| s.as_str())) }),
        "skin-stop" | "skinstop" | "skin-clamp" => Ok(StudioCommand::SetToggle { key: "skin_stop".into(), val: parse_opt_bool(args.first().map(|s| s.as_str())) }),
        "cam" | "camera" | "view" => {
            let p = args.first().ok_or("Usage: cam <full|torso|head|legs|front|back|side>")?;
            Ok(StudioCommand::Camera(p.to_ascii_lowercase()))
        }
        "measure" | "score" | "diag" => Ok(StudioCommand::Measure),
        "save" | "save-project" => {
            let path = if args.is_empty() { None } else { Some(args.join(" ")) };
            Ok(StudioCommand::Save { path })
        }
        "open" | "load" | "load-project" => {
            if args.is_empty() {
                return Err("Usage: open <path-to-project.jbmproj>".into());
            }
            Ok(StudioCommand::Load(args.join(" ")))
        }
        "export" => {
            if args.is_empty() {
                return Err("Usage: export <output-path.glb>".into());
            }
            Ok(StudioCommand::Export(args.join(" ")))
        }
        "undo" => Ok(StudioCommand::Undo),
        "redo" => Ok(StudioCommand::Redo),
        "clear-all" | "clear" | "reset-scene" => Ok(StudioCommand::ClearAll),
        other => Err(format!("Unknown command '{other}'. Type 'help' for all commands.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cleanup_selection_fit_and_project_commands() {
        assert_eq!(
            parse_command("clean all").unwrap(),
            StudioCommand::Clean { remove_tiny_islands: true, all: true }
        );
        assert_eq!(
            parse_command("clean-clip all 0.75").unwrap(),
            StudioCommand::CleanClip { all: true, clearance_cm: Some(0.75) }
        );
        assert_eq!(
            parse_command("detach \"Left Pauldron\"").unwrap(),
            StudioCommand::DetachSelected { name: Some("Left Pauldron".into()) }
        );
        assert_eq!(
            parse_command("smart-fit rigid all").unwrap(),
            StudioCommand::SmartFit { style: Some(FitStyle::RigidPlate), all: true }
        );
        assert_eq!(
            parse_command("save \"C:/Projects/Ranger Set.jbmproj\"").unwrap(),
            StudioCommand::Save { path: Some("C:/Projects/Ranger Set.jbmproj".into()) }
        );
        assert_eq!(
            parse_command("skin-stop on").unwrap(),
            StudioCommand::SetToggle { key: "skin_stop".into(), val: Some(true) }
        );
        assert_eq!(parse_command("rotate 180").unwrap(), StudioCommand::Rotate([0.0, 0.0, 180.0]));
        assert_eq!(parse_command("move 0 2.5 -4").unwrap(), StudioCommand::Move([0.0, 2.5, -4.0]));
        assert_eq!(parse_command("polish all").unwrap(), StudioCommand::Polish { all: true });
        assert_eq!(parse_command("reload").unwrap(), StudioCommand::ReloadMesh);
        assert_eq!(
            parse_command("replace \"C:/Meshes/V2_Armor.glb\"").unwrap(),
            StudioCommand::ReplaceMesh("C:/Meshes/V2_Armor.glb".into())
        );
    }
}
