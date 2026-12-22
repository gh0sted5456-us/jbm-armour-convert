use crate::animation::{
    AnimationClip, load_animation_archive, load_archived_animations_dir, load_glb_animations,
    save_animation_archive,
};
use crate::armor_set::{ArmorSet, BodyAnchor, detect_set_name};
use crate::cage::BodyCage;
use crate::cmd_console::{self, StudioCommand};
use crate::conversion::{self, Input};
use crate::io_fbx;
use crate::io_glb;
use crate::jbm_config::{ArmorSlot, JBM_DYE_PALETTES, JbmDyePalette};
use crate::jbm_morphs;
use crate::math::Vec3;
use crate::mesh::{ArmorWorkspace, Mesh3D, SculptMode, SliderSweepEntry, parse_jbm3};
use crate::project::{ProjectCaptureState, StudioProject};
use crate::renderer::{
    Camera, LightPreset, StudioLighting, build_render_input, render_offscreen_png_headless,
};
use crate::runtime;
use crate::scripting::{self, FitScript};
use crate::smart_fit::{self, FitStyle};
use crate::updater;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

pub const DEFAULT_MCP_PORT: u16 = 47832;
pub const MCP_CALL_TIMEOUT_SECS: u64 = 180;

/// Request forwarded from the localhost HTTP MCP bridge thread into the live `StudioApp` UI thread.
pub struct LiveBridgeRequest {
    pub tool_name: String,
    pub args: Value,
    pub reply_tx: mpsc::Sender<Result<Value, String>>,
}

/// Background localhost-only (`127.0.0.1`) MCP JSON-RPC 2.0 HTTP bridge hosted inside the running Studio GUI.
pub struct LiveMcpBridge {
    pub port: u16,
    stop: Arc<AtomicBool>,
}

impl LiveMcpBridge {
    pub fn start(port: u16, req_tx: mpsc::Sender<LiveBridgeRequest>, wakeup: Box<dyn Fn() + Send + Sync>) -> Result<Self, String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        let listener = TcpListener::bind(addr).map_err(|e| format!("Cannot bind 127.0.0.1:{port}: {e}"))?;
        listener.set_nonblocking(true).map_err(|e| format!("Set nonblocking: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let tx = req_tx.clone();
                        handle_http_connection(stream, &tx, wakeup.as_ref());
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(25));
                    }
                    Err(_) => break,
                }
            }
        });
        Ok(Self { port, stop })
    }

    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for LiveMcpBridge {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Complete MCP tool catalog (JSON Schema) advertised by both the live HTTP bridge and `--mcp` stdio server.
pub fn mcp_tools_list() -> Value {
    let mut tools = match json!([
        {
            "name": "studio_get_state",
            "description": "Inspect the active Dragonwilds body mode, loaded armor set components, detected sets, morph sliders, and live quantitative FitDiagnostics (clipping %, mean/max triangle stretch/warp %, clearance cm, and 0-100 fit score).",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "studio_import_mesh",
            "description": "Import a .glb, .gltf, or .fbx armor mesh or multi-node armor set into JBM Armour Studio.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Absolute path to .glb, .gltf, or .fbx file" } },
                "required": ["path"]
            }
        },
        {
            "name": "studio_select_piece",
            "description": "Select an armor component by name or index, and optionally reassign its anatomical body anchor (Head, Torso, Legs, FullBody, LeftShoulder, RightShoulder, WaistBelt, LeftBracer, RightBracer, LeftBoot, RightBoot, BackCape).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "index": { "type": "integer" },
                    "anchor": { "type": "string" }
                }
            }
        },
        {
            "name": "studio_split_parts",
            "description": "Split a combined armor mesh (optional `index`, or active piece) into separate grabbable L/R or body-zone parts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "index": { "type": "integer", "description": "Optional component index to select and split (defaults to active piece)" }
                }
            }
        },
        {
            "name": "studio_transform_piece",
            "description": "Apply translate (cm), rotate_deg, scale, or inflate adjustments to the active armor piece (on neutral or a specific morph edit layer), or reset/bake neutral.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "target": { "type": "string", "description": "Optional edit layer: 'neutral' (default) or a JBM morph name (e.g. 'JBM_F_StandardShape', 'JBM_F_BreastVolume')" },
                    "translate": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotate_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "inflate": { "type": "number" },
                    "reset": { "type": "boolean", "description": "Reset the target layer transforms to identity" },
                    "bake_neutral": { "type": "boolean", "description": "Bake neutral transform/sculpt permanently into base geometry" }
                }
            }
        },
        {
            "name": "studio_smart_fit",
            "description": "Run the Warp-Minimizing Smart Auto-Fit pipeline (auto-orient + spike-resistant scale + Multi-Slice Z-Cage silhouette alignment + ARAP edge-preserving conform + anti-clipping + M429/M438 morph projection) and return before/after FitDiagnostics.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "style": { "type": "string", "enum": ["balanced", "rigid_plate", "tight_cloth"], "description": "Fitting rigidity preset" },
                    "clearance_cm": { "type": "number", "description": "Target clearance above body skin in cm (default 0.55)" },
                    "conform": { "type": "boolean", "description": "Run Multi-Slice Z-Cage + ARAP conform (default true)" },
                    "fit_all": { "type": "boolean", "description": "Fit every visible piece in the armor set (default false)" }
                }
            }
        },
        {
            "name": "studio_conform_arap",
            "description": "Run targeted ARAP (As-Rigid-As-Possible) edge-length-preserving conform + rigid feature protection + anti-clip clearance without resetting transforms.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clearance_cm": { "type": "number" },
                    "rigidity": { "type": "number", "description": "0.15 (cloth) to 0.95 (rigid metal plate)" },
                    "conform_strength": { "type": "number", "description": "0.0 to 1.0 pull toward body" },
                    "preserve_details": { "type": "number", "description": "0.0 to 1.0 crisp relief preservation" },
                    "iterations": { "type": "integer", "description": "ARAP solver iterations (1-8)" },
                    "fit_all": { "type": "boolean" }
                }
            }
        },
        {
            "name": "studio_set_morphs",
            "description": "Switch body mode (vanilla_female, jbm_female, vanilla_male), apply a body preset (Neutral, JBM Std, Curvy, Busty, Athletic, Heavy), set individual JBM morph sliders, clear sliders, or switch the active Edit Target morph layer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "body_mode": { "type": "string", "enum": ["vanilla_female", "jbm_female", "vanilla_male"] },
                    "preset": { "type": "string", "enum": ["Neutral", "JBM Std", "Curvy", "Busty", "Athletic", "Heavy"] },
                    "sliders": { "type": "object", "additionalProperties": { "type": "number" } },
                    "clear_sliders": { "type": "boolean", "description": "Reset all morph sliders to 0 before applying new values" },
                    "edit_target": { "type": "string", "description": "Set the active sculpt/transform edit target ('neutral' or any JBM morph name like 'JBM_F_StandardShape')" }
                }
            }
        },
        {
            "name": "studio_set_view",
            "description": "Control the live 3D Studio workspace tab, inspector tab, viewport camera (preset or custom orbit), display toggles, Highlight Colors, Stretch Map, Mesh Outlines, X-Ray Skeleton, and Studio Lighting.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tab": { "type": "string", "enum": ["pak_trio", "studio", "setup"], "description": "Switch top-level workspace tab" },
                    "inspector": { "type": "string", "enum": ["transform", "sculpt", "morphs", "jbm_dye", "export", "script_mcp"], "description": "Switch 3D Studio right inspector tab" },
                    "body_mode": { "type": "string", "enum": ["vanilla_female", "jbm_female", "vanilla_male"] },
                    "camera": { "type": "string", "enum": ["full", "torso", "head", "legs", "front", "back", "3q_front", "3q_back", "side", "left", "right", "bust", "waist", "hips", "back_waist"] },
                    "yaw": { "type": "number", "description": "Optional custom camera orbit yaw in radians" },
                    "pitch": { "type": "number", "description": "Optional custom camera pitch in radians" },
                    "dist": { "type": "number", "description": "Optional custom camera distance in cm" },
                    "target": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Optional custom camera look-at target [x,y,z] cm" },
                    "show_body": { "type": "boolean" },
                    "show_head": { "type": "boolean" },
                    "show_armor": { "type": "boolean" },
                    "textured": { "type": "boolean" },
                    "wireframe": { "type": "boolean" },
                    "clip_tint": { "type": "boolean", "description": "Tint character skin red to highlight armor clipping" },
                    "highlight": { "type": "boolean" },
                    "highlight_strength": { "type": "number", "description": "0.0 to 1.0 highlight overlay strength" },
                    "stretch_map": { "type": "boolean" },
                    "outline": { "type": "boolean" },
                    "skeleton": { "type": "boolean" },
                    "light_preset": { "type": "string", "enum": ["studio_bright", "neutral_daylight", "dramatic_hero", "dungeon_torch"] },
                    "exposure": { "type": "number", "description": "Lighting exposure (0.4 to 2.5)" },
                    "light_yaw_deg": { "type": "number", "description": "Key light rotation in degrees (-180..180)" },
                    "rim_boost": { "type": "number", "description": "Rim light boost (0.0..2.5)" }
                }
            }
        },
        {
            "name": "studio_run_script",
            "description": "Execute a multi-step .jbmscript.json fitting recipe (either inline script object or path to a .jbmscript.json file).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "script": { "type": "object" },
                    "path": { "type": "string" }
                }
            }
        },
        {
            "name": "studio_export",
            "description": "Export the active armor piece OR a full merged Armor Set bundle (.glb + sidecar PNG textures + .jbm-armor.json + .jbmset.json).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "out_path": { "type": "string", "description": "Destination .glb path (for single/slot export) OR output folder path when export_set=true" },
                    "sidecar_textures": { "type": "boolean", "description": "Also export updated PNG textures alongside .glb (default true)" },
                    "merge_slot": { "type": "string", "enum": ["Torso", "Legs", "Head"], "description": "Optional: merge all visible components in this equipment slot into one .glb" },
                    "export_set": { "type": "boolean", "description": "Export every populated slot in the set into the directory given by out_path + .jbmset.json" }
                },
                "required": ["out_path"]
            }
        },
        {
            "name": "studio_command",
            "description": "Run a Studio Cmd> console command (e.g. 'clean', 'clean-clip all', 'polish', 'replace C:/new.glb', 'reload', 'detach LeftPauldron', 'smart-fit rigid all', 'decimate 12000', 'save C:/path/set.jbmproj', 'open C:/path/set.jbmproj', 'help').",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Studio command line string to execute" }
                },
                "required": ["command"]
            }
        },
        {
            "name": "studio_replace_mesh",
            "description": "Hot-swap the active armor component's 3D mesh with an updated .glb/.gltf/.fbx file while preserving its name, body anchor, JBM shader/dye slot configs, highlight color, and auto-fitting onto the body.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to updated .glb, .gltf, or .fbx file" },
                    "smart_fit": { "type": "boolean", "description": "Auto-fit onto the body if new mesh scale/origin differs (default true)" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "studio_slice_plane",
            "description": "Exact straight-line triangle-plane slicer! Cleanly splits or trims the active armor along an exact straight X, Y, or Z plane (interpolating positions & UVs with zero jagged triangles).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "axis": { "type": "string", "enum": ["x", "y", "z"], "description": "Plane axis (z = horizontal height line, x = side line, y = front/back)" },
                    "pos_cm": { "type": "number", "description": "Plane position in cm (e.g. 102.0 for female waist height)" },
                    "mode": { "type": "string", "enum": ["split", "trim_below", "trim_above"], "description": "split into two pieces, or cleanly trim below/above the straight line" }
                },
                "required": ["axis", "pos_cm", "mode"]
            }
        },
        {
            "name": "studio_region_edit",
            "description": "Soft-feathered regional edit (raise/lower, shrink/cinch inward, or taper X/Y width) on a Z height band or currently painted selection — seam-locked (zero cracks!) and Skin-Stop protected.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "z_min": { "type": "number", "description": "Optional lower Z bound in cm to auto-select a horizontal band (e.g. waist 90..112)" },
                    "z_max": { "type": "number", "description": "Optional upper Z bound in cm" },
                    "y_min": { "type": "number", "description": "Optional lower Y bound in cm (+Y is Front/Bust, -Y is Back/Butt)" },
                    "y_max": { "type": "number", "description": "Optional upper Y bound in cm" },
                    "raise_z_cm": { "type": "number", "description": "Smoothly lift (+cm) or lower (-cm) the region along Z" },
                    "shrink_cm": { "type": "number", "description": "Smoothly pull inward toward body (+cm) or expand (-cm)" },
                    "scale_xy": { "type": "number", "description": "Horizontal X/Y taper factor around region center (e.g. 0.88 to cinch waist 12% narrower)" },
                    "feather_cm": { "type": "number", "description": "Smooth cosine falloff feather radius in cm (default 6.0)" },
                    "skin_stop": { "type": "boolean", "description": "Hard-clamp outside body skin (default true)" }
                }
            }
        },
        {
            "name": "studio_cage_deform",
            "description": "Apply smooth 3D Body-Zone Control Cage adjustments (Shoulders, Bust, Underbust, Waist/Belt, Hips/Butt, Lower Hem) with cubic Hermite Z blending — respects Freeze Masks, locks UV seams, keeps pinned hip pouches/buckles 100% rigid, and enforces Skin Stop.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "rings": {
                        "type": "array",
                        "description": "List of ring adjustments matched by label substring (e.g. 'Waist', 'Bust', 'Hips', 'Shoulders', 'Underbust', 'Hem') or index",
                        "items": {
                            "type": "object",
                            "properties": {
                                "ring": { "type": "string", "description": "Ring label substring (e.g. 'Waist', 'Bust', 'Hips')" },
                                "dz": { "type": "number", "description": "Raise (+cm) or lower (-cm)" },
                                "scale_x": { "type": "number", "description": "Width scale (1.0 = unchanged, 0.88 = cinch narrower)" },
                                "scale_y_front": { "type": "number", "description": "Front (+Y) depth scale (bust / belly)" },
                                "scale_y_back": { "type": "number", "description": "Back (-Y) depth scale (lower back / over-butt)" }
                            }
                        }
                    },
                    "skin_stop": { "type": "boolean", "description": "Hard-clamp outside body skin (default true)" },
                    "clearance_cm": { "type": "number", "description": "Skin clearance in cm (default 0.55)" }
                },
                "required": ["rings"]
            }
        },
        {
            "name": "studio_screenshot",
            "description": "Render crisp offscreen wgpu PNG screenshot(s) of the current 3D Studio scene (character + fitted armor) from any view preset (front, back, 3q_front, 3q_back, side, left, right, bust, waist, hips, back_waist, full) for direct visual inspection!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "view": { "type": "string", "description": "Single camera preset (default 'front')" },
                    "views": { "type": "array", "items": { "type": "string" }, "description": "Optional list of multiple views to render at once (e.g. ['front','back','3q_back','side'])" },
                    "out_dir": { "type": "string", "description": "Optional destination directory (defaults to AppData screenshots/)" },
                    "width": { "type": "integer", "description": "Image width px (default 720)" },
                    "height": { "type": "integer", "description": "Image height px (default 960)" },
                    "red_skin": { "type": "boolean", "description": "Tint body skin bright red to highlight any clipping (default false)" }
                }
            }
        },
        {
            "name": "studio_optimize_budget",
            "description": "Streamline oversized Meshy textures (to UE5 power-of-two 512/1024/2048 px via Lanczos3) and decimate mega-poly meshes (500k+ tris) down to Dragonwilds game-ready per-slot poly budgets while preserving UVs and re-projecting JBM morphs.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "max_tex_dim": { "type": "integer", "description": "Max power-of-two texture size: 512 (lean), 1024 (standard, default), or 2048 (HD)" },
                    "decimate": { "type": "boolean", "description": "Also decimate oversized meshes to their per-slot game poly budget (default true)" },
                    "all": { "type": "boolean", "description": "Optimize all visible armor pieces in the set (default false = active piece only)" }
                }
            }
        }
    ]) {
        Value::Array(v) => v,
        _ => Vec::new(),
    };
    if let Value::Array(extra) = json!([
        {
            "name": "studio_pak_scan",
            "description": "Scan ANY vanilla armor Pak Trio (.pak/.utoc/.ucas), folder containing pak trios, or mod .ZIP! Discovers all wearable armor meshes, checks rig/slot compatibility, pairs F/M meshes, and groups them into Armor Sets.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute path to a .utoc, .pak, .ucas, mod folder, or mod .zip" }
                },
                "required": ["path"]
            }
        },
        {
            "name": "studio_pak_select",
            "description": "Control Pak Trio / Mod Converter selection, grouped Armor Set selection, Rigid Plate (no jiggle) toggles, Hide Hair toggles, and optional source attribution URL.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "select_all": { "type": "boolean", "description": "Select all compatible pieces" },
                    "select_none": { "type": "boolean", "description": "Clear piece selection" },
                    "set_name": { "type": "string", "description": "Select all compatible pieces matching this Armor Set name substring" },
                    "ids": { "type": "array", "items": { "type": "string" }, "description": "Explicit list of item IDs to select" },
                    "rigid_ids": { "type": "array", "items": { "type": "string" }, "description": "Item IDs to mark as Rigid Plate (no jiggle)" },
                    "unrigid_ids": { "type": "array", "items": { "type": "string" }, "description": "Item IDs to allow normal JBM jiggle" },
                    "hide_hair_ids": { "type": "array", "items": { "type": "string" }, "description": "Helmet item IDs that should hide hair" },
                    "show_hair_ids": { "type": "array", "items": { "type": "string" }, "description": "Helmet item IDs that should keep hair visible" },
                    "source_url": { "type": "string", "description": "Optional mod attribution URL written into conversion metadata" },
                    "clear_loaded": { "type": "boolean", "description": "Unload the currently scanned Pak Trio / Mod" }
                }
            }
        },
        {
            "name": "studio_pak_open_studio",
            "description": "Load a scanned Pak Trio armor piece (by id or name) OR an entire detected Armor Set (Head + Torso + Legs by set_name) into 3D Studio with cooked M429/M438 morphs and auto-detected UE5 dye parameters!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "set_name": { "type": "string", "description": "Load ALL pieces of this detected Armor Set together into 3D Studio" },
                    "id": { "type": "string", "description": "Load a single piece by item ID" },
                    "name": { "type": "string", "description": "Load a single piece by name substring" },
                    "sex": { "type": "string", "enum": ["F", "M"], "description": "Preferred sex mesh to load (defaults to current body mode / Female first)" },
                    "replace_set": { "type": "boolean", "description": "Clear existing 3D Studio pieces before loading (default true for set_name, false for single piece)" }
                }
            }
        },
        {
            "name": "studio_pak_convert",
            "description": "Convert and verify the scanned Pak Trio / Mod ZIP into a JBM-enabled replacement ZIP + loose PakTrio (.pak/.utoc/.ucas/.jbmfit), baking in ALL 3D Studio morph edits and JBM Dye Channel assignments!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "set_name": { "type": "string", "description": "Optional: convert only compatible pieces from this Armor Set" },
                    "ids": { "type": "array", "items": { "type": "string" }, "description": "Optional: convert only these explicit item IDs (defaults to current selection)" },
                    "convert_all": { "type": "boolean", "description": "Convert every compatible piece in the scanned Pak Trio / Mod" }
                }
            }
        },
        {
            "name": "studio_auto_jbm",
            "description": "1-Click 'Auto Apply JBM Body & Dye Channels' inside 3D Studio: switches to JBM Female (or Male for male-only sets), projects JBM_F_StandardShape + all M429/M438 morphs, auto-cleans JBM Standard clipping into morph layers (keeping Vanilla Neutral 100% untouched!), auto-assigns JBM Dye Channels 1-4, and runs an All-Slider Sweep.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "clearance_cm": { "type": "number", "description": "Target clearance above JBM body skin in cm (default 0.55)" },
                    "palette": { "type": "string", "description": "Optional JBM 4-channel live dye palette to preview immediately (e.g. 'Royal Amethyst', 'Emerald Ranger', 'Vanilla (Off)')" }
                }
            }
        },
        {
            "name": "studio_sweep_sliders",
            "description": "Sweep EVERY JBM body morph slider at +100% (plus JBM_F_StandardShape) against the live Dragonwilds body BVH and return ranked per-slider clipping counts, percentages, and max penetration in cm.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "all_pieces": { "type": "boolean", "description": "Sweep every visible piece in the armor set instead of only the active piece (default false)" },
                    "only_flagged": { "type": "boolean", "description": "Return only sliders that have > 0 clipping vertices (default false)" }
                }
            }
        },
        {
            "name": "studio_autofix_sliders",
            "description": "Automatically push out clipping on every flagged JBM slider (or specific requested sliders) strictly inside per-slider morph_edits — leaving Vanilla Neutral geometry 100% untouched!",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "sliders": { "type": "array", "items": { "type": "string" }, "description": "Optional explicit list of slider names to fix (defaults to all flagged sliders from sweep)" },
                    "clearance_cm": { "type": "number", "description": "Minimum skin clearance in cm (default 0.55)" },
                    "all_pieces": { "type": "boolean", "description": "Auto-fix sliders across every visible piece in the set (default false)" }
                }
            }
        },
        {
            "name": "studio_configure_jbm_dye",
            "description": "Configure JBM compatibility metadata, per-material-slot JBM Dye Channels (0=Locked, 1=Primary, 2=Secondary, 3=Trim, 4=Accent), UE5 shader parameter names, PBR finish, and 1-click Live 4-Channel Dye Palette previews.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "all": { "type": "boolean", "description": "Apply palette or auto_assign across all visible armor pieces (default false)" },
                    "auto_assign": { "type": "boolean", "description": "Smartly auto-assign JBM dye channels 0-4 from material names" },
                    "palette": { "type": "string", "description": "Apply a built-in 4-channel dye palette ('Vanilla (Off)', 'Royal Amethyst', 'Emerald Ranger', 'Crimson Knight', 'Obsidian Gold', 'Frost Silver')" },
                    "jbm_config": {
                        "type": "object",
                        "properties": {
                            "asset_name": { "type": "string" },
                            "target_mesh_path": { "type": "string" },
                            "slot": { "type": "string", "enum": ["Torso", "Legs", "Head"] },
                            "sex": { "type": "string", "enum": ["F", "M"] },
                            "vanilla_compatible": { "type": "boolean" },
                            "jbm_standard_shape": { "type": "boolean" },
                            "m429_morph_rules": { "type": "boolean" },
                            "jiggle_enabled": { "type": "boolean" },
                            "hide_hair": { "type": "boolean" },
                            "clearance_cm": { "type": "number" }
                        }
                    },
                    "material_slots": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "index": { "type": "integer" },
                                "name": { "type": "string" },
                                "dye_channel": { "type": "integer", "minimum": 0, "maximum": 4 },
                                "color_param_name": { "type": "string" },
                                "base_color_tex_param": { "type": "string" },
                                "normal_tex_param": { "type": "string" },
                                "orm_tex_param": { "type": "string" },
                                "tint_mask_tex_param": { "type": "string" },
                                "base_color": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                                "metallic": { "type": "number" },
                                "roughness": { "type": "number" },
                                "preview_dye_rgb": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                                "preview_dye_strength": { "type": "number" }
                            }
                        }
                    },
                    "add_material_slot": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string" },
                            "base_color": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 }
                        },
                        "required": ["name"]
                    }
                }
            }
        },
        {
            "name": "studio_manage_piece",
            "description": "Manage Armor Set pieces and history: toggle visibility, rename, set armor group, assign Highlight Color, duplicate, mirror L<->R, remove, clear all, undo, redo, reset neutral/all edits, bake neutral, re-project JBM morphs, or auto-align to slot.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "visibility", "rename", "set_group", "highlight_color", "duplicate", "mirror_x",
                            "remove", "clear_all", "undo", "redo", "reset_neutral", "reset_all_edits",
                            "bake_neutral", "reproject_morphs", "auto_align_slot"
                        ]
                    },
                    "index": { "type": "integer", "description": "Optional target component index (defaults to active piece)" },
                    "visible": { "type": "boolean" },
                    "name": { "type": "string" },
                    "set_group": { "type": "string" },
                    "color": { "description": "Highlight color as [r,g,b] floats (0..1) or preset name ('Aqua','Gold','Coral','Violet','Emerald','Sky')" },
                    "highlight_enabled": { "type": "boolean" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "studio_sculpt_and_mask",
            "description": "Full programmatic access to every Sculpt, Form Shape, Brush, Selection, Cut, Freeze Mask, Rigid Prop Pinning, and Cleanup control in Studio.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": [
                            "set_tool", "form_shape", "restore_details", "clean_clip", "clean_geometry",
                            "polish", "strip_inner_wall", "select_band", "grow_selection", "invert_selection",
                            "clear_selection", "delete_selected_faces", "keep_only_selected_faces",
                            "restore_cut_faces", "detach_selected", "assign_selected_material",
                            "freeze_selected", "blur_mask", "invert_mask", "clear_mask",
                            "pin_selected_rigid", "clear_rigid_props", "brush_stroke"
                        ]
                    },
                    "sculpt_mode": { "type": "string", "description": "For set_tool: orbit, move, rotate, scale, push, grab, stretch, smooth, skin_clean, skin_push, shrink, form_shape, restore_details, select_faces, mask, cage" },
                    "brush_radius": { "type": "number" },
                    "brush_strength": { "type": "number" },
                    "symmetry_x": { "type": "boolean" },
                    "skin_stop": { "type": "boolean" },
                    "edit_target": { "type": "string" },
                    "move_whole_set": { "type": "boolean" },
                    "magnet_snap": { "type": "boolean" },
                    "clearance_cm": { "type": "number" },
                    "strength": { "type": "number" },
                    "max_pull_cm": { "type": "number" },
                    "preserve_details": { "type": "number" },
                    "amount": { "type": "number" },
                    "remove_tiny_islands": { "type": "boolean" },
                    "all": { "type": "boolean" },
                    "z_min": { "type": "number" },
                    "z_max": { "type": "number" },
                    "y_min": { "type": "number" },
                    "y_max": { "type": "number" },
                    "name": { "type": "string", "description": "Custom name for detach_selected" },
                    "material_index": { "type": "integer", "description": "Target material index for assign_selected_material" },
                    "center": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "World-space [x,y,z] cm center for brush_stroke" },
                    "delta": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3, "description": "Drag vector [dx,dy,dz] cm for grab/stretch brush_stroke" },
                    "mode": { "type": "string", "description": "Brush stroke mode: push, pull, grab, stretch, smooth, skin_clean, skin_push, shrink, mask, unmask" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "studio_animation",
            "description": "Control Animation & Pose preview: list built-in/archived clips, select clip, play/pause, scrub time, set playback speed, reset to rest pose, import .glb/.jbmanim, or archive current animation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["list", "select", "play", "pause", "set_time", "reset_pose", "import", "save_archive"] },
                    "index": { "type": "integer" },
                    "name": { "type": "string" },
                    "time": { "type": "number" },
                    "speed": { "type": "number" },
                    "path": { "type": "string", "description": "Path to .glb/.gltf/.jbmanim.json for import or destination for save_archive" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "studio_project",
            "description": "Save or load a lossless .jbmproj Studio project (preserving all meshes, sculpt layers, morph edits, JBM dye configs, masks, rigid props, and viewport settings).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["save", "load"] },
                    "path": { "type": "string", "description": "Absolute path to .jbmproj file" }
                },
                "required": ["action", "path"]
            }
        },
        {
            "name": "studio_setup_sync",
            "description": "Inspect or run AppData Local setup & sync actions: status, reload Dragonwilds bodies, sync RSDW Archive from GitHub, pull latest JBM Morphs from GitHub, check Studio updates, or list the Vanilla JBM Armor Catalog.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "reload_bodies", "sync_rsdw", "sync_jbm_morphs", "check_updates", "list_vanilla_catalog"] },
                    "force_refresh": { "type": "boolean", "description": "For reload_bodies: force re-extraction from game files" }
                },
                "required": ["action"]
            }
        },
        {
            "name": "studio_list_controls",
            "description": "Returns a complete runtime discovery catalog of all Studio MCP controls, valid presets (cameras, lighting, dye palettes, body anchors, sculpt tools), and all loaded Female & Male JBM morph slider names.",
            "inputSchema": { "type": "object", "properties": {} }
        }
    ]) {
        tools.extend(extra);
    }
    Value::Array(tools)
}

/// Generates a ready-to-paste MCP client configuration snippet for Antigravity / Claude Desktop / Cursor / Codex.
pub fn mcp_client_config_snippet() -> String {
    let exe = std::env::current_exe()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|_| "JBM-Armour-Studio.exe".into());
    serde_json::to_string_pretty(&json!({
        "mcpServers": {
            "jbm-armour-studio": {
                "command": exe,
                "args": ["--mcp"]
            }
        }
    }))
    .unwrap_or_default()
}

fn send_http_json(stream: &mut TcpStream, status: &str, body: &Value) {
    let payload = serde_json::to_string(body).unwrap_or_else(|_| "{}".into());
    let resp = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        payload.len(),
        payload
    );
    let _ = stream.write_all(resp.as_bytes());
    let _ = stream.flush();
}

fn handle_http_connection(mut stream: TcpStream, req_tx: &mpsc::Sender<LiveBridgeRequest>, wakeup: &(dyn Fn() + Send + Sync)) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let mut reader = BufReader::new(match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    });
    let mut req_line = String::new();
    if reader.read_line(&mut req_line).is_err() || req_line.is_empty() {
        return;
    }
    let parts: Vec<&str> = req_line.split_whitespace().collect();
    let method = parts.first().copied().unwrap_or("");
    let path = parts.get(1).copied().unwrap_or("/");

    let mut content_len = 0usize;
    let mut expect_continue = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0).min(4 * 1024 * 1024);
            } else if k.trim().eq_ignore_ascii_case("expect") && v.to_ascii_lowercase().contains("100-continue") {
                expect_continue = true;
            }
        }
    }
    if expect_continue {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    if method == "GET" && path == "/health" {
        send_http_json(&mut stream, "200 OK", &json!({ "status": "ok", "app": "JBM Armour Studio", "version": updater::APP_VERSION }));
        return;
    }

    let mut body_buf = vec![0u8; content_len];
    if content_len > 0 && reader.read_exact(&mut body_buf).is_err() {
        send_http_json(&mut stream, "400 Bad Request", &json!({ "error": "Truncated HTTP body" }));
        return;
    }
    let rpc: Value = match serde_json::from_slice(&body_buf) {
        Ok(v) => v,
        Err(e) => {
            send_http_json(&mut stream, "400 Bad Request", &json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": format!("Parse error: {e}") } }));
            return;
        }
    };
    let resp = dispatch_mcp_jsonrpc(&rpc, |tool_name, args| {
        let (reply_tx, reply_rx) = mpsc::channel();
        req_tx
            .send(LiveBridgeRequest {
                tool_name: tool_name.to_string(),
                args,
                reply_tx,
            })
            .map_err(|_| "Studio UI loop disconnected".to_string())?;
        wakeup();
        reply_rx
            .recv_timeout(Duration::from_secs(MCP_CALL_TIMEOUT_SECS))
            .map_err(|_| "Timed out waiting for Studio UI to execute tool".to_string())?
    });
    send_http_json(&mut stream, "200 OK", &resp);
}

/// Core MCP JSON-RPC 2.0 protocol dispatcher (shared by HTTP bridge & `--mcp` stdio server).
pub fn dispatch_mcp_jsonrpc<F>(req: &Value, mut call_tool: F) -> Value
where
    F: FnMut(&str, Value) -> Result<Value, String>,
{
    let id = req.get("id").cloned().unwrap_or(Value::Null);
    let method = req.get("method").and_then(|v| v.as_str()).unwrap_or("");
    match method {
        "initialize" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": {
                "protocolVersion": "2024-11-05",
                "capabilities": { "tools": {} },
                "serverInfo": {
                    "name": "jbm-armour-studio",
                    "version": updater::APP_VERSION
                }
            }
        }),
        "notifications/initialized" | "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        "tools/list" => json!({
            "jsonrpc": "2.0",
            "id": id,
            "result": { "tools": mcp_tools_list() }
        }),
        "tools/call" => {
            let params = req.get("params").cloned().unwrap_or_else(|| json!({}));
            let name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_tool(name, args) {
                Ok(val) => {
                    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                    json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "content": [{ "type": "text", "text": text }],
                            "structuredContent": val,
                            "isError": false
                        }
                    })
                }
                Err(err) => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "content": [{ "type": "text", "text": err }],
                        "isError": true
                    }
                }),
            }
        }
        other => json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": -32601, "message": format!("Method not found: {other}") }
        }),
    }
}

/// Forwards a single MCP JSON-RPC request to a running GUI bridge on `127.0.0.1:port` if reachable.
fn forward_to_live_gui(port: u16, req: &Value) -> Option<Value> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(120)).ok()?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(MCP_CALL_TIMEOUT_SECS)));
    let body = serde_json::to_string(req).ok()?;
    let http = format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    stream.write_all(http.as_bytes()).ok()?;
    stream.flush().ok()?;
    let mut raw = String::new();
    stream.read_to_string(&mut raw).ok()?;
    let (_, json_part) = raw.split_once("\r\n\r\n")?;
    serde_json::from_str(json_part).ok()
}

/// Headless in-process Studio session used when `--mcp` or `--run-script` runs without an open GUI window.
pub struct HeadlessSession {
    pub root: PathBuf,
    pub female_body: Option<Mesh3D>,
    pub female_head: Option<Mesh3D>,
    pub male_body: Option<Mesh3D>,
    pub male_head: Option<Mesh3D>,
    pub female_morph_names: Vec<String>,
    pub male_morph_names: Vec<String>,
    pub body_mode: String,
    pub edit_target: String,
    pub sliders: HashMap<String, f32>,
    pub lighting: StudioLighting,
    pub armor_set: ArmorSet,
    pub saved_mod_workspaces: HashMap<String, ArmorWorkspace>,
    pub slider_sweep_results: Vec<SliderSweepEntry>,
    pub mod_input: Option<Input>,
    pub mod_rows: Vec<Value>,
    pub chosen_ids: HashSet<String>,
    pub rigid_keys: HashSet<String>,
    pub hide_hair_keys: HashSet<String>,
    pub source_url: String,
    pub output_zip: Option<PathBuf>,
    pub animations: Vec<AnimationClip>,
    pub active_anim_idx: usize,
}

impl HeadlessSession {
    pub fn load_from_appdata() -> Self {
        let root = runtime::prepare().unwrap_or_else(|_| {
            std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .unwrap_or_else(|| PathBuf::from("."))
        });
        let (fb, fh, mb, mh, fm, mm) = load_cached_bodies_and_morphs();
        let mut animations = AnimationClip::built_ins();
        animations.extend(load_archived_animations_dir(&updater::animations_dir()));
        let mut s = Self {
            root,
            female_body: fb,
            female_head: fh,
            male_body: mb,
            male_head: mh,
            female_morph_names: fm,
            male_morph_names: mm,
            body_mode: "jbm_female".into(),
            edit_target: "neutral".into(),
            sliders: HashMap::new(),
            lighting: StudioLighting::default(),
            armor_set: ArmorSet::default(),
            saved_mod_workspaces: HashMap::new(),
            slider_sweep_results: Vec::new(),
            mod_input: None,
            mod_rows: Vec::new(),
            chosen_ids: HashSet::new(),
            rigid_keys: HashSet::new(),
            hide_hair_keys: HashSet::new(),
            source_url: String::new(),
            output_zip: None,
            animations,
            active_anim_idx: 0,
        };
        s.refresh_body();
        s
    }

    fn sex(&self) -> char {
        if self.body_mode == "vanilla_male" { 'M' } else { 'F' }
    }
    fn jbm_f(&self) -> bool {
        self.body_mode == "jbm_female"
    }
    fn active_body(&self) -> Option<&Mesh3D> {
        if self.body_mode == "vanilla_male" { self.male_body.as_ref() } else { self.female_body.as_ref() }
    }
    fn active_head(&self) -> Option<&Mesh3D> {
        if self.body_mode == "vanilla_male" { self.male_head.as_ref() } else { self.female_head.as_ref() }
    }
    fn refresh_body(&mut self) {
        let jbm = self.jbm_f();
        if self.body_mode == "vanilla_male" {
            if let Some(b) = self.male_body.as_mut() { b.deform_body(false, &self.sliders); }
        } else if let Some(b) = self.female_body.as_mut() {
            b.deform_body(jbm, &self.sliders);
        }
    }
    fn stash_mod_workspaces(&mut self) {
        for c in &self.armor_set.components {
            if let Some(ref mp) = c.workspace.source_mod_mesh_path {
                self.saved_mod_workspaces.insert(mp.clone(), c.workspace.clone());
            }
        }
    }
    fn collect_mod_overrides(&mut self) -> Value {
        self.stash_mod_workspaces();
        let mut map = serde_json::Map::new();
        for ws in self.saved_mod_workspaces.values() {
            if let Some((k, v)) = ws.export_override_entry() {
                map.insert(k, v);
            }
        }
        Value::Object(map)
    }

    pub fn execute_tool(&mut self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            "studio_get_state" => {
                let body = self.active_body();
                let head = self.active_head();
                let comps: Vec<Value> = self
                    .armor_set
                    .components
                    .iter()
                    .enumerate()
                    .map(|(i, c)| {
                        let ref_m = if c.anchor == BodyAnchor::Head { head.or(body) } else { body };
                        let diag = ref_m.map(|b| smart_fit::evaluate_fit_diagnostics(&c.workspace.mesh, b));
                        component_state_json(i, c, diag)
                    })
                    .collect();
                let mod_sets = group_mod_rows_into_sets(&self.mod_rows, &self.chosen_ids);
                Ok(json!({
                    "mode": "headless",
                    "body_mode": self.body_mode,
                    "edit_target": self.edit_target,
                    "bodies_loaded": self.active_body().is_some(),
                    "female_morphs_count": self.female_morph_names.len(),
                    "male_morphs_count": self.male_morph_names.len(),
                    "sliders": self.sliders,
                    "active_index": self.armor_set.active_idx,
                    "armor_set_name": self.armor_set.name,
                    "components": comps,
                    "slider_sweep": sweep_summary_json(&self.slider_sweep_results, true),
                    "mod_converter": {
                        "loaded": self.mod_input.is_some(),
                        "rows_count": self.mod_rows.len(),
                        "selected_count": self.chosen_ids.len(),
                        "sets": mod_sets,
                        "output_zip": self.output_zip.as_ref().map(|p| p.display().to_string()),
                    },
                    "animation": {
                        "active_index": self.active_anim_idx,
                        "active_name": self.animations.get(self.active_anim_idx).map(|a| a.name.as_str()).unwrap_or("Rest Pose"),
                        "clip_count": self.animations.len(),
                    }
                }))
            }
            "studio_import_mesh" => {
                let p_str = args["path"].as_str().ok_or("Missing 'path'")?;
                let path = PathBuf::from(p_str);
                let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                let meshes = if ext == "zip" && io_fbx::is_3d_asset_zip(&path) {
                    io_fbx::load_3d_asset_zip(&path)?
                } else if ext == "fbx" {
                    vec![io_fbx::load_fbx(&path)?]
                } else {
                    io_glb::load_glb_or_gltf_parts(&path)?
                };
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let mut added = Vec::new();
                for m in meshes {
                    let cname = m.name.clone();
                    let anchor = smart_fit::classify_armor_geometry(&m, &cname);
                    let mut ws = ArmorWorkspace::from_mesh(m, anchor.default_slot(), sex, None);
                    ws.config.asset_name = cname.clone();
                    if let Some(b) = self.active_body().cloned() {
                        ws.project_jbm_morphs_from_body(&b, sex);
                    }
                    ws.evaluate(jbm_f, &self.sliders, true);
                    let idx = self.armor_set.add_component(cname.clone(), anchor, Some(path.clone()), ws);
                    added.push(json!({ "index": idx, "name": cname, "anchor": anchor.label() }));
                }
                Ok(json!({ "imported": added }))
            }
            "studio_select_piece" => {
                if let Some(i) = args["index"].as_u64() {
                    if (i as usize) < self.armor_set.components.len() {
                        self.armor_set.active_idx = Some(i as usize);
                    } else {
                        return Err(format!("Component index {i} out of range"));
                    }
                } else if let Some(n) = args["name"].as_str() {
                    let q = n.to_ascii_lowercase();
                    let found = self.armor_set.components.iter().position(|c| c.name.to_ascii_lowercase().contains(&q));
                    if let Some(i) = found {
                        self.armor_set.active_idx = Some(i);
                    } else {
                        return Err(format!("No component matching '{n}'"));
                    }
                }
                if let Some(a_str) = args["anchor"].as_str() {
                    if let Some(anchor) = parse_anchor_name(a_str) {
                        if let Some(c) = self.armor_set.active_mut() {
                            c.anchor = anchor;
                            c.workspace.config.slot = anchor.default_slot();
                        }
                    }
                }
                Ok(json!({ "active_index": self.armor_set.active_idx }))
            }
            "studio_split_parts" => {
                if let Some(i) = args["index"].as_u64() {
                    let i = i as usize;
                    if i < self.armor_set.components.len() {
                        self.armor_set.active_idx = Some(i);
                    }
                }
                let idx = self.armor_set.active_idx.ok_or("No active piece to split")?;
                let comp = &self.armor_set.components[idx];
                let base_name = comp.name.clone();
                let src_file = comp.source_file.clone();
                let parts = smart_fit::split_armor_into_parts(&comp.workspace.mesh, &base_name);
                if parts.len() < 2 {
                    return Err("Mesh could not be split into multiple parts".into());
                }
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let body = self.active_body().cloned();
                self.armor_set.remove_component(idx);
                let mut names = Vec::new();
                for (pname, anchor, mesh) in parts {
                    let mut ws = ArmorWorkspace::from_mesh(mesh, anchor.default_slot(), sex, None);
                    ws.config.asset_name = pname.clone();
                    if let Some(ref b) = body { ws.project_jbm_morphs_from_body(b, sex); }
                    ws.evaluate(jbm_f, &self.sliders, true);
                    self.armor_set.add_component(pname.clone(), anchor, src_file.clone(), ws);
                    names.push(pname);
                }
                Ok(json!({ "split_parts": names }))
            }
            "studio_transform_piece" => {
                let jbm_f = self.jbm_f();
                let target = args["target"].as_str().unwrap_or(&self.edit_target).to_string();
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece")?;
                apply_transform_args(ws, &target, &args);
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(json!({ "ok": true, "target": target }))
            }
            "studio_smart_fit" => {
                let body = self.active_body().cloned().ok_or("No Dragonwilds body cached in AppData Local yet")?;
                let head = self.active_head().cloned();
                let style = scripting::parse_style(args["style"].as_str());
                let clr = args["clearance_cm"].as_f64().unwrap_or(0.55) as f32;
                let conform = args["conform"].as_bool().unwrap_or(true);
                let fit_all = args["fit_all"].as_bool().unwrap_or(false);
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let idxs: Vec<usize> = if fit_all {
                    (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                if idxs.is_empty() {
                    return Err("No armor component loaded".into());
                }
                let mut reports = Vec::new();
                for i in idxs {
                    let c = &mut self.armor_set.components[i];
                    let rep = smart_fit::smart_fit_to_body_styled(
                        &mut c.workspace, &body, head.as_ref(), c.anchor, sex, jbm_f, &self.sliders, clr, style, conform,
                    );
                    reports.push(json!({ "name": c.name, "report": rep }));
                }
                Ok(json!({ "fitted": reports }))
            }
            "studio_conform_arap" => {
                let body = self.active_body().cloned().ok_or("No Dragonwilds body cached")?;
                let head = self.active_head().cloned();
                let clr = args["clearance_cm"].as_f64().unwrap_or(0.55) as f32;
                let rig = args["rigidity"].as_f64().unwrap_or(0.68) as f32;
                let cstr = args["conform_strength"].as_f64().unwrap_or(0.55) as f32;
                let det = args["preserve_details"].as_f64().unwrap_or(0.88) as f32;
                let iters = args["iterations"].as_u64().unwrap_or(4) as usize;
                let fit_all = args["fit_all"].as_bool().unwrap_or(false);
                let jbm_f = self.jbm_f();
                let idxs: Vec<usize> = if fit_all {
                    (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                let mut out = Vec::new();
                for i in idxs {
                    let c = &mut self.armor_set.components[i];
                    let ref_m = if c.anchor == BodyAnchor::Head { head.as_ref().unwrap_or(&body) } else { &body };
                    c.workspace.push_undo();
                    let moved = smart_fit::apply_arap_warp_free_conform(&mut c.workspace, ref_m, "neutral", clr, rig, cstr, det, iters);
                    c.workspace.evaluate(jbm_f, &self.sliders, true);
                    let diag = smart_fit::evaluate_fit_diagnostics(&c.workspace.mesh, ref_m);
                    out.push(json!({ "name": c.name, "moved_verts": moved, "diagnostics": diag }));
                }
                Ok(json!({ "conformed": out }))
            }
            "studio_set_morphs" => {
                if let Some(bm) = args["body_mode"].as_str() {
                    self.body_mode = normalize_body_mode(bm).to_string();
                }
                if args["clear_sliders"].as_bool().unwrap_or(false) {
                    self.sliders.clear();
                }
                if let Some(preset) = args["preset"].as_str() {
                    if preset.trim().eq_ignore_ascii_case("jbm std") {
                        self.body_mode = "jbm_female".into();
                        self.sliders.clear();
                    } else {
                        apply_morph_preset_map(&mut self.sliders, preset);
                    }
                }
                if let Some(obj) = args["sliders"].as_object() {
                    for (k, v) in obj {
                        if let Some(f) = v.as_f64() {
                            self.sliders.insert(k.clone(), f as f32);
                        }
                    }
                }
                if let Some(et) = args["edit_target"].as_str() {
                    self.edit_target = et.to_string();
                }
                self.refresh_body();
                self.armor_set.evaluate_all(self.jbm_f(), &self.sliders, true);
                self.execute_tool("studio_get_state", json!({}))
            }
            "studio_set_view" => {
                if let Some(bm) = args["body_mode"].as_str() {
                    self.body_mode = normalize_body_mode(bm).to_string();
                    self.refresh_body();
                    self.armor_set.evaluate_all(self.jbm_f(), &self.sliders, true);
                }
                apply_lighting_args(&mut self.lighting, &args);
                Ok(json!({
                    "mode": "headless",
                    "body_mode": self.body_mode,
                    "lighting": lighting_to_json(&self.lighting),
                }))
            }
            "studio_run_script" => {
                let script: FitScript = if let Some(p) = args["path"].as_str() {
                    scripting::load_script_file(Path::new(p))?
                } else if let Some(obj) = args.get("script") {
                    serde_json::from_value(obj.clone()).map_err(|e| format!("Invalid script object: {e}"))?
                } else {
                    return Err("Provide 'script' or 'path'".into());
                };
                let mut logs = Vec::new();
                for step in &script.steps {
                    let (tname, targs) = script_step_to_tool(step);
                    let res = self.execute_tool(tname, targs)?;
                    logs.push(format!("{tname}: ok ({})", res.to_string().chars().take(120).collect::<String>()));
                }
                let final_state = self.execute_tool("studio_get_state", json!({}))?;
                Ok(json!({ "script": script.name, "steps_ok": logs.len(), "logs": logs, "state": final_state }))
            }
            "studio_export" => {
                let out_path = PathBuf::from(args["out_path"].as_str().ok_or("Missing 'out_path'")?);
                let sidecar = args["sidecar_textures"].as_bool().unwrap_or(true);
                execute_export_tool(&self.armor_set, self.sex(), &out_path, sidecar, args["merge_slot"].as_str(), args["export_set"].as_bool().unwrap_or(false))
            }
            "studio_command" => {
                let cmd_str = args["command"].as_str().ok_or("Missing 'command'")?;
                let cmd = cmd_console::parse_command(cmd_str)?;
                self.execute_studio_command(cmd)
            }
            "studio_replace_mesh" => {
                let p_str = args["path"].as_str().ok_or("Missing 'path'")?;
                let path = PathBuf::from(p_str);
                let auto_fit = args["smart_fit"].as_bool().unwrap_or(true);
                let ext = path.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                let new_mesh = if ext == "zip" && io_fbx::is_3d_asset_zip(&path) {
                    io_fbx::load_3d_asset_zip(&path)?
                        .into_iter()
                        .next()
                        .ok_or_else(|| format!("No 3D mesh found inside '{}'.", path.display()))?
                } else if ext == "fbx" {
                    io_fbx::load_fbx(&path)?
                } else {
                    io_glb::load_glb_or_gltf(&path)?
                };
                let body_opt = self.active_body().cloned();
                let head_opt = self.active_head().cloned();
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let comp = self.armor_set.active_mut().ok_or("No active piece to replace")?;
                let kept_transform = comp.workspace.replace_mesh_preserving_config(new_mesh);
                comp.source_file = Some(path.clone());
                if auto_fit && !kept_transform {
                    if let Some(ref body) = body_opt {
                        smart_fit::smart_fit_to_body_styled(
                            &mut comp.workspace, body, head_opt.as_ref(), comp.anchor, sex, jbm_f, &self.sliders, 0.55, FitStyle::Balanced, true,
                        );
                    }
                } else if let Some(ref body) = body_opt {
                    comp.workspace.project_jbm_morphs_from_body(body, sex);
                    comp.workspace.evaluate(jbm_f, &self.sliders, true);
                }
                self.execute_tool("studio_get_state", json!({}))
            }
            "studio_slice_plane" => {
                let axis = match args["axis"].as_str().unwrap_or("z").to_ascii_lowercase().as_str() {
                    "x" => 0, "y" => 1, _ => 2,
                };
                let pos = args["pos_cm"].as_f64().ok_or("Missing 'pos_cm'")? as f32;
                let mode = args["mode"].as_str().unwrap_or("split");
                let idx = self.armor_set.active_idx.ok_or("No active piece to slice")?;
                let (base_name, src_file, src_group) = {
                    let c = &self.armor_set.components[idx];
                    (c.name.clone(), c.source_file.clone(), c.set_group.clone())
                };
                let (above_opt, below_opt) = self.armor_set.components[idx].workspace.mesh.slice_at_plane(
                    axis,
                    pos,
                    format!("{base_name}_Upper"),
                    format!("{base_name}_Lower"),
                );
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let body_opt = self.active_body().cloned();
                let add_half = |mesh: Mesh3D, anchor_hint: Option<BodyAnchor>, set: &mut ArmorSet| {
                    let an = anchor_hint.unwrap_or_else(|| smart_fit::classify_armor_geometry(&mesh, &mesh.name));
                    let mut ws = ArmorWorkspace::from_mesh(mesh, an.default_slot(), sex, None);
                    if let Some(ref b) = body_opt { ws.project_jbm_morphs_from_body(b, sex); }
                    ws.evaluate(jbm_f, &self.sliders, true);
                    let ni = set.add_component(ws.mesh.name.clone(), an, src_file.clone(), ws);
                    set.components[ni].set_group = src_group.clone();
                };
                match mode {
                    "trim_below" => {
                        let kept = above_opt.ok_or("Plane is above the entire mesh — nothing left to keep")?;
                        self.armor_set.components[idx].workspace.replace_mesh_preserving_config(kept);
                        if let Some(ref b) = body_opt { self.armor_set.components[idx].workspace.project_jbm_morphs_from_body(b, sex); }
                        self.armor_set.components[idx].workspace.evaluate(jbm_f, &self.sliders, true);
                    }
                    "trim_above" => {
                        let kept = below_opt.ok_or("Plane is below the entire mesh — nothing left to keep")?;
                        self.armor_set.components[idx].workspace.replace_mesh_preserving_config(kept);
                        if let Some(ref b) = body_opt { self.armor_set.components[idx].workspace.project_jbm_morphs_from_body(b, sex); }
                        self.armor_set.components[idx].workspace.evaluate(jbm_f, &self.sliders, true);
                    }
                    _ => {
                        let (Some(a), Some(b)) = (above_opt, below_opt) else {
                            return Err("Plane does not intersect the active mesh — adjust pos_cm.".into());
                        };
                        self.armor_set.remove_component(idx);
                        add_half(a, None, &mut self.armor_set);
                        add_half(b, None, &mut self.armor_set);
                    }
                }
                self.execute_tool("studio_get_state", json!({}))
            }
            "studio_region_edit" => {
                let body_opt = self.active_body().cloned();
                let jbm_f = self.jbm_f();
                let raise_z = args["raise_z_cm"].as_f64().unwrap_or(0.0) as f32;
                let shrink_cm = args["shrink_cm"].as_f64().unwrap_or(0.0) as f32;
                let scale_xy = args["scale_xy"].as_f64().unwrap_or(1.0) as f32;
                let feather = args["feather_cm"].as_f64().unwrap_or(6.0) as f32;
                let skin_stop = args["skin_stop"].as_bool().unwrap_or(true);
                let c = self.armor_set.active_mut().ok_or("No active piece")?;
                let y_range = match (args["y_min"].as_f64(), args["y_max"].as_f64()) {
                    (Some(a), Some(b)) => Some((a as f32, b as f32)),
                    _ => None,
                };
                if let (Some(z1), Some(z2)) = (args["z_min"].as_f64(), args["z_max"].as_f64()) {
                    c.workspace.select_region_band(z1 as f32, z2 as f32, y_range);
                }
                let moved = c.workspace.transform_selected_feathered(
                    body_opt.as_ref(), "neutral", raise_z, shrink_cm, scale_xy, feather, skin_stop, 0.55,
                );
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                let state = self.execute_tool("studio_get_state", json!({}))?;
                Ok(json!({ "moved_verts": moved, "state": state }))
            }
            "studio_cage_deform" => {
                let body_opt = self.active_body().cloned();
                let jbm_f = self.jbm_f();
                let skin_stop = args["skin_stop"].as_bool().unwrap_or(true);
                let clr = args["clearance_cm"].as_f64().unwrap_or(0.55) as f32;
                let c = self.armor_set.active_mut().ok_or("No active piece")?;
                let mut cage = BodyCage::fit_to_workspace(c.id, &c.workspace, "neutral");
                if let Some(arr) = args["rings"].as_array() {
                    for item in arr {
                        let q = item["ring"].as_str().unwrap_or("").to_ascii_lowercase();
                        for r in &mut cage.rings {
                            if !q.is_empty() && r.label.to_ascii_lowercase().contains(&q) {
                                if let Some(v) = item["dz"].as_f64() { r.dz = v as f32; }
                                if let Some(v) = item["scale_x"].as_f64() { r.scale_x = (v as f32).clamp(0.4, 2.0); }
                                if let Some(v) = item["scale_y_front"].as_f64() { r.scale_y_front = (v as f32).clamp(0.4, 2.0); }
                                if let Some(v) = item["scale_y_back"].as_f64() { r.scale_y_back = (v as f32).clamp(0.4, 2.0); }
                            }
                        }
                    }
                }
                c.workspace.push_undo();
                cage.apply_to_workspace(&mut c.workspace, body_opt.as_ref(), "neutral", skin_stop, clr);
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                self.execute_tool("studio_get_state", json!({}))
            }
            "studio_screenshot" => {
                let views: Vec<String> = if let Some(arr) = args["views"].as_array() {
                    arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
                } else {
                    vec![args["view"].as_str().unwrap_or("front").to_string()]
                };
                let w = args["width"].as_u64().unwrap_or(720) as u32;
                let h = args["height"].as_u64().unwrap_or(960) as u32;
                let red_skin = args["red_skin"].as_bool().unwrap_or(false);
                let out_dir = args["out_dir"]
                    .as_str()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| updater::app_data_dir().join("screenshots"));
                let mut render_meshes = Vec::new();
                if let Some(b) = self.active_body() {
                    render_meshes.push(Arc::new(build_render_input("body", b, None, true, false, true, red_skin, false, [0.0; 4], false)));
                }
                if let Some(hd) = self.active_head() {
                    render_meshes.push(Arc::new(build_render_input("head", hd, None, true, false, true, red_skin, false, [0.0; 4], false)));
                }
                for (ci, comp) in self.armor_set.components.iter().enumerate() {
                    if !comp.visible { continue; }
                    render_meshes.push(Arc::new(build_render_input(
                        &format!("c_{}", comp.id),
                        &comp.workspace.mesh,
                        Some(&comp.workspace.config.material_slots),
                        false,
                        self.armor_set.active_idx == Some(ci),
                        true,
                        false,
                        false,
                        [0.0; 4],
                        false,
                    )));
                }
                let mut saved = Vec::new();
                for v in &views {
                    let mut cam = Camera::default();
                    cam.frame(v);
                    let clean_v: String = v.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
                    let p = out_dir.join(format!("studio_{clean_v}.png"));
                    render_offscreen_png_headless(w, h, cam, StudioLighting::default(), true, &render_meshes, &p)?;
                    saved.push(json!({ "view": v, "path": p.display().to_string() }));
                }
                Ok(json!({ "screenshots": saved }))
            }
            "studio_optimize_budget" => {
                let max_tex = args["max_tex_dim"].as_u64().unwrap_or(1024) as u32;
                let do_dec = args["decimate"].as_bool().unwrap_or(true);
                let all = args["all"].as_bool().unwrap_or(false);
                let body_opt = self.active_body().cloned();
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let idxs: Vec<usize> = if all {
                    (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                if idxs.is_empty() { return Err("No armor component loaded".into()); }
                let (mut tex_resized, mut kb_before, mut kb_after, mut tris_before, mut tris_after) = (0usize, 0usize, 0usize, 0usize, 0usize);
                for i in idxs {
                    let c = &mut self.armor_set.components[i];
                    let (rn, kb0, kb1) = c.workspace.mesh.streamline_textures(max_tex);
                    tex_resized += rn; kb_before += kb0; kb_after += kb1;
                    let tb = c.workspace.mesh.active_tri_count();
                    tris_before += tb;
                    let budget = c.anchor.game_tri_budget(max_tex);
                    if do_dec && tb > budget {
                        c.workspace.bake_neutral_into_base();
                        let ta = c.workspace.mesh.decimate(budget);
                        c.workspace.neutral = Default::default();
                        if let Some(ref b) = body_opt {
                            c.workspace.project_jbm_morphs_from_body(b, sex);
                        }
                        c.workspace.evaluate(jbm_f, &self.sliders, true);
                        tris_after += ta;
                    } else {
                        tris_after += tb;
                    }
                }
                Ok(json!({
                    "max_tex_dim": max_tex,
                    "textures_resized": tex_resized,
                    "vram_kb_before": kb_before,
                    "vram_kb_after": kb_after,
                    "tris_before": tris_before,
                    "tris_after": tris_after,
                }))
            }
            "studio_pak_scan" => {
                let p_str = args["path"].as_str().ok_or("Missing 'path'")?;
                let path = PathBuf::from(p_str);
                let inp = conversion::inspect(&self.root, path)?;
                let (rows, chosen) = parse_inspected_rows(&inp);
                let sets = group_mod_rows_into_sets(&rows, &chosen);
                let eligible = chosen.len();
                let sel = inp.selection();
                self.mod_input = Some(inp);
                self.mod_rows = rows.clone();
                self.chosen_ids = chosen;
                self.rigid_keys.clear();
                self.hide_hair_keys.clear();
                self.saved_mod_workspaces.clear();
                self.output_zip = None;
                Ok(json!({
                    "name": sel["name"],
                    "file": sel["file"],
                    "compatible_count": eligible,
                    "total_items": rows.len(),
                    "sets": sets,
                    "items": rows,
                }))
            }
            "studio_pak_select" => {
                if args["clear_loaded"].as_bool().unwrap_or(false) {
                    self.mod_input = None;
                    self.mod_rows.clear();
                    self.chosen_ids.clear();
                    self.rigid_keys.clear();
                    self.hide_hair_keys.clear();
                    self.saved_mod_workspaces.clear();
                    self.output_zip = None;
                    return Ok(json!({ "cleared": true }));
                }
                apply_pak_select_args(
                    &self.mod_rows,
                    &mut self.chosen_ids,
                    &mut self.rigid_keys,
                    &mut self.hide_hair_keys,
                    &mut self.source_url,
                    &args,
                );
                Ok(json!({
                    "selected_count": self.chosen_ids.len(),
                    "selected_ids": self.chosen_ids.iter().cloned().collect::<Vec<_>>(),
                    "rigid_keys": self.rigid_keys.iter().cloned().collect::<Vec<_>>(),
                    "hide_hair_keys": self.hide_hair_keys.iter().cloned().collect::<Vec<_>>(),
                    "source_url": self.source_url,
                    "sets": group_mod_rows_into_sets(&self.mod_rows, &self.chosen_ids),
                }))
            }
            "studio_pak_open_studio" => {
                let inp = self.mod_input.clone().ok_or("No Pak Trio / Mod scanned yet. Call studio_pak_scan first.")?;
                let rows_to_load = select_rows_to_open(&self.mod_rows, &args)?;
                let replace_set = args["replace_set"].as_bool().unwrap_or(args["set_name"].is_string());
                self.stash_mod_workspaces();
                if replace_set {
                    self.armor_set = ArmorSet::default();
                    if let Some(sn) = args["set_name"].as_str() {
                        self.armor_set.name = sn.to_string();
                    }
                    self.slider_sweep_results.clear();
                }
                let pref_sex = args["sex"].as_str().map(|s| s.to_ascii_uppercase());
                let mut loaded = Vec::new();
                for row in &rows_to_load {
                    let want_m = match pref_sex.as_deref() {
                        Some("M") => true,
                        Some("F") => false,
                        _ => self.body_mode == "vanilla_male",
                    };
                    let (ws, label, anchor, sex, mp) = load_mod_row_workspace_sync(
                        &self.root,
                        &inp,
                        row,
                        want_m,
                        &self.saved_mod_workspaces,
                    )?;
                    if sex == 'M' {
                        self.body_mode = "vanilla_male".into();
                    } else if self.body_mode == "vanilla_male" {
                        self.body_mode = "jbm_female".into();
                    }
                    let mut ws = ws;
                    ws.evaluate(self.jbm_f(), &self.sliders, true);
                    let nm = ws.mesh.morphs.len();
                    let nslots = ws.config.material_slots.len();
                    let idx = if let Some(pos) = self.armor_set.components.iter().position(|c| c.workspace.source_mod_mesh_path.as_deref() == Some(mp.as_str())) {
                        self.armor_set.components[pos].workspace = ws;
                        self.armor_set.active_idx = Some(pos);
                        pos
                    } else {
                        self.armor_set.add_component(label.clone(), anchor, None, ws)
                    };
                    loaded.push(json!({ "index": idx, "name": label, "sex": sex.to_string(), "morphs": nm, "material_slots": nslots }));
                }
                self.refresh_body();
                self.armor_set.evaluate_all(self.jbm_f(), &self.sliders, true);
                Ok(json!({ "loaded": loaded, "state": self.execute_tool("studio_get_state", json!({}))? }))
            }
            "studio_pak_convert" => {
                let inp = self.mod_input.clone().ok_or("No Pak Trio / Mod scanned yet. Call studio_pak_scan first.")?;
                let ids = resolve_convert_ids(&self.mod_rows, &self.chosen_ids, &args)?;
                let (rigid, hidden) = resolve_rigid_and_hair_ids(&self.mod_rows, &ids, &self.rigid_keys, &self.hide_hair_keys);
                let overrides = self.collect_mod_overrides();
                let (zip, pairs) = conversion::convert(
                    &self.root,
                    &inp,
                    "Vanilla",
                    "MeshOnly",
                    &ids,
                    self.source_url.trim(),
                    &rigid,
                    &hidden,
                    Some(&overrides),
                    |_, _| {},
                )?;
                let pak_trio_dir = zip.parent().map(|d| d.join("PakTrio"));
                self.output_zip = Some(zip.clone());
                Ok(json!({
                    "converted_count": ids.len(),
                    "output_zip": zip.display().to_string(),
                    "pak_trio_dir": pak_trio_dir.filter(|d| d.is_dir()).map(|d| d.display().to_string()),
                    "comparisons": pairs,
                }))
            }
            "studio_auto_jbm" => {
                if self.armor_set.components.is_empty() {
                    return Err("No armor pieces loaded in Studio.".into());
                }
                let all_male = self.armor_set.components.iter().filter(|c| c.visible).all(|c| c.workspace.config.sex == 'M');
                self.body_mode = if all_male { "vanilla_male".into() } else { "jbm_female".into() };
                self.refresh_body();
                let body_template = self.active_body().cloned().ok_or("Dragonwilds body not cached in AppData Local yet.")?;
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let clr = (args["clearance_cm"].as_f64().unwrap_or(0.55) as f32).clamp(0.35, 1.5);
                let palette = args["palette"].as_str().and_then(parse_dye_palette);
                let mut pieces_done = 0usize;
                let mut total_morphs = 0usize;
                let mut total_slots = 0usize;
                let mut std_fixed = 0usize;
                for comp in &mut self.armor_set.components {
                    if !comp.visible { continue; }
                    comp.workspace.push_undo();
                    comp.workspace.project_jbm_morphs_from_body(&body_template, sex);
                    if jbm_f {
                        std_fixed += comp.workspace.auto_fix_slider_clipping(&body_template, true, "JBM_F_StandardShape", 1.0, clr);
                    }
                    total_slots += comp.workspace.auto_assign_jbm_dyes(&[]);
                    if let Some(pal) = palette {
                        comp.workspace.apply_dye_palette(pal);
                    }
                    comp.workspace.evaluate(jbm_f, &self.sliders, true);
                    total_morphs = total_morphs.max(comp.workspace.mesh.morphs.len());
                    pieces_done += 1;
                }
                let names = if self.body_mode == "vanilla_male" { self.male_morph_names.clone() } else { self.female_morph_names.clone() };
                self.slider_sweep_results = self.armor_set.active().map(|c| c.workspace.sweep_all_sliders(&body_template, jbm_f, &names)).unwrap_or_default();
                Ok(json!({
                    "body_mode": self.body_mode,
                    "pieces_done": pieces_done,
                    "morphs_projected": total_morphs,
                    "dye_slots_assigned": total_slots,
                    "jbm_standard_verts_cleaned": std_fixed,
                    "slider_sweep": sweep_summary_json(&self.slider_sweep_results, true),
                }))
            }
            "studio_sweep_sliders" => {
                let body_template = self.active_body().cloned().ok_or("Dragonwilds body not cached in AppData Local yet.")?;
                let jbm_f = self.jbm_f();
                let names = if self.body_mode == "vanilla_male" { self.male_morph_names.clone() } else { self.female_morph_names.clone() };
                let all_pieces = args["all_pieces"].as_bool().unwrap_or(false);
                let only_flagged = args["only_flagged"].as_bool().unwrap_or(false);
                if all_pieces {
                    let mut out = Vec::new();
                    for (i, c) in self.armor_set.components.iter().enumerate() {
                        if !c.visible { continue; }
                        let res = c.workspace.sweep_all_sliders(&body_template, jbm_f, &names);
                        if self.armor_set.active_idx == Some(i) {
                            self.slider_sweep_results = res.clone();
                        }
                        out.push(json!({ "index": i, "name": c.name, "sweep": sweep_summary_json(&res, only_flagged) }));
                    }
                    Ok(json!({ "body_mode": self.body_mode, "pieces": out }))
                } else {
                    let ws = self.armor_set.active().map(|c| &c.workspace).ok_or("No active piece")?;
                    self.slider_sweep_results = ws.sweep_all_sliders(&body_template, jbm_f, &names);
                    Ok(json!({ "body_mode": self.body_mode, "sweep": sweep_summary_json(&self.slider_sweep_results, only_flagged) }))
                }
            }
            "studio_autofix_sliders" => {
                let body_template = self.active_body().cloned().ok_or("Dragonwilds body not cached in AppData Local yet.")?;
                let jbm_f = self.jbm_f();
                let names = if self.body_mode == "vanilla_male" { self.male_morph_names.clone() } else { self.female_morph_names.clone() };
                let clr = (args["clearance_cm"].as_f64().unwrap_or(0.55) as f32).clamp(0.40, 1.5);
                let all_pieces = args["all_pieces"].as_bool().unwrap_or(false);
                let explicit: Option<Vec<String>> = args["sliders"].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect());
                let idxs: Vec<usize> = if all_pieces {
                    (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                if idxs.is_empty() { return Err("No armor component loaded".into()); }
                let mut total_sliders = 0usize;
                let mut total_verts = 0usize;
                for i in idxs {
                    let ws = &mut self.armor_set.components[i].workspace;
                    let targets: Vec<(String, f32)> = if let Some(ref list) = explicit {
                        list.iter().map(|s| (s.clone(), 1.0)).collect()
                    } else {
                        ws.sweep_all_sliders(&body_template, jbm_f, &names)
                            .into_iter()
                            .filter(|r| r.clipping_verts > 0)
                            .map(|r| (r.slider, r.weight))
                            .collect()
                    };
                    if targets.is_empty() { continue; }
                    ws.push_undo();
                    for (s, w) in targets {
                        let n = ws.auto_fix_slider_clipping(&body_template, jbm_f, &s, w, clr);
                        if n > 0 {
                            total_sliders += 1;
                            total_verts += n;
                        }
                    }
                    ws.evaluate(jbm_f, &self.sliders, true);
                }
                self.slider_sweep_results = self.armor_set.active().map(|c| c.workspace.sweep_all_sliders(&body_template, jbm_f, &names)).unwrap_or_default();
                Ok(json!({
                    "sliders_fixed": total_sliders,
                    "verts_adjusted": total_verts,
                    "vanilla_neutral_untouched": true,
                    "remaining_sweep": sweep_summary_json(&self.slider_sweep_results, true),
                }))
            }
            "studio_configure_jbm_dye" => {
                let msg = apply_jbm_dye_args(&mut self.armor_set, &args)?;
                let active_cfg = self.armor_set.active().map(|c| json!(&c.workspace.config));
                Ok(json!({ "message": msg, "config": active_cfg }))
            }
            "studio_manage_piece" => {
                let body_opt = self.active_body().cloned();
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let msg = apply_manage_piece_args(&mut self.armor_set, body_opt.as_ref(), sex, jbm_f, &self.sliders, &args)?;
                Ok(json!({ "message": msg, "state": self.execute_tool("studio_get_state", json!({}))? }))
            }
            "studio_sculpt_and_mask" => {
                let body_opt = self.active_body().cloned();
                let head_opt = self.active_head().cloned();
                let sex = self.sex();
                let jbm_f = self.jbm_f();
                let msg = apply_sculpt_and_mask_args(
                    &mut self.armor_set,
                    body_opt.as_ref(),
                    head_opt.as_ref(),
                    sex,
                    jbm_f,
                    &self.sliders,
                    &mut self.edit_target,
                    &args,
                )?;
                Ok(json!({ "message": msg, "state": self.execute_tool("studio_get_state", json!({}))? }))
            }
            "studio_animation" => {
                apply_animation_args_basic(&mut self.animations, &mut self.active_anim_idx, &args)
            }
            "studio_project" => {
                let action = args["action"].as_str().ok_or("Missing 'action'")?;
                let p = PathBuf::from(args["path"].as_str().ok_or("Missing 'path'")?);
                match action {
                    "save" => {
                        let proj = StudioProject::capture(ProjectCaptureState {
                            armor_set: &self.armor_set,
                            body_mode: &self.body_mode,
                            sliders: &self.sliders,
                            fit_style: FitStyle::Balanced,
                            form_clearance_cm: 0.55,
                            arap_rigidity: 0.72,
                            form_strength: 0.85,
                            form_preserve_details: 0.85,
                            skin_stop_clamp: true,
                            lighting: self.lighting,
                            show_highlight: false,
                            highlight_strength: 0.78,
                            show_stretch_map: false,
                            show_outline: true,
                            show_skeleton: false,
                        });
                        let bytes = proj.save_to_path(&p)?;
                        Ok(json!({ "saved": p.display().to_string(), "bytes": bytes, "components": self.armor_set.components.len() }))
                    }
                    "load" => {
                        let proj = StudioProject::load_from_path(&p)?;
                        self.body_mode = proj.body_mode.clone();
                        self.sliders = proj.sliders.clone();
                        self.lighting = proj.lighting;
                        self.refresh_body();
                        let body_opt = self.active_body().cloned();
                        self.armor_set = proj.into_armor_set(body_opt.as_ref(), self.sex(), self.jbm_f());
                        Ok(json!({ "loaded": p.display().to_string(), "state": self.execute_tool("studio_get_state", json!({}))? }))
                    }
                    other => Err(format!("Unknown project action '{other}'")),
                }
            }
            "studio_setup_sync" => {
                execute_setup_sync_tool(&self.root, &args, Some((&mut self.female_body, &mut self.female_head, &mut self.male_body, &mut self.male_head, &mut self.female_morph_names, &mut self.male_morph_names)))
            }
            "studio_list_controls" => {
                Ok(build_controls_catalog(&self.female_morph_names, &self.male_morph_names))
            }
            other => Err(format!("Unknown MCP tool '{other}'")),
        }
    }

    pub fn execute_studio_command(&mut self, cmd: StudioCommand) -> Result<Value, String> {
        let sex = self.sex();
        let jbm_f = self.jbm_f();
        match cmd {
            StudioCommand::Help => Ok(json!({ "help": cmd_console::CMD_HELP_TEXT })),
            StudioCommand::List => self.execute_tool("studio_get_state", json!({})),
            StudioCommand::Select(q) => {
                if let Ok(i) = q.parse::<u64>() {
                    self.execute_tool("studio_select_piece", json!({ "index": i }))
                } else {
                    self.execute_tool("studio_select_piece", json!({ "name": q }))
                }
            }
            StudioCommand::Clean { remove_tiny_islands, all } => {
                let body_opt = self.active_body().cloned();
                let idxs: Vec<usize> = if all {
                    (0..self.armor_set.components.len()).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                if idxs.is_empty() { return Err("No active piece to clean.".into()); }
                let (mut rt, mut ri, mut rv) = (0, 0, 0);
                for i in idxs {
                    let c = &mut self.armor_set.components[i];
                    let (t, isl, v) = c.workspace.cleanup_geometry(remove_tiny_islands);
                    if let Some(ref b) = body_opt {
                        c.workspace.project_jbm_morphs_from_body(b, sex);
                    }
                    c.workspace.evaluate(jbm_f, &self.sliders, true);
                    rt += t; ri += isl; rv += v;
                }
                Ok(json!({ "removed_tris": rt, "removed_islands": ri, "removed_verts": rv }))
            }
            StudioCommand::CleanClip { all, clearance_cm } => {
                let body = self.active_body().cloned().ok_or("No body loaded")?;
                let head = self.active_head().cloned();
                let clr = clearance_cm.unwrap_or(0.55);
                let idxs: Vec<usize> = if all {
                    (0..self.armor_set.components.len()).filter(|&i| self.armor_set.components[i].visible).collect()
                } else {
                    self.armor_set.active_idx.into_iter().collect()
                };
                let mut total = 0usize;
                for i in idxs {
                    let c = &mut self.armor_set.components[i];
                    let ref_m = if c.anchor == BodyAnchor::Head { head.as_ref().unwrap_or(&body) } else { &body };
                    c.workspace.push_undo();
                    total += c.workspace.clamp_layer_to_skin(ref_m, "neutral", clr, None);
                    c.workspace.evaluate(jbm_f, &self.sliders, true);
                }
                Ok(json!({ "clamped_verts": total, "clearance_cm": clr }))
            }
            StudioCommand::Polish { all } => {
                let _ = self.execute_studio_command(StudioCommand::Clean { remove_tiny_islands: true, all })?;
                let _ = self.execute_tool("studio_conform_arap", json!({ "fit_all": all, "rigidity": 0.72, "clearance_cm": 0.55 }))?;
                self.execute_studio_command(StudioCommand::CleanClip { all, clearance_cm: Some(0.55) })
            }
            StudioCommand::StripInnerWall => {
                let body = self.active_body().cloned().ok_or("No body loaded")?;
                let c = self.armor_set.active_mut().ok_or("No active piece")?;
                let n = c.workspace.strip_inner_hollow_wall(&body);
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                Ok(json!({ "stripped_inner_tris": n }))
            }
            StudioCommand::ReplaceMesh(p) => self.execute_tool("studio_replace_mesh", json!({ "path": p })),
            StudioCommand::ReloadMesh => {
                let src = self
                    .armor_set
                    .active()
                    .and_then(|c| c.source_file.as_ref())
                    .map(|p| p.display().to_string())
                    .ok_or("Active piece has no linked source file to reload.")?;
                self.execute_tool("studio_replace_mesh", json!({ "path": src }))
            }
            StudioCommand::SmartFit { style, all } => {
                let st = style.map(|s| match s {
                    FitStyle::Balanced => "balanced",
                    FitStyle::RigidPlate => "rigid_plate",
                    FitStyle::TightCloth => "tight_cloth",
                }).unwrap_or("balanced");
                self.execute_tool("studio_smart_fit", json!({ "style": st, "fit_all": all }))
            }
            StudioCommand::Arap { rigidity, clearance_cm, all } => {
                self.execute_tool("studio_conform_arap", json!({
                    "rigidity": rigidity.unwrap_or(0.72),
                    "clearance_cm": clearance_cm.unwrap_or(0.55),
                    "fit_all": all,
                }))
            }
            StudioCommand::Decimate(tris) => {
                let body_opt = self.active_body().cloned();
                let c = self.armor_set.active_mut().ok_or("No active piece")?;
                c.workspace.bake_neutral_into_base();
                let after = c.workspace.mesh.decimate(tris);
                c.workspace.neutral = Default::default();
                if let Some(ref b) = body_opt {
                    c.workspace.project_jbm_morphs_from_body(b, sex);
                }
                c.workspace.evaluate(jbm_f, &self.sliders, true);
                Ok(json!({ "tris": after }))
            }
            StudioCommand::OptimizeBudget { max_tex_dim, decimate, all } => {
                self.execute_tool("studio_optimize_budget", json!({ "max_tex_dim": max_tex_dim, "decimate": decimate, "all": all }))
            }
            StudioCommand::StickToBody { all } => {
                self.execute_tool("studio_smart_fit", json!({ "style": "balanced", "fit_all": all }))
            }
            StudioCommand::SplitParts => self.execute_tool("studio_split_parts", json!({})),
            StudioCommand::Measure => self.execute_tool("studio_get_state", json!({})),
            StudioCommand::Save { path } => {
                let p = PathBuf::from(path.ok_or("Specify a path: save <file.jbmproj>")?);
                let proj = StudioProject::capture(ProjectCaptureState {
                    armor_set: &self.armor_set,
                    body_mode: &self.body_mode,
                    sliders: &self.sliders,
                    fit_style: FitStyle::Balanced,
                    form_clearance_cm: 0.55,
                    arap_rigidity: 0.72,
                    form_strength: 0.85,
                    form_preserve_details: 0.85,
                    skin_stop_clamp: true,
                    lighting: StudioLighting::default(),
                    show_highlight: false,
                    highlight_strength: 0.78,
                    show_stretch_map: false,
                    show_outline: true,
                    show_skeleton: false,
                });
                let bytes = proj.save_to_path(&p)?;
                Ok(json!({ "saved": p.display().to_string(), "bytes": bytes, "components": self.armor_set.components.len() }))
            }
            StudioCommand::Load(path) => {
                let proj = StudioProject::load_from_path(Path::new(&path))?;
                self.body_mode = proj.body_mode.clone();
                self.sliders = proj.sliders.clone();
                self.refresh_body();
                let body_opt = self.active_body().cloned();
                self.armor_set = proj.into_armor_set(body_opt.as_ref(), self.sex(), self.jbm_f());
                self.execute_tool("studio_get_state", json!({}))
            }
            StudioCommand::Export(p) => self.execute_tool("studio_export", json!({ "out_path": p })),
            StudioCommand::BodyMode(bm) => self.execute_tool("studio_set_morphs", json!({ "body_mode": bm })),
            StudioCommand::MorphPreset(p) => self.execute_tool("studio_set_morphs", json!({ "preset": p })),
            StudioCommand::ClearAll => {
                self.armor_set.components.clear();
                self.armor_set.active_idx = None;
                Ok(json!({ "cleared": true }))
            }
            other => Ok(json!({ "note": format!("Command '{other:?}' is interactive/GUI-only or requires an active GUI viewport.") })),
        }
    }
}

pub fn load_cached_bodies_and_morphs() -> (Option<Mesh3D>, Option<Mesh3D>, Option<Mesh3D>, Option<Mesh3D>, Vec<String>, Vec<String>) {
    let bdir = updater::bodies_cache_dir();
    let jbm_dir = updater::jbm_data_dir();
    let load_pair = |fname: &str| -> (Option<Mesh3D>, Option<Mesh3D>) {
        let Ok(bytes) = fs::read(bdir.join(fname)) else { return (None, None); };
        let Ok(mut ms) = parse_jbm3(&bytes) else { return (None, None); };
        if ms.len() >= 2 {
            let h = ms.remove(1);
            let b = ms.remove(0);
            (Some(b), Some(h))
        } else if ms.len() == 1 {
            (Some(ms.remove(0)), None)
        } else {
            (None, None)
        }
    };
    let (mut fb, fh) = load_pair("female.jbm3");
    let (mut mb, mh) = load_pair("male.jbm3");
    let fm = if let Some(ref mut b) = fb {
        if let Ok(fp) = jbm_morphs::load_npz_pack(&jbm_dir.join("Female.npz")) {
            jbm_morphs::apply_npz_to_body_mesh(b, &fp)
        } else {
            b.morphs.iter().map(|m| m.name.clone()).collect()
        }
    } else {
        Vec::new()
    };
    let mm = if let Some(ref mut b) = mb {
        if let Ok(mp) = jbm_morphs::load_npz_pack(&jbm_dir.join("Male.npz")) {
            jbm_morphs::apply_npz_to_body_mesh(b, &mp)
        } else {
            b.morphs.iter().map(|m| m.name.clone()).collect()
        }
    } else {
        Vec::new()
    };
    (fb, fh, mb, mh, fm, mm)
}

pub fn normalize_body_mode(bm: &str) -> &'static str {
    match bm.trim().to_ascii_lowercase().as_str() {
        "vanilla_male" | "male" => "vanilla_male",
        "vanilla_female" => "vanilla_female",
        _ => "jbm_female",
    }
}

pub fn motion_key_str(row: &Value) -> &str {
    row["shared"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| row["id"].as_str())
        .unwrap_or("")
}

pub fn component_state_json(
    index: usize,
    c: &crate::armor_set::ArmorComponent,
    diag: Option<smart_fit::FitDiagnostics>,
) -> Value {
    let slots: Vec<Value> = c
        .workspace
        .config
        .material_slots
        .iter()
        .enumerate()
        .map(|(si, s)| {
            json!({
                "index": si,
                "name": s.name,
                "dye_channel": s.dye_channel,
                "color_param_name": s.color_param_name,
                "metallic": s.metallic,
                "roughness": s.roughness,
                "preview_dye_rgb": s.preview_dye_rgb,
                "preview_dye_strength": s.preview_dye_strength,
            })
        })
        .collect();
    json!({
        "index": index,
        "name": c.name,
        "set_group": c.set_group,
        "anchor": c.anchor.label(),
        "slot": c.workspace.config.slot.as_str(),
        "sex": c.workspace.config.sex.to_string(),
        "visible": c.visible,
        "highlight_enabled": c.highlight_enabled,
        "highlight_color": c.highlight_color,
        "tris": c.workspace.mesh.active_tri_count(),
        "selected_tris": c.workspace.mesh.selected_tri_count(),
        "masked_verts": c.workspace.mesh.masked_vert_count(),
        "rigid_props": c.workspace.mesh.rigid_props.len(),
        "morphs": c.workspace.mesh.morphs.len(),
        "morph_edits_count": c.workspace.morph_edits.len(),
        "source_mod_mesh_path": c.workspace.source_mod_mesh_path,
        "material_slots": slots,
        "diagnostics": diag,
    })
}

pub fn sweep_summary_json(results: &[SliderSweepEntry], only_flagged: bool) -> Value {
    let flagged = results.iter().filter(|r| r.clipping_verts > 0).count();
    let entries: Vec<Value> = results
        .iter()
        .filter(|r| !only_flagged || r.clipping_verts > 0)
        .map(|r| {
            json!({
                "slider": r.slider,
                "weight": r.weight,
                "clipping_verts": r.clipping_verts,
                "clipping_pct": r.clipping_pct,
                "max_penetration_cm": r.max_penetration_cm,
            })
        })
        .collect();
    json!({
        "total_checked": results.len(),
        "flagged_count": flagged,
        "all_clean": !results.is_empty() && flagged == 0,
        "results": entries,
    })
}

pub fn parse_inspected_rows(inp: &Input) -> (Vec<Value>, HashSet<String>) {
    let sel = inp.selection();
    let mut rows: Vec<Value> = if let Some(arr) = sel["batch"]["items"].as_array() {
        arr.clone()
    } else {
        vec![json!({"id": "single", "name": sel["name"], "module": "Single", "slot": "Torso", "convert": inp.full})]
    };
    rows.sort_by(|a, b| {
        b["convert"]
            .as_bool()
            .cmp(&a["convert"].as_bool())
            .then_with(|| a["name"].as_str().cmp(&b["name"].as_str()))
    });
    let chosen: HashSet<String> = rows
        .iter()
        .filter(|r| r["convert"] == true)
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    (rows, chosen)
}

pub fn group_mod_rows_into_sets(rows: &[Value], chosen_ids: &HashSet<String>) -> Vec<Value> {
    let mut grouped: BTreeMap<String, Vec<&Value>> = BTreeMap::new();
    for r in rows {
        let name = r["name"].as_str().unwrap_or("");
        grouped.entry(detect_set_name(name)).or_default().push(r);
    }
    grouped
        .into_iter()
        .map(|(set_name, list)| {
            let item_ids: Vec<String> = list.iter().filter_map(|r| r["id"].as_str().map(String::from)).collect();
            let compat_ids: Vec<String> = list
                .iter()
                .filter(|r| r["convert"] == true)
                .filter_map(|r| r["id"].as_str().map(String::from))
                .collect();
            let selected_count = compat_ids.iter().filter(|id| chosen_ids.contains(*id)).count();
            let mut slots = Vec::new();
            for s in ["Head", "Torso", "Legs"] {
                if list.iter().any(|r| r["slot"].as_str() == Some(s)) {
                    slots.push(s);
                }
            }
            let has_f = list.iter().any(|r| !r["female"].as_str().unwrap_or("").is_empty());
            let has_m = list.iter().any(|r| !r["male"].as_str().unwrap_or("").is_empty());
            json!({
                "name": set_name,
                "item_ids": item_ids,
                "compatible_ids": compat_ids,
                "compatible_count": compat_ids.len(),
                "selected_count": selected_count,
                "slots": slots,
                "has_female": has_f,
                "has_male": has_m,
            })
        })
        .collect()
}

pub fn apply_pak_select_args(
    rows: &[Value],
    chosen_ids: &mut HashSet<String>,
    rigid_keys: &mut HashSet<String>,
    hide_hair_keys: &mut HashSet<String>,
    source_url: &mut String,
    args: &Value,
) {
    if args["select_none"].as_bool().unwrap_or(false) {
        chosen_ids.clear();
    }
    if args["select_all"].as_bool().unwrap_or(false) {
        for r in rows {
            if r["convert"] == true {
                if let Some(id) = r["id"].as_str() {
                    chosen_ids.insert(id.to_string());
                }
            }
        }
    }
    if let Some(sn) = args["set_name"].as_str() {
        let q = sn.trim().to_ascii_lowercase();
        chosen_ids.clear();
        for r in rows {
            if r["convert"] == true {
                let sname = detect_set_name(r["name"].as_str().unwrap_or("")).to_ascii_lowercase();
                if sname.contains(&q) {
                    if let Some(id) = r["id"].as_str() {
                        chosen_ids.insert(id.to_string());
                    }
                }
            }
        }
    }
    if let Some(arr) = args["ids"].as_array() {
        chosen_ids.clear();
        for v in arr {
            if let Some(id) = v.as_str() {
                chosen_ids.insert(id.to_string());
            }
        }
    }
    let key_for_id = |id: &str| -> String {
        rows.iter()
            .find(|r| r["id"].as_str() == Some(id))
            .map(|r| motion_key_str(r).to_string())
            .unwrap_or_else(|| id.to_string())
    };
    if let Some(arr) = args["rigid_ids"].as_array() {
        for v in arr {
            if let Some(id) = v.as_str() {
                rigid_keys.insert(key_for_id(id));
            }
        }
    }
    if let Some(arr) = args["unrigid_ids"].as_array() {
        for v in arr {
            if let Some(id) = v.as_str() {
                rigid_keys.remove(&key_for_id(id));
            }
        }
    }
    if let Some(arr) = args["hide_hair_ids"].as_array() {
        for v in arr {
            if let Some(id) = v.as_str() {
                hide_hair_keys.insert(key_for_id(id));
            }
        }
    }
    if let Some(arr) = args["show_hair_ids"].as_array() {
        for v in arr {
            if let Some(id) = v.as_str() {
                hide_hair_keys.remove(&key_for_id(id));
            }
        }
    }
    if let Some(url) = args["source_url"].as_str() {
        *source_url = url.trim().to_string();
    }
}

pub fn select_rows_to_open(rows: &[Value], args: &Value) -> Result<Vec<Value>, String> {
    if rows.is_empty() {
        return Err("No items in scanned Pak Trio / Mod.".into());
    }
    if let Some(sn) = args["set_name"].as_str() {
        let q = sn.trim().to_ascii_lowercase();
        let matched: Vec<Value> = rows
            .iter()
            .filter(|r| {
                let sname = detect_set_name(r["name"].as_str().unwrap_or("")).to_ascii_lowercase();
                let previewable = !r["female"].as_str().unwrap_or("").is_empty()
                    || !r["male"].as_str().unwrap_or("").is_empty()
                    || r["convert"] == true;
                previewable && sname.contains(&q)
            })
            .cloned()
            .collect();
        if matched.is_empty() {
            return Err(format!("No previewable Armor Set matching '{sn}'."));
        }
        return Ok(matched);
    }
    if let Some(id) = args["id"].as_str() {
        if let Some(r) = rows.iter().find(|r| r["id"].as_str() == Some(id)) {
            return Ok(vec![r.clone()]);
        }
        return Err(format!("No item with id '{id}'."));
    }
    if let Some(name) = args["name"].as_str() {
        let q = name.trim().to_ascii_lowercase();
        if let Some(r) = rows.iter().find(|r| r["name"].as_str().unwrap_or("").to_ascii_lowercase().contains(&q)) {
            return Ok(vec![r.clone()]);
        }
        return Err(format!("No item matching name '{name}'."));
    }
    Err("Provide 'set_name', 'id', or 'name' to open in 3D Studio.".into())
}

pub fn load_mod_row_workspace_sync(
    root: &Path,
    inp: &Input,
    row: &Value,
    want_male: bool,
    saved: &HashMap<String, ArmorWorkspace>,
) -> Result<(ArmorWorkspace, String, BodyAnchor, char, String), String> {
    let sel = inp.selection();
    let slot = ArmorSlot::from_str(row["slot"].as_str().unwrap_or("Torso"));
    let anchor = match slot {
        ArmorSlot::Head => BodyAnchor::Head,
        ArmorSlot::Legs => BodyAnchor::Legs,
        ArmorSlot::Torso => BodyAnchor::Torso,
    };
    let details = &sel["batch"]["details"];
    let find_mesh = |sex_key: &str| -> Option<String> {
        let link = row[sex_key].as_str().unwrap_or("");
        if !link.is_empty() {
            if let Some(m) = details.get(link).and_then(|d| d["mesh"].as_str()) {
                return Some(m.to_string());
            }
        }
        sel["details"]
            .get(if sex_key == "male" { "Male" } else { "Female" })
            .and_then(|d| d["mesh"].as_str())
            .map(String::from)
    };
    let (mesh_path, sex) = if want_male {
        if let Some(m) = find_mesh("male") { (m, 'M') }
        else if let Some(f) = find_mesh("female") { (f, 'F') }
        else { return Err(format!("No readable cooked mesh for '{}'.", row["name"].as_str().unwrap_or("item"))); }
    } else {
        if let Some(f) = find_mesh("female") { (f, 'F') }
        else if let Some(m) = find_mesh("male") { (m, 'M') }
        else { return Err(format!("No readable cooked mesh for '{}'.", row["name"].as_str().unwrap_or("item"))); }
    };
    let label = row["name"].as_str().unwrap_or("Armour").to_string();
    if let Some(cached) = saved.get(&mesh_path).cloned() {
        return Ok((cached, label, anchor, sex, mesh_path));
    }
    let (out_file, meta) = conversion::preview_armor(root, inp, &mesh_path, &sex.to_string(), slot.as_str())?;
    let bytes = fs::read(&out_file).map_err(|e| format!("Read armor jbm3: {e}"))?;
    let mut meshes = parse_jbm3(&bytes)?;
    let mesh = meshes.pop().ok_or("Empty armor preview")?;
    let mat_params: Vec<(usize, String)> = meta["materialParams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| {
            let s = m["slot"].as_u64()? as usize;
            let p = m["colorParam"].as_str()?.to_string();
            if p.is_empty() { None } else { Some((s, p)) }
        })
        .collect();
    let mut ws = ArmorWorkspace::from_mesh(mesh, slot, sex, Some(mesh_path.clone()));
    ws.auto_assign_jbm_dyes(&mat_params);
    Ok((ws, label, anchor, sex, mesh_path))
}

pub fn resolve_convert_ids(rows: &[Value], chosen_ids: &HashSet<String>, args: &Value) -> Result<Vec<String>, String> {
    let ids: Vec<String> = if args["convert_all"].as_bool().unwrap_or(false) {
        rows.iter()
            .filter(|r| r["convert"] == true)
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect()
    } else if let Some(sn) = args["set_name"].as_str() {
        let q = sn.trim().to_ascii_lowercase();
        rows.iter()
            .filter(|r| {
                r["convert"] == true
                    && detect_set_name(r["name"].as_str().unwrap_or("")).to_ascii_lowercase().contains(&q)
            })
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect()
    } else if let Some(arr) = args["ids"].as_array() {
        let wanted: HashSet<String> = arr.iter().filter_map(|v| v.as_str().map(String::from)).collect();
        rows.iter()
            .filter(|r| r["convert"] == true && r["id"].as_str().is_some_and(|id| wanted.contains(id)))
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect()
    } else {
        rows.iter()
            .filter(|r| r["convert"] == true && r["id"].as_str().is_some_and(|id| chosen_ids.contains(id)))
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect()
    };
    if ids.is_empty() {
        return Err("No compatible pieces selected to convert.".into());
    }
    Ok(ids)
}

pub fn resolve_rigid_and_hair_ids(
    rows: &[Value],
    ids: &[String],
    rigid_keys: &HashSet<String>,
    hide_hair_keys: &HashSet<String>,
) -> (Vec<String>, Vec<String>) {
    let id_set: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let rigid = rows
        .iter()
        .filter(|r| {
            r["convert"] == true
                && matches!(r["slot"].as_str(), Some("Torso" | "Legs"))
                && r["id"].as_str().is_some_and(|id| id_set.contains(id))
                && rigid_keys.contains(motion_key_str(r))
        })
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    let hidden = rows
        .iter()
        .filter(|r| {
            r["convert"] == true
                && r["slot"].as_str() == Some("Head")
                && r["id"].as_str().is_some_and(|id| id_set.contains(id))
                && hide_hair_keys.contains(motion_key_str(r))
        })
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    (rigid, hidden)
}

pub fn parse_dye_palette(name: &str) -> Option<&'static JbmDyePalette> {
    let q = name.trim().to_ascii_lowercase();
    JBM_DYE_PALETTES
        .iter()
        .find(|p| p.name.to_ascii_lowercase() == q || p.name.to_ascii_lowercase().contains(&q))
}

pub fn parse_light_preset(s: &str) -> Option<LightPreset> {
    match s.trim().to_ascii_lowercase().replace(' ', "_").as_str() {
        "studio_bright" | "bright" | "studio" => Some(LightPreset::StudioBright),
        "neutral_daylight" | "daylight" | "neutral" => Some(LightPreset::NeutralDaylight),
        "dramatic_hero" | "dramatic" | "hero" => Some(LightPreset::DramaticHero),
        "dungeon_torch" | "dungeon" | "torch" => Some(LightPreset::DungeonTorch),
        _ => None,
    }
}

pub fn apply_lighting_args(lighting: &mut StudioLighting, args: &Value) {
    if let Some(lp) = args["light_preset"].as_str().and_then(parse_light_preset) {
        lighting.preset = lp;
    }
    if let Some(v) = args["exposure"].as_f64() {
        lighting.exposure = (v as f32).clamp(0.4, 2.5);
    }
    if let Some(v) = args["light_yaw_deg"].as_f64() {
        lighting.yaw_deg = (v as f32).clamp(-180.0, 180.0);
    }
    if let Some(v) = args["rim_boost"].as_f64() {
        lighting.rim_boost = (v as f32).clamp(0.0, 2.5);
    }
}

pub fn lighting_to_json(l: &StudioLighting) -> Value {
    json!({
        "preset": l.preset.label(),
        "exposure": l.exposure,
        "yaw_deg": l.yaw_deg,
        "rim_boost": l.rim_boost,
    })
}

pub fn parse_sculpt_mode(s: &str) -> Option<SculptMode> {
    match s.trim().to_ascii_lowercase().replace([' ', '-'], "_").as_str() {
        "orbit" => Some(SculptMode::Orbit),
        "move" | "move_gizmo" => Some(SculptMode::MoveGizmo),
        "rotate" | "rotate_gizmo" => Some(SculptMode::RotateGizmo),
        "scale" | "scale_gizmo" => Some(SculptMode::ScaleGizmo),
        "push" => Some(SculptMode::Push),
        "grab" => Some(SculptMode::Grab),
        "stretch" => Some(SculptMode::Stretch),
        "smooth" => Some(SculptMode::Smooth),
        "skin_clean" | "skinclean" => Some(SculptMode::SkinClean),
        "skin_push" | "skinpush" => Some(SculptMode::SkinPush),
        "shrink" => Some(SculptMode::Shrink),
        "form_shape" | "formshape" => Some(SculptMode::FormShape),
        "restore_details" | "restoredetails" => Some(SculptMode::RestoreDetails),
        "select_faces" | "select" => Some(SculptMode::SelectFaces),
        "mask" | "freeze" => Some(SculptMode::Mask),
        "cage" => Some(SculptMode::Cage),
        _ => None,
    }
}

pub fn parse_highlight_color(val: &Value) -> Option<[f32; 3]> {
    if let Some(arr) = val.as_array().filter(|a| a.len() == 3) {
        return Some([
            (arr[0].as_f64().unwrap_or(0.24) as f32).clamp(0.0, 1.0),
            (arr[1].as_f64().unwrap_or(0.88) as f32).clamp(0.0, 1.0),
            (arr[2].as_f64().unwrap_or(0.82) as f32).clamp(0.0, 1.0),
        ]);
    }
    match val.as_str()?.trim().to_ascii_lowercase().as_str() {
        "aqua" => Some([0.24, 0.88, 0.82]),
        "gold" => Some([0.96, 0.74, 0.26]),
        "coral" => Some([0.95, 0.42, 0.44]),
        "violet" => Some([0.64, 0.46, 0.96]),
        "emerald" => Some([0.36, 0.88, 0.48]),
        "sky" => Some([0.36, 0.68, 0.98]),
        _ => None,
    }
}

pub fn apply_transform_args(ws: &mut ArmorWorkspace, target: &str, args: &Value) {
    ws.push_undo();
    if args["reset"].as_bool().unwrap_or(false) {
        if target == "neutral" {
            ws.neutral = Default::default();
        } else {
            ws.morph_edits.remove(target);
        }
    }
    let layer = ws.layer_mut(target);
    if let Some(arr) = args["translate"].as_array().filter(|a| a.len() == 3) {
        layer.translate = [
            arr[0].as_f64().unwrap_or(0.0) as f32,
            arr[1].as_f64().unwrap_or(0.0) as f32,
            arr[2].as_f64().unwrap_or(0.0) as f32,
        ];
    }
    if let Some(arr) = args["rotate_deg"].as_array().filter(|a| a.len() == 3) {
        layer.rotate_deg = [
            arr[0].as_f64().unwrap_or(0.0) as f32,
            arr[1].as_f64().unwrap_or(0.0) as f32,
            arr[2].as_f64().unwrap_or(0.0) as f32,
        ];
    }
    if let Some(arr) = args["scale"].as_array().filter(|a| a.len() == 3) {
        layer.scale = [
            arr[0].as_f64().unwrap_or(1.0) as f32,
            arr[1].as_f64().unwrap_or(1.0) as f32,
            arr[2].as_f64().unwrap_or(1.0) as f32,
        ];
    }
    if let Some(inf) = args["inflate"].as_f64() {
        layer.inflate = inf as f32;
    }
    if args["bake_neutral"].as_bool().unwrap_or(false) {
        ws.bake_neutral_into_base();
    }
}

pub fn export_workspace_textures_shared(ws: &ArmorWorkspace, dir: &Path, prefix: &str) -> usize {
    let mut count = 0usize;
    let _ = fs::create_dir_all(dir);
    for (i, mat) in ws.mesh.materials.iter().enumerate() {
        let Some(ref tex) = mat.texture else { continue; };
        let Some(img) = image::RgbaImage::from_raw(tex.width, tex.height, tex.rgba.clone()) else { continue; };
        let mclean: String = mat
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let out = dir.join(format!("{prefix}_Slot{i}_{}_BaseColor.png", if mclean.is_empty() { "Mat" } else { &mclean }));
        if img.save(&out).is_ok() {
            count += 1;
        }
    }
    count
}

pub fn execute_export_tool(
    armor_set: &ArmorSet,
    sex: char,
    out_path: &Path,
    sidecar: bool,
    merge_slot: Option<&str>,
    export_set: bool,
) -> Result<Value, String> {
    if export_set {
        let dir = out_path;
        let _ = fs::create_dir_all(dir);
        let clean_name: String = armor_set
            .name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
            .collect();
        let base_name = if clean_name.is_empty() { "CustomArmorSet" } else { &clean_name };
        let mut exported = Vec::new();
        let mut tex_saved = 0usize;
        for slot in [ArmorSlot::Torso, ArmorSlot::Legs, ArmorSlot::Head] {
            if let Some(merged) = armor_set.merge_slot(slot, sex) {
                let out_glb = dir.join(format!("{base_name}_{}.glb", slot.as_str()));
                let (nv, nt, nm) = io_glb::export_glb_and_config(&merged, &out_glb)?;
                if sidecar {
                    tex_saved += export_workspace_textures_shared(
                        &merged,
                        &dir.join("Textures"),
                        &format!("{base_name}_{}", slot.as_str()),
                    );
                }
                exported.push(json!({
                    "slot": slot.as_str(),
                    "path": out_glb.display().to_string(),
                    "verts": nv,
                    "tris": nt,
                    "morphs": nm,
                }));
            }
        }
        let meta_path = dir.join(format!("{base_name}.jbmset.json"));
        let _ = armor_set.save_project(&meta_path);
        return Ok(json!({
            "set": armor_set.name,
            "exported_slots": exported,
            "textures": tex_saved,
            "jbmset_json": meta_path.display().to_string(),
        }));
    }
    if let Some(ms) = merge_slot {
        let slot = ArmorSlot::from_str(ms);
        let merged = armor_set
            .merge_slot(slot, sex)
            .ok_or_else(|| format!("No visible components in slot '{}'.", slot.as_str()))?;
        let (nv, nt, nm) = io_glb::export_glb_and_config(&merged, out_path)?;
        let mut tex_n = 0usize;
        if sidecar {
            if let Some(dir) = out_path.parent() {
                let stem = out_path.file_stem().unwrap_or_default().to_string_lossy();
                tex_n = export_workspace_textures_shared(&merged, dir, &stem);
            }
        }
        return Ok(json!({
            "exported": out_path.display().to_string(),
            "merged_slot": slot.as_str(),
            "verts": nv,
            "tris": nt,
            "morphs": nm,
            "textures": tex_n,
        }));
    }
    let ws = armor_set.active().map(|c| &c.workspace).ok_or("No active armor piece to export")?;
    let (nv, nt, nm) = io_glb::export_glb_and_config(ws, out_path)?;
    let mut tex_n = 0usize;
    if sidecar {
        if let Some(dir) = out_path.parent() {
            let stem = out_path.file_stem().unwrap_or_default().to_string_lossy();
            tex_n = export_workspace_textures_shared(ws, dir, &stem);
        }
    }
    Ok(json!({
        "exported": out_path.display().to_string(),
        "verts": nv,
        "tris": nt,
        "morphs": nm,
        "textures": tex_n,
    }))
}

pub fn apply_jbm_dye_args(armor_set: &mut ArmorSet, args: &Value) -> Result<String, String> {
    let all = args["all"].as_bool().unwrap_or(false);
    let mut notes = Vec::new();
    if args["auto_assign"].as_bool().unwrap_or(false) {
        let mut count = 0usize;
        if all {
            for c in &mut armor_set.components {
                if c.visible {
                    count += c.workspace.auto_assign_jbm_dyes(&[]);
                }
            }
        } else if let Some(c) = armor_set.active_mut() {
            count = c.workspace.auto_assign_jbm_dyes(&[]);
        } else {
            return Err("No active piece.".into());
        }
        notes.push(format!("auto-assigned {count} dye slot(s)"));
    }
    if let Some(pal_name) = args["palette"].as_str() {
        let pal = parse_dye_palette(pal_name)
            .ok_or_else(|| format!("Unknown dye palette '{pal_name}'."))?;
        if all {
            for c in &mut armor_set.components {
                if c.visible {
                    c.workspace.apply_dye_palette(pal);
                }
            }
        } else if let Some(c) = armor_set.active_mut() {
            c.workspace.apply_dye_palette(pal);
        } else {
            return Err("No active piece.".into());
        }
        notes.push(format!("applied palette '{}'", pal.name));
    }
    if let Some(cfg_obj) = args["jbm_config"].as_object() {
        let c = armor_set.active_mut().ok_or("No active piece")?;
        let cfg = &mut c.workspace.config;
        if let Some(s) = cfg_obj.get("asset_name").and_then(|v| v.as_str()) { cfg.asset_name = s.to_string(); }
        if let Some(s) = cfg_obj.get("target_mesh_path").and_then(|v| v.as_str()) { cfg.target_mesh_path = s.to_string(); }
        if let Some(s) = cfg_obj.get("slot").and_then(|v| v.as_str()) { cfg.slot = ArmorSlot::from_str(s); }
        if let Some(s) = cfg_obj.get("sex").and_then(|v| v.as_str()) {
            cfg.sex = if s.eq_ignore_ascii_case("M") { 'M' } else { 'F' };
        }
        if let Some(b) = cfg_obj.get("vanilla_compatible").and_then(|v| v.as_bool()) { cfg.vanilla_compatible = b; }
        if let Some(b) = cfg_obj.get("jbm_standard_shape").and_then(|v| v.as_bool()) { cfg.jbm_standard_shape = b; }
        if let Some(b) = cfg_obj.get("m429_morph_rules").and_then(|v| v.as_bool()) { cfg.m429_morph_rules = b; }
        if let Some(b) = cfg_obj.get("jiggle_enabled").and_then(|v| v.as_bool()) { cfg.jiggle_enabled = b; }
        if let Some(b) = cfg_obj.get("hide_hair").and_then(|v| v.as_bool()) { cfg.hide_hair = b; }
        if let Some(f) = cfg_obj.get("clearance_cm").and_then(|v| v.as_f64()) { cfg.clearance_cm = f as f32; }
        notes.push("updated jbm_config".into());
    }
    if let Some(add_obj) = args["add_material_slot"].as_object() {
        let c = armor_set.active_mut().ok_or("No active piece")?;
        let name = add_obj.get("name").and_then(|v| v.as_str()).unwrap_or("NewMaterial").to_string();
        let col = add_obj
            .get("base_color")
            .and_then(|v| v.as_array())
            .filter(|a| a.len() == 4)
            .map(|a| [
                a[0].as_f64().unwrap_or(0.6) as f32,
                a[1].as_f64().unwrap_or(0.6) as f32,
                a[2].as_f64().unwrap_or(0.6) as f32,
                a[3].as_f64().unwrap_or(1.0) as f32,
            ])
            .unwrap_or([0.65, 0.65, 0.68, 1.0]);
        let idx = c.workspace.add_material_slot(name, col);
        notes.push(format!("added material slot {idx}"));
    }
    if let Some(arr) = args["material_slots"].as_array() {
        let c = armor_set.active_mut().ok_or("No active piece")?;
        let mut updated = 0usize;
        for item in arr {
            let idx = item["index"].as_u64().unwrap_or(0) as usize;
            if let Some(slot) = c.workspace.config.material_slots.get_mut(idx) {
                if let Some(s) = item["name"].as_str() { slot.name = s.to_string(); }
                if let Some(ch) = item["dye_channel"].as_u64() { slot.dye_channel = (ch as u8).min(4); }
                if let Some(s) = item["color_param_name"].as_str() { slot.color_param_name = s.to_string(); }
                if let Some(s) = item["base_color_tex_param"].as_str() { slot.base_color_tex_param = s.to_string(); }
                if let Some(s) = item["normal_tex_param"].as_str() { slot.normal_tex_param = s.to_string(); }
                if let Some(s) = item["orm_tex_param"].as_str() { slot.orm_tex_param = s.to_string(); }
                if let Some(s) = item["tint_mask_tex_param"].as_str() { slot.tint_mask_tex_param = s.to_string(); }
                if let Some(a) = item["base_color"].as_array().filter(|a| a.len() == 4) {
                    slot.base_color = [
                        a[0].as_f64().unwrap_or(1.0) as f32,
                        a[1].as_f64().unwrap_or(1.0) as f32,
                        a[2].as_f64().unwrap_or(1.0) as f32,
                        a[3].as_f64().unwrap_or(1.0) as f32,
                    ];
                }
                if let Some(f) = item["metallic"].as_f64() { slot.metallic = (f as f32).clamp(0.0, 1.0); }
                if let Some(f) = item["roughness"].as_f64() { slot.roughness = (f as f32).clamp(0.04, 1.0); }
                if let Some(a) = item["preview_dye_rgb"].as_array().filter(|a| a.len() == 3) {
                    slot.preview_dye_rgb = [
                        (a[0].as_f64().unwrap_or(0.6) as f32).clamp(0.0, 1.0),
                        (a[1].as_f64().unwrap_or(0.3) as f32).clamp(0.0, 1.0),
                        (a[2].as_f64().unwrap_or(0.8) as f32).clamp(0.0, 1.0),
                    ];
                }
                if let Some(f) = item["preview_dye_strength"].as_f64() {
                    slot.preview_dye_strength = (f as f32).clamp(0.0, 1.0);
                }
                updated += 1;
            }
        }
        notes.push(format!("updated {updated} material slot(s)"));
    }
    if notes.is_empty() {
        Ok("No JBM/Dye changes specified.".into())
    } else {
        Ok(notes.join(", "))
    }
}

pub fn apply_manage_piece_args(
    armor_set: &mut ArmorSet,
    body_opt: Option<&Mesh3D>,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    args: &Value,
) -> Result<String, String> {
    let action = args["action"].as_str().ok_or("Missing 'action'")?;
    let idx_opt = args["index"].as_u64().map(|i| i as usize).or(armor_set.active_idx);
    match action {
        "clear_all" => {
            armor_set.components.clear();
            armor_set.active_idx = None;
            return Ok("Cleared all armor components.".into());
        }
        _ => {}
    }
    let idx = idx_opt.ok_or("No active piece")?;
    if idx >= armor_set.components.len() {
        return Err(format!("Component index {idx} out of range"));
    }
    match action {
        "visibility" => {
            let v = args["visible"].as_bool().unwrap_or(!armor_set.components[idx].visible);
            armor_set.components[idx].visible = v;
            Ok(format!("Set '{}' visibility to {v}.", armor_set.components[idx].name))
        }
        "rename" => {
            let n = args["name"].as_str().ok_or("Missing 'name'")?.to_string();
            armor_set.components[idx].name = n.clone();
            armor_set.components[idx].workspace.config.asset_name = n.clone();
            Ok(format!("Renamed component {idx} to '{n}'."))
        }
        "set_group" => {
            let g = args["set_group"].as_str().ok_or("Missing 'set_group'")?.to_string();
            armor_set.components[idx].set_group = g.clone();
            Ok(format!("Assigned '{}' to group '{g}'.", armor_set.components[idx].name))
        }
        "highlight_color" => {
            if let Some(col) = parse_highlight_color(&args["color"]) {
                armor_set.components[idx].highlight_color = col;
            }
            if let Some(en) = args["highlight_enabled"].as_bool() {
                armor_set.components[idx].highlight_enabled = en;
            }
            Ok(format!("Updated highlight color on '{}'.", armor_set.components[idx].name))
        }
        "duplicate" => {
            let ni = armor_set.duplicate_component(idx).ok_or("Duplicate failed")?;
            Ok(format!("Duplicated component to index {ni} ('{}').", armor_set.components[ni].name))
        }
        "mirror_x" => {
            let ni = armor_set.mirror_component_lr(idx).ok_or("Mirror failed")?;
            armor_set.components[ni].workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Created X-mirrored twin at index {ni} ('{}').", armor_set.components[ni].name))
        }
        "remove" => {
            let name = armor_set.components[idx].name.clone();
            armor_set.remove_component(idx);
            Ok(format!("Removed component '{name}'."))
        }
        "undo" => {
            let ok = armor_set.components[idx].workspace.do_undo();
            if ok {
                armor_set.components[idx].workspace.evaluate(jbm_f, sliders, true);
            }
            Ok(if ok { "Undid last edit.".into() } else { "Nothing to undo.".into() })
        }
        "redo" => {
            let ok = armor_set.components[idx].workspace.do_redo();
            if ok {
                armor_set.components[idx].workspace.evaluate(jbm_f, sliders, true);
            }
            Ok(if ok { "Redid edit.".into() } else { "Nothing to redo.".into() })
        }
        "reset_neutral" => {
            let ws = &mut armor_set.components[idx].workspace;
            ws.push_undo();
            ws.neutral = Default::default();
            ws.evaluate(jbm_f, sliders, true);
            Ok("Reset neutral transforms & sculpt.".into())
        }
        "reset_all_edits" => {
            let ws = &mut armor_set.components[idx].workspace;
            ws.push_undo();
            ws.neutral = Default::default();
            ws.morph_edits.clear();
            ws.mesh.deleted_tris.fill(false);
            ws.evaluate(jbm_f, sliders, true);
            Ok("Reset all neutral, morph, and cut edits.".into())
        }
        "bake_neutral" => {
            let ws = &mut armor_set.components[idx].workspace;
            ws.bake_neutral_into_base();
            ws.evaluate(jbm_f, sliders, true);
            Ok("Baked neutral edits permanently into base geometry.".into())
        }
        "reproject_morphs" => {
            let body = body_opt.ok_or("No body loaded to project morphs from.")?;
            let ws = &mut armor_set.components[idx].workspace;
            ws.project_jbm_morphs_from_body(body, sex);
            ws.evaluate(jbm_f, sliders, true);
            Ok(format!("Re-projected {} JBM morphs from active body.", ws.mesh.morphs.len()))
        }
        "auto_align_slot" => {
            let ws = &mut armor_set.components[idx].workspace;
            let slot = ws.config.slot;
            ws.push_undo();
            ws.auto_align_to_slot(slot);
            ws.evaluate(jbm_f, sliders, true);
            Ok(format!("Auto-aligned piece to {} slot.", slot.as_str()))
        }
        other => Err(format!("Unknown manage_piece action '{other}'")),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn apply_sculpt_and_mask_args(
    armor_set: &mut ArmorSet,
    body_opt: Option<&Mesh3D>,
    head_opt: Option<&Mesh3D>,
    sex: char,
    jbm_f: bool,
    sliders: &HashMap<String, f32>,
    edit_target: &mut String,
    args: &Value,
) -> Result<String, String> {
    let action = args["action"].as_str().ok_or("Missing 'action'")?;
    if let Some(et) = args["edit_target"].as_str() {
        *edit_target = et.to_string();
    }
    let target = edit_target.clone();
    let all = args["all"].as_bool().unwrap_or(false);
    match action {
        "set_tool" => Ok(format!("Updated tool settings (edit_target='{target}').")),
        "form_shape" => {
            let body = body_opt.ok_or("No body loaded")?;
            let clr = (args["clearance_cm"].as_f64().unwrap_or(0.55) as f32).clamp(0.15, 3.0);
            let strength = (args["strength"].as_f64().unwrap_or(0.85) as f32).clamp(0.05, 1.0);
            let max_pull = (args["max_pull_cm"].as_f64().unwrap_or(14.0) as f32).clamp(1.0, 40.0);
            let preserve = (args["preserve_details"].as_f64().unwrap_or(0.85) as f32).clamp(0.0, 1.0);
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let ref_m = if c.anchor == BodyAnchor::Head { head_opt.unwrap_or(body) } else { body };
            c.workspace.push_undo();
            let n = c.workspace.form_shape_to_body(ref_m, &target, clr, strength, max_pull, preserve);
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Form Shape conformed {n} vertices onto body (clearance {clr:.2} cm)."))
        }
        "restore_details" => {
            let amount = (args["amount"].as_f64().unwrap_or(0.65) as f32).clamp(0.05, 1.0);
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.push_undo();
            let n = c.workspace.restore_all_details(&target, amount);
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Restored surface relief details on {n} vertices."))
        }
        "clean_clip" => {
            let body = body_opt.ok_or("No body loaded")?;
            let clr = (args["clearance_cm"].as_f64().unwrap_or(0.55) as f32).clamp(0.15, 3.0);
            let idxs: Vec<usize> = if all {
                (0..armor_set.components.len()).filter(|&i| armor_set.components[i].visible).collect()
            } else {
                armor_set.active_idx.into_iter().collect()
            };
            if idxs.is_empty() { return Err("No active piece".into()); }
            let mut total = 0usize;
            for i in idxs {
                let c = &mut armor_set.components[i];
                let ref_m = if c.anchor == BodyAnchor::Head { head_opt.unwrap_or(body) } else { body };
                c.workspace.push_undo();
                total += c.workspace.clamp_layer_to_skin(ref_m, &target, clr, None);
                c.workspace.evaluate(jbm_f, sliders, true);
            }
            Ok(format!("Cleaned {total} clipping vertices to {clr:.2} cm clearance."))
        }
        "clean_geometry" => {
            let rem = args["remove_tiny_islands"].as_bool().unwrap_or(true);
            let idxs: Vec<usize> = if all {
                (0..armor_set.components.len()).collect()
            } else {
                armor_set.active_idx.into_iter().collect()
            };
            if idxs.is_empty() { return Err("No active piece".into()); }
            let (mut rt, mut ri, mut rv) = (0, 0, 0);
            for i in idxs {
                let c = &mut armor_set.components[i];
                let (t, isl, v) = c.workspace.cleanup_geometry(rem);
                if let Some(b) = body_opt {
                    c.workspace.project_jbm_morphs_from_body(b, sex);
                }
                c.workspace.evaluate(jbm_f, sliders, true);
                rt += t; ri += isl; rv += v;
            }
            Ok(format!("Cleaned geometry: removed {rt} tris, {ri} tiny islands, {rv} verts."))
        }
        "polish" => {
            let body = body_opt.ok_or("No body loaded")?;
            let idxs: Vec<usize> = if all {
                (0..armor_set.components.len()).filter(|&i| armor_set.components[i].visible).collect()
            } else {
                armor_set.active_idx.into_iter().collect()
            };
            if idxs.is_empty() { return Err("No active piece".into()); }
            let mut clamped = 0usize;
            for i in idxs {
                let c = &mut armor_set.components[i];
                let ref_m = if c.anchor == BodyAnchor::Head { head_opt.unwrap_or(body) } else { body };
                c.workspace.push_undo();
                let _ = c.workspace.cleanup_geometry(true);
                let _ = smart_fit::apply_arap_warp_free_conform(&mut c.workspace, ref_m, &target, 0.55, 0.72, 0.55, 0.88, 3);
                clamped += c.workspace.clamp_layer_to_skin(ref_m, &target, 0.55, None);
                c.workspace.project_jbm_morphs_from_body(body, sex);
                c.workspace.evaluate(jbm_f, sliders, true);
            }
            Ok(format!("Polished armor (ARAP + clean + {clamped} clip-clamped verts)."))
        }
        "strip_inner_wall" => {
            let body = body_opt.ok_or("No body loaded")?;
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.strip_inner_hollow_wall(body);
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Stripped {n} inner hollow wall triangles."))
        }
        "select_band" => {
            let z1 = args["z_min"].as_f64().ok_or("Missing 'z_min'")? as f32;
            let z2 = args["z_max"].as_f64().ok_or("Missing 'z_max'")? as f32;
            let y_range = match (args["y_min"].as_f64(), args["y_max"].as_f64()) {
                (Some(a), Some(b)) => Some((a as f32, b as f32)),
                _ => None,
            };
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.select_region_band(z1, z2, y_range);
            Ok(format!("Selected {n} triangles in Z [{z1:.1}, {z2:.1}]."))
        }
        "grow_selection" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.grow_face_selection();
            Ok(format!("Selection grown to {n} triangles."))
        }
        "invert_selection" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.invert_face_selection();
            Ok(format!("Inverted selection ({n} triangles selected)."))
        }
        "clear_selection" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.clear_face_selection();
            Ok("Cleared face selection.".into())
        }
        "delete_selected_faces" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.delete_selected_faces();
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Deleted {n} selected faces."))
        }
        "keep_only_selected_faces" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.keep_only_selected_faces();
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Trimmed {n} unselected faces (kept selection only)."))
        }
        "restore_cut_faces" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.restore_cut_faces();
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok("Restored all cut/deleted faces.".into())
        }
        "detach_selected" => {
            let idx = armor_set.active_idx.ok_or("No active piece")?;
            let default_name = format!("{}_Part", armor_set.components[idx].name);
            let new_name = args["name"].as_str().unwrap_or(&default_name).to_string();
            let src_file = armor_set.components[idx].source_file.clone();
            let src_group = armor_set.components[idx].set_group.clone();
            let detached = armor_set.components[idx]
                .workspace
                .detach_selected_as_mesh(new_name.clone())
                .ok_or("No faces selected to detach.")?;
            armor_set.components[idx].workspace.evaluate(jbm_f, sliders, true);
            let anchor = smart_fit::classify_armor_geometry(&detached, &new_name);
            let mut ws = ArmorWorkspace::from_mesh(detached, anchor.default_slot(), sex, None);
            ws.config.asset_name = new_name.clone();
            if let Some(b) = body_opt {
                ws.project_jbm_morphs_from_body(b, sex);
            }
            ws.evaluate(jbm_f, sliders, true);
            let ni = armor_set.add_component(new_name.clone(), anchor, src_file, ws);
            armor_set.components[ni].set_group = src_group;
            Ok(format!("Detached selection into component '{new_name}' (index {ni})."))
        }
        "assign_selected_material" => {
            let mat_idx = args["material_index"].as_u64().ok_or("Missing 'material_index'")? as u32;
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.assign_selected_to_material(mat_idx);
            Ok(format!("Assigned {n} selected faces to material slot {mat_idx}."))
        }
        "freeze_selected" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let nv = c.workspace.mesh.working_pos.len();
            if c.workspace.mesh.masked_verts.len() != nv {
                c.workspace.mesh.masked_verts = vec![0.0; nv];
            }
            let mut count = 0usize;
            for t in 0..(c.workspace.mesh.indices.len() / 3) {
                if !c.workspace.mesh.deleted_tris[t] && c.workspace.mesh.selected_tris[t] {
                    for k in 0..3 {
                        let vi = c.workspace.mesh.indices[t * 3 + k] as usize;
                        if c.workspace.mesh.masked_verts[vi] < 1.0 {
                            c.workspace.mesh.masked_verts[vi] = 1.0;
                            count += 1;
                        }
                    }
                }
            }
            Ok(format!("Froze {count} vertices from current selection."))
        }
        "blur_mask" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.blur_mask();
            Ok("Feathered/blurred freeze mask.".into())
        }
        "invert_mask" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.invert_mask();
            Ok("Inverted freeze mask.".into())
        }
        "clear_mask" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.clear_mask();
            Ok("Cleared freeze mask.".into())
        }
        "pin_selected_rigid" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            let n = c.workspace.pin_selected_as_rigid_prop();
            Ok(format!("Pinned {n} selected vertices as a rigid prop."))
        }
        "clear_rigid_props" => {
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.clear_rigid_props();
            Ok("Cleared all pinned rigid props.".into())
        }
        "brush_stroke" => {
            let center_arr = args["center"].as_array().filter(|a| a.len() == 3).ok_or("Missing 'center': [x,y,z]")?;
            let center = Vec3::new(
                center_arr[0].as_f64().unwrap_or(0.0) as f32,
                center_arr[1].as_f64().unwrap_or(0.0) as f32,
                center_arr[2].as_f64().unwrap_or(0.0) as f32,
            );
            let mode_str = args["mode"].as_str().unwrap_or("push").to_ascii_lowercase();
            let radius = (args["brush_radius"].as_f64().unwrap_or(8.0) as f32).clamp(0.5, 40.0);
            let strength = (args["strength"].as_f64().or_else(|| args["brush_strength"].as_f64()).unwrap_or(0.45) as f32).clamp(0.05, 1.0);
            let sym = args["symmetry_x"].as_bool().unwrap_or(true);
            let skin_stop = args["skin_stop"].as_bool().unwrap_or(true);
            let clr = (args["clearance_cm"].as_f64().unwrap_or(0.55) as f32).clamp(0.15, 3.0);
            let c = armor_set.active_mut().ok_or("No active piece")?;
            c.workspace.push_undo();
            match mode_str.as_str() {
                "mask" => {
                    c.workspace.paint_mask_verts(center, radius, true, strength, sym);
                }
                "unmask" => {
                    c.workspace.paint_mask_verts(center, radius, false, strength, sym);
                }
                "skin_clean" | "skin_push" | "shrink" => {
                    let body = body_opt.ok_or("No body loaded for skin-safe brush")?;
                    let sm = parse_sculpt_mode(&mode_str).unwrap_or(SculptMode::SkinClean);
                    c.workspace.apply_skin_safe_brush(body, &target, 1.0, sm, center, radius, strength, clr, false, sym);
                }
                "grab" | "stretch" => {
                    let d_arr = args["delta"].as_array().filter(|a| a.len() == 3).ok_or("Missing 'delta': [dx,dy,dz] for grab/stretch")?;
                    let delta = Vec3::new(
                        d_arr[0].as_f64().unwrap_or(0.0) as f32,
                        d_arr[1].as_f64().unwrap_or(0.0) as f32,
                        d_arr[2].as_f64().unwrap_or(0.0) as f32,
                    );
                    let pos = c.workspace.mesh.working_pos.clone();
                    let mask = c.workspace.mesh.masked_verts.clone();
                    let r2 = radius * radius;
                    let centers = if sym { vec![(center, delta), (Vec3::new(-center.x, center.y, center.z), Vec3::new(-delta.x, delta.y, delta.z))] } else { vec![(center, delta)] };
                    let layer = c.workspace.layer_mut(&target);
                    for (ctr, dvec) in centers {
                        for (i, &p) in pos.iter().enumerate() {
                            let d2 = (p - ctr).len_sq();
                            if d2 < r2 {
                                let free_w = 1.0 - mask.get(i).copied().unwrap_or(0.0);
                                let w = crate::mesh::brush_falloff(d2.sqrt(), radius) * strength * free_w;
                                if w > 1e-4 {
                                    let e = layer.sculpt.entry(i as u32).or_insert([0.0; 3]);
                                    e[0] += dvec.x * w;
                                    e[1] += dvec.y * w;
                                    e[2] += dvec.z * w;
                                }
                            }
                        }
                    }
                    c.workspace.sync_seam_sculpt(&target);
                    if skin_stop {
                        if let Some(b) = body_opt {
                            let _ = c.workspace.clamp_layer_to_skin(b, &target, clr, None);
                        }
                    }
                }
                _ => {
                    let invert = mode_str == "pull";
                    let sm = if mode_str == "smooth" { SculptMode::Smooth } else { SculptMode::Push };
                    c.workspace.apply_sculpt_brush(&target, 1.0, sm, center, radius, strength, invert, sym);
                    if skin_stop {
                        if let Some(b) = body_opt {
                            let _ = c.workspace.clamp_layer_to_skin(b, &target, clr, None);
                        }
                    }
                }
            }
            c.workspace.evaluate(jbm_f, sliders, true);
            Ok(format!("Applied '{mode_str}' brush stroke at [{:.1},{:.1},{:.1}] (r={radius:.1}).", center.x, center.y, center.z))
        }
        other => Err(format!("Unknown sculpt_and_mask action '{other}'")),
    }
}

pub fn apply_animation_args_basic(
    animations: &mut Vec<AnimationClip>,
    active_anim_idx: &mut usize,
    args: &Value,
) -> Result<Value, String> {
    let action = args["action"].as_str().ok_or("Missing 'action'")?;
    match action {
        "list" => {
            let clips: Vec<Value> = animations
                .iter()
                .enumerate()
                .map(|(i, c)| json!({ "index": i, "name": c.name, "duration": c.duration }))
                .collect();
            Ok(json!({ "active_index": *active_anim_idx, "clips": clips }))
        }
        "select" => {
            if let Some(i) = args["index"].as_u64() {
                if (i as usize) < animations.len() {
                    *active_anim_idx = i as usize;
                } else {
                    return Err(format!("Animation index {i} out of range"));
                }
            } else if let Some(n) = args["name"].as_str() {
                let q = n.to_ascii_lowercase();
                if let Some(i) = animations.iter().position(|c| c.name.to_ascii_lowercase().contains(&q)) {
                    *active_anim_idx = i;
                } else {
                    return Err(format!("No animation matching '{n}'"));
                }
            }
            Ok(json!({
                "active_index": *active_anim_idx,
                "active_name": animations.get(*active_anim_idx).map(|c| c.name.as_str()).unwrap_or("Rest Pose"),
            }))
        }
        "reset_pose" => {
            *active_anim_idx = 0;
            Ok(json!({ "active_index": 0, "active_name": "Rest Pose" }))
        }
        "import" => {
            let p = PathBuf::from(args["path"].as_str().ok_or("Missing 'path'")?);
            let ext = p.extension().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let clips = if ext == "json" || p.to_string_lossy().to_ascii_lowercase().ends_with(".jbmanim.json") {
                vec![load_animation_archive(&p)?]
            } else {
                load_glb_animations(&p)?
            };
            let added = clips.len();
            for clip in clips {
                animations.push(clip);
            }
            if added > 0 {
                *active_anim_idx = animations.len() - 1;
            }
            Ok(json!({ "imported": added, "active_index": *active_anim_idx }))
        }
        "save_archive" => {
            let clip = animations.get(*active_anim_idx).ok_or("No active animation")?;
            let p = PathBuf::from(args["path"].as_str().ok_or("Missing 'path'")?);
            save_animation_archive(clip, &p)?;
            Ok(json!({ "saved": p.display().to_string(), "name": clip.name }))
        }
        "play" | "pause" | "set_time" => Ok(json!({
            "active_index": *active_anim_idx,
            "note": "Playback timer updated (live animation rendering requires GUI viewport).",
        })),
        other => Err(format!("Unknown animation action '{other}'")),
    }
}

#[allow(clippy::type_complexity)]
pub fn execute_setup_sync_tool(
    root: &Path,
    args: &Value,
    bodies_slot: Option<(
        &mut Option<Mesh3D>,
        &mut Option<Mesh3D>,
        &mut Option<Mesh3D>,
        &mut Option<Mesh3D>,
        &mut Vec<String>,
        &mut Vec<String>,
    )>,
) -> Result<Value, String> {
    let action = args["action"].as_str().ok_or("Missing 'action'")?;
    let cfg = updater::load_config();
    match action {
        "status" => {
            let bdir = updater::bodies_cache_dir();
            let jdir = updater::jbm_data_dir();
            Ok(json!({
                "app_version": updater::APP_VERSION,
                "setup_complete": cfg.setup_complete,
                "appdata_dir": updater::app_data_dir().display().to_string(),
                "female_body_cached": bdir.join("female.jbm3").is_file(),
                "male_body_cached": bdir.join("male.jbm3").is_file(),
                "jbm_morphs_version": cfg.installed_morphs_version,
                "rsdw_version": cfg.installed_rsdw_version,
                "female_npz_cached": jdir.join("Female.npz").is_file(),
                "male_npz_cached": jdir.join("Male.npz").is_file(),
            }))
        }
        "reload_bodies" => {
            let force = args["force_refresh"].as_bool().unwrap_or(false);
            let _ = conversion::preview_bodies(root, force)?;
            let (fb, fh, mb, mh, fm, mm) = load_cached_bodies_and_morphs();
            let f_ok = fb.is_some();
            let m_ok = mb.is_some();
            let fm_n = fm.len();
            let mm_n = mm.len();
            if let Some((fb_s, fh_s, mb_s, mh_s, fm_s, mm_s)) = bodies_slot {
                *fb_s = fb;
                *fh_s = fh;
                *mb_s = mb;
                *mh_s = mh;
                *fm_s = fm;
                *mm_s = mm;
            }
            Ok(json!({ "female_loaded": f_ok, "male_loaded": m_ok, "female_morphs": fm_n, "male_morphs": mm_n }))
        }
        "sync_rsdw" => {
            let res = updater::sync_rsdw_archive(&cfg.rsdw_repo, &cfg.rsdw_branch)?;
            runtime::configure_game();
            Ok(json!({
                "dataset_version": res.dataset_version,
                "downloaded": res.downloaded,
                "up_to_date": res.up_to_date,
                "usmap": res.usmap_name,
            }))
        }
        "sync_jbm_morphs" => {
            let res = updater::pull_latest_jbm_morphs(&cfg.morphs_repo, &cfg.morphs_tag)?;
            Ok(json!({
                "version": res.version,
                "downloaded": res.downloaded,
                "up_to_date": res.up_to_date,
                "notes": res.notes,
            }))
        }
        "check_updates" => {
            let info = updater::check_app_update(&cfg.app_repo)?;
            Ok(json!({
                "current": info.current_version,
                "latest_tag": info.latest_tag,
                "is_newer": info.is_newer,
                "asset_url": info.asset_url,
                "release_url": info.release_url,
            }))
        }
        "list_vanilla_catalog" => {
            let cat = jbm_morphs::load_vanilla_armor_catalog(&updater::jbm_data_dir(), root);
            let items: Vec<Value> = cat
                .iter()
                .map(|e| json!({ "path": e.path, "slot": e.slot, "sex": e.sex, "skeleton": e.skeleton, "bones": e.bones, "morphs": e.morphs }))
                .collect();
            Ok(json!({ "count": items.len(), "entries": items }))
        }
        other => Err(format!("Unknown setup_sync action '{other}'")),
    }
}

pub fn build_controls_catalog(female_morphs: &[String], male_morphs: &[String]) -> Value {
    let tools = mcp_tools_list();
    let tool_names: Vec<String> = tools
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| t["name"].as_str().map(String::from))
        .collect();
    let palettes: Vec<&str> = JBM_DYE_PALETTES.iter().map(|p| p.name).collect();
    let anchors: Vec<String> = BodyAnchor::ALL.iter().map(|a| format!("{a:?} ({})", a.label())).collect();
    json!({
        "app": "JBM Armour Studio",
        "version": updater::APP_VERSION,
        "tool_count": tool_names.len(),
        "tools": tool_names,
        "workspace_tabs": ["pak_trio", "studio", "setup"],
        "inspector_tabs": ["transform", "sculpt", "morphs", "jbm_dye", "export", "script_mcp"],
        "body_modes": ["vanilla_female", "jbm_female", "vanilla_male"],
        "morph_presets": ["Neutral", "JBM Std", "Curvy", "Busty", "Athletic", "Heavy"],
        "dye_palettes": palettes,
        "camera_presets": ["full", "torso", "head", "legs", "front", "back", "3q_front", "3q_back", "side", "left", "right", "bust", "waist", "hips", "back_waist"],
        "light_presets": ["studio_bright", "neutral_daylight", "dramatic_hero", "dungeon_torch"],
        "sculpt_modes": ["orbit", "move", "rotate", "scale", "push", "grab", "stretch", "smooth", "skin_clean", "skin_push", "shrink", "form_shape", "restore_details", "select_faces", "mask", "cage"],
        "highlight_presets": ["Aqua", "Gold", "Coral", "Violet", "Emerald", "Sky"],
        "body_anchors": anchors,
        "female_morphs": female_morphs,
        "male_morphs": male_morphs,
    })
}

pub fn parse_anchor_name(s: &str) -> Option<BodyAnchor> {
    let l = s.trim().to_ascii_lowercase();
    if l.is_empty() {
        return None;
    }
    match l.as_str() {
        "dress" | "tunic" | "robe" | "bodice" => return Some(BodyAnchor::DressTunic),
        "lshoulder" | "leftshoulder" => return Some(BodyAnchor::LeftShoulder),
        "rshoulder" | "rightshoulder" => return Some(BodyAnchor::RightShoulder),
        "lbracer" | "leftbracer" => return Some(BodyAnchor::LeftBracer),
        "rbracer" | "rightbracer" => return Some(BodyAnchor::RightBracer),
        "lboot" | "leftboot" => return Some(BodyAnchor::LeftBoot),
        "rboot" | "rightboot" => return Some(BodyAnchor::RightBoot),
        "full" | "fullbody" => return Some(BodyAnchor::FullBody),
        _ => {}
    }
    for &a in BodyAnchor::ALL {
        if format!("{a:?}").to_ascii_lowercase() == l || a.label().to_ascii_lowercase().contains(&l) {
            return Some(a);
        }
    }
    None
}

pub fn apply_morph_preset_map(sliders: &mut HashMap<String, f32>, preset: &str) {
    sliders.clear();
    match preset.trim().to_ascii_lowercase().as_str() {
        "busty" => {
            sliders.insert("JBM_F_BreastVolume".into(), 1.0);
            sliders.insert("JBM_F_BreastProjection".into(), 0.75);
            sliders.insert("JBM_F_BreastFullness".into(), 0.65);
        }
        "curvy" => {
            sliders.insert("JBM_F_BreastVolume".into(), 0.85);
            sliders.insert("JBM_F_BreastProjection".into(), 0.55);
            sliders.insert("JBM_F_HipWidth".into(), 0.80);
            sliders.insert("JBM_F_GluteGains".into(), 0.85);
            sliders.insert("JBM_F_QuadGains".into(), 0.55);
            sliders.insert("JBBB_WaistWidth".into(), -0.50);
        }
        "athletic" => {
            sliders.insert("JBM_F_MuscleGain".into(), 0.85);
            sliders.insert("JBM_F_VTaper".into(), 0.70);
            sliders.insert("JBM_F_QuadGains".into(), 0.65);
            sliders.insert("JBM_F_CalfGains".into(), 0.50);
            sliders.insert("JBM_F_BodyLean".into(), 0.60);
            sliders.insert("GB_MuscleGain".into(), 0.85);
            sliders.insert("GB_VTaper".into(), 0.75);
        }
        "heavy" => {
            sliders.insert("JBM_F_BodyFat".into(), 0.85);
            sliders.insert("JBM_F_ChestDay".into(), 0.55);
            sliders.insert("JBM_F_HipWidth".into(), 0.75);
            sliders.insert("JBBB_BellyProjection".into(), 0.70);
            sliders.insert("GB_BodyFat".into(), 0.85);
            sliders.insert("GB_ChestDay".into(), 0.65);
        }
        _ => {}
    }
}

pub fn script_step_to_tool(step: &scripting::ScriptStep) -> (&'static str, Value) {
    use scripting::ScriptStep::*;
    match step {
        ImportMesh { path } => ("studio_import_mesh", json!({ "path": path })),
        SelectPiece { name, index } => ("studio_select_piece", json!({ "name": name, "index": index })),
        SetAnchor { anchor } => ("studio_select_piece", json!({ "anchor": anchor })),
        SplitParts => ("studio_split_parts", json!({})),
        Transform { translate, rotate_deg, scale, inflate } => (
            "studio_transform_piece",
            json!({ "translate": translate, "rotate_deg": rotate_deg, "scale": scale, "inflate": inflate }),
        ),
        SmartFit { style, clearance_cm, conform, fit_all } => (
            "studio_smart_fit",
            json!({ "style": style, "clearance_cm": clearance_cm, "conform": conform, "fit_all": fit_all }),
        ),
        ConformArap { clearance_cm, rigidity, conform_strength, preserve_details, iterations, fit_all } => (
            "studio_conform_arap",
            json!({
                "clearance_cm": clearance_cm,
                "rigidity": rigidity,
                "conform_strength": conform_strength,
                "preserve_details": preserve_details,
                "iterations": iterations,
                "fit_all": fit_all,
            }),
        ),
        RestoreDetails { amount } => (
            "studio_conform_arap",
            json!({ "clearance_cm": 0.45, "rigidity": 0.92, "conform_strength": 0.0, "preserve_details": amount, "iterations": 1 }),
        ),
        SetMorphPreset { preset } => ("studio_set_morphs", json!({ "preset": preset })),
        SetMorphSlider { name, value } => ("studio_set_morphs", json!({ "sliders": { name: value } })),
        SetView { camera, highlight, stretch_map, outline, skeleton, body_mode } => {
            if let Some(bm) = body_mode {
                let _ = bm;
            }
            (
                "studio_set_view",
                json!({
                    "camera": camera,
                    "highlight": highlight,
                    "stretch_map": stretch_map,
                    "outline": outline,
                    "skeleton": skeleton,
                    "body_mode": body_mode,
                }),
            )
        }
        ExportGlb { out_path, sidecar_textures } => (
            "studio_export",
            json!({ "out_path": out_path, "sidecar_textures": sidecar_textures }),
        ),
    }
}

/// Runs a standard MCP JSON-RPC 2.0 server over stdio (`--mcp`).
/// Automatically proxies tool calls into the live GUI bridge (`127.0.0.1:47832`) when open,
/// or executes headlessly in-process when the GUI is not running!
pub fn run_stdio_mcp_server(port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    let mut headless: Option<HeadlessSession> = None;

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe || e.raw_os_error() == Some(109) => break,
            Err(e) => return Err(e.into()),
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(req) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let is_notification = req.get("id").is_none() || req.get("method").and_then(|v| v.as_str()) == Some("notifications/initialized");
        // Try forwarding to the live GUI Studio window first if it's a tool call!
        let resp = if req.get("method").and_then(|v| v.as_str()) == Some("tools/call") {
            if let Some(live_resp) = forward_to_live_gui(port, &req) {
                live_resp
            } else {
                let sess = headless.get_or_insert_with(HeadlessSession::load_from_appdata);
                dispatch_mcp_jsonrpc(&req, |name, args| sess.execute_tool(name, args))
            }
        } else {
            dispatch_mcp_jsonrpc(&req, |name, args| {
                let sess = headless.get_or_insert_with(HeadlessSession::load_from_appdata);
                sess.execute_tool(name, args)
            })
        };
        if !is_notification {
            writeln!(stdout, "{}", serde_json::to_string(&resp)?)?;
            stdout.flush()?;
        }
    }
    Ok(())
}

/// Runs a `.jbmscript.json` file headlessly from the CLI (`--run-script <path>`).
pub fn run_cli_script(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let mut sess = HeadlessSession::load_from_appdata();
    let res = sess.execute_tool("studio_run_script", json!({ "path": path.display().to_string() }))?;
    println!("{}", serde_json::to_string_pretty(&res)?);
    Ok(())
}

/// Runs a Studio `Cmd>` command from the CLI (`--cmd "<command>"`).
/// Automatically forwards to a live open GUI window on `127.0.0.1:port` if running,
/// otherwise executes headlessly!
pub fn run_cli_command(command: &str, port: u16) -> Result<(), Box<dyn std::error::Error>> {
    let req = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "studio_command", "arguments": { "command": command } }
    });
    if let Some(resp) = forward_to_live_gui(port, &req) {
        println!("{}", serde_json::to_string_pretty(&resp)?);
        return Ok(());
    }
    let mut sess = HeadlessSession::load_from_appdata();
    let res = sess.execute_tool("studio_command", json!({ "command": command }))?;
    println!("{}", serde_json::to_string_pretty(&res)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_jsonrpc_initialize_and_tools_list_valid() {
        let init = dispatch_mcp_jsonrpc(&json!({"jsonrpc":"2.0","id":1,"method":"initialize"}), |_, _| Ok(json!({})));
        assert_eq!(init["result"]["serverInfo"]["name"], "jbm-armour-studio");
        let list = dispatch_mcp_jsonrpc(&json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), |_, _| Ok(json!({})));
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 32);
        for required in [
            "studio_get_state",
            "studio_pak_scan",
            "studio_pak_select",
            "studio_pak_open_studio",
            "studio_pak_convert",
            "studio_auto_jbm",
            "studio_sweep_sliders",
            "studio_autofix_sliders",
            "studio_configure_jbm_dye",
            "studio_manage_piece",
            "studio_sculpt_and_mask",
            "studio_animation",
            "studio_project",
            "studio_setup_sync",
            "studio_list_controls",
        ] {
            assert!(
                tools.iter().any(|t| t["name"] == required),
                "Missing expected MCP tool: {required}"
            );
        }
    }

    #[test]
    fn headless_mcp_controls_roundtrip_end_to_end() {
        let armor = Mesh3D::new(
            "Torva_Platebody".into(),
            vec![
                Vec3::new(-10.0, 12.0, 100.0),
                Vec3::new(10.0, 12.0, 100.0),
                Vec3::new(0.0, 12.0, 130.0),
            ],
            Vec::new(),
            Vec::new(),
            vec![0, 1, 2],
            vec![0],
            vec![crate::mesh::MaterialData {
                name: "MI_Torva_Trim_Gold".into(),
                base_color: [0.8, 0.7, 0.3, 1.0],
                texture: None,
            }],
            Vec::new(),
        );
        let ws = ArmorWorkspace::from_mesh(armor, ArmorSlot::Torso, 'F', None);
        let mut set = ArmorSet::default();
        set.add_component("Torva Platebody".into(), BodyAnchor::Torso, None, ws);
        let mut sess = HeadlessSession {
            root: PathBuf::from("."),
            female_body: None,
            female_head: None,
            male_body: None,
            male_head: None,
            female_morph_names: vec!["JBM_F_BreastVolume".into()],
            male_morph_names: vec!["GB_ChestDay".into()],
            body_mode: "jbm_female".into(),
            edit_target: "neutral".into(),
            sliders: HashMap::new(),
            lighting: StudioLighting::default(),
            armor_set: set,
            saved_mod_workspaces: HashMap::new(),
            slider_sweep_results: Vec::new(),
            mod_input: None,
            mod_rows: Vec::new(),
            chosen_ids: HashSet::new(),
            rigid_keys: HashSet::new(),
            hide_hair_keys: HashSet::new(),
            source_url: String::new(),
            output_zip: None,
            animations: AnimationClip::built_ins(),
            active_anim_idx: 0,
        };

        let cat = sess.execute_tool("studio_list_controls", json!({})).unwrap();
        assert_eq!(cat["tool_count"], 32);

        let dye = sess
            .execute_tool("studio_configure_jbm_dye", json!({ "auto_assign": true, "palette": "Royal Amethyst" }))
            .unwrap();
        assert_eq!(dye["config"]["material_slots"][0]["dye_channel"], 3); // Trim Gold -> Ch 3 Trim

        let view = sess
            .execute_tool("studio_set_view", json!({ "light_preset": "dramatic_hero", "exposure": 1.4 }))
            .unwrap();
        assert_eq!(view["lighting"]["preset"], LightPreset::DramaticHero.label());

        let anim = sess.execute_tool("studio_animation", json!({ "action": "list" })).unwrap();
        assert!(anim["clips"].as_array().unwrap().len() >= 2);

        let mgmt = sess
            .execute_tool("studio_manage_piece", json!({ "action": "highlight_color", "color": "Gold" }))
            .unwrap();
        assert!(mgmt["message"].as_str().unwrap().contains("Updated highlight color"));

        let sel = sess
            .execute_tool("studio_sculpt_and_mask", json!({ "action": "select_band", "z_min": 95.0, "z_max": 135.0 }))
            .unwrap();
        assert!(sel["message"].as_str().unwrap().contains("Selected 1 triangles"));

        let freeze = sess
            .execute_tool("studio_sculpt_and_mask", json!({ "action": "freeze_selected" }))
            .unwrap();
        assert!(freeze["message"].as_str().unwrap().contains("Froze 3 vertices"));

        let status = sess.execute_tool("studio_setup_sync", json!({ "action": "status" })).unwrap();
        assert_eq!(status["app_version"], updater::APP_VERSION);
    }

    #[test]
    fn live_http_mcp_bridge_roundtrips_tool_call() {
        let (tx, rx) = mpsc::channel();
        // Pick an ephemeral high port for test isolation
        let bridge = LiveMcpBridge::start(47931, tx, Box::new(|| {})).unwrap();
        let worker = thread::spawn(move || {
            if let Ok(req) = rx.recv_timeout(Duration::from_secs(3)) {
                assert_eq!(req.tool_name, "studio_get_state");
                let _ = req.reply_tx.send(Ok(json!({"fit_score": 96.5})));
            }
        });
        let resp = forward_to_live_gui(
            47931,
            &json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"studio_get_state","arguments":{}}}),
        )
        .expect("HTTP MCP bridge should reply");
        assert_eq!(resp["id"], 7);
        assert_eq!(resp["result"]["isError"], false);
        assert_eq!(resp["result"]["structuredContent"]["fit_score"], 96.5);
        bridge.stop();
        let _ = worker.join();
    }
}
