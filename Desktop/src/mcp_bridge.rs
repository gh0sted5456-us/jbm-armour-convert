use crate::armor_set::{ArmorSet, BodyAnchor};
use crate::cage::BodyCage;
use crate::cmd_console::{self, StudioCommand};
use crate::io_fbx;
use crate::io_glb;
use crate::mesh::{ArmorWorkspace, Mesh3D, parse_jbm3};
use crate::project::{ProjectCaptureState, StudioProject};
use crate::renderer::{Camera, StudioLighting, build_render_input, render_offscreen_png_headless};
use crate::scripting::{self, FitScript};
use crate::smart_fit::{self, FitStyle};
use crate::updater;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

pub const DEFAULT_MCP_PORT: u16 = 47832;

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
    json!([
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
            "description": "Apply neutral translate (cm), rotate_deg, scale, or inflate adjustments to the active armor piece.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "translate": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "rotate_deg": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "scale": { "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 },
                    "inflate": { "type": "number" }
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
            "description": "Switch body mode (vanilla_female, jbm_female, vanilla_male), apply a body preset (Neutral, Curvy, Athletic, Heavy), or set individual JBM morph sliders to test deformation & warp.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "body_mode": { "type": "string", "enum": ["vanilla_female", "jbm_female", "vanilla_male"] },
                    "preset": { "type": "string", "enum": ["Neutral", "Curvy", "Athletic", "Heavy"] },
                    "sliders": { "type": "object", "additionalProperties": { "type": "number" } }
                }
            }
        },
        {
            "name": "studio_set_view",
            "description": "Control the live 3D Studio viewport camera, Highlight Colors, Stretch Map heatmap, Mesh Outlines, and X-Ray Skeleton.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "camera": { "type": "string", "enum": ["full", "torso", "head", "legs", "front", "back", "side"] },
                    "highlight": { "type": "boolean" },
                    "stretch_map": { "type": "boolean" },
                    "outline": { "type": "boolean" },
                    "skeleton": { "type": "boolean" }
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
            "description": "Export the fitted armor piece (or merged slot) as standalone .glb + sidecar PNG textures + .jbm-armor.json.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "out_path": { "type": "string", "description": "Destination .glb path" },
                    "sidecar_textures": { "type": "boolean" }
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
    ])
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
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(10)));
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
            .recv_timeout(Duration::from_secs(30))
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
    let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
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
    pub female_body: Option<Mesh3D>,
    pub female_head: Option<Mesh3D>,
    pub male_body: Option<Mesh3D>,
    pub male_head: Option<Mesh3D>,
    pub body_mode: String,
    pub sliders: HashMap<String, f32>,
    pub armor_set: ArmorSet,
}

impl HeadlessSession {
    pub fn load_from_appdata() -> Self {
        let bdir = updater::bodies_cache_dir();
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
        let (fb, fh) = load_pair("female.jbm3");
        let (mb, mh) = load_pair("male.jbm3");
        let mut s = Self {
            female_body: fb,
            female_head: fh,
            male_body: mb,
            male_head: mh,
            body_mode: "jbm_female".into(),
            sliders: HashMap::new(),
            armor_set: ArmorSet::default(),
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
                        json!({
                            "index": i,
                            "name": c.name,
                            "set_group": c.set_group,
                            "anchor": c.anchor.label(),
                            "visible": c.visible,
                            "tris": c.workspace.mesh.active_tri_count(),
                            "morphs": c.workspace.mesh.morphs.len(),
                            "diagnostics": diag,
                        })
                    })
                    .collect();
                Ok(json!({
                    "mode": "headless",
                    "body_mode": self.body_mode,
                    "bodies_loaded": self.active_body().is_some(),
                    "active_index": self.armor_set.active_idx,
                    "components": comps,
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
                let ws = self.armor_set.active_mut().map(|c| &mut c.workspace).ok_or("No active piece")?;
                ws.push_undo();
                if let Some(arr) = args["translate"].as_array().filter(|a| a.len() == 3) {
                    ws.neutral.translate = [arr[0].as_f64().unwrap_or(0.0) as f32, arr[1].as_f64().unwrap_or(0.0) as f32, arr[2].as_f64().unwrap_or(0.0) as f32];
                }
                if let Some(arr) = args["rotate_deg"].as_array().filter(|a| a.len() == 3) {
                    ws.neutral.rotate_deg = [arr[0].as_f64().unwrap_or(0.0) as f32, arr[1].as_f64().unwrap_or(0.0) as f32, arr[2].as_f64().unwrap_or(0.0) as f32];
                }
                if let Some(arr) = args["scale"].as_array().filter(|a| a.len() == 3) {
                    ws.neutral.scale = [arr[0].as_f64().unwrap_or(1.0) as f32, arr[1].as_f64().unwrap_or(1.0) as f32, arr[2].as_f64().unwrap_or(1.0) as f32];
                }
                if let Some(inf) = args["inflate"].as_f64() {
                    ws.neutral.inflate = inf as f32;
                }
                ws.evaluate(jbm_f, &self.sliders, true);
                Ok(json!({ "ok": true }))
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
                    self.body_mode = bm.to_string();
                }
                if let Some(preset) = args["preset"].as_str() {
                    apply_morph_preset_map(&mut self.sliders, preset);
                }
                if let Some(obj) = args["sliders"].as_object() {
                    for (k, v) in obj {
                        if let Some(f) = v.as_f64() {
                            self.sliders.insert(k.clone(), f as f32);
                        }
                    }
                }
                self.refresh_body();
                self.armor_set.evaluate_all(self.jbm_f(), &self.sliders, true);
                self.execute_tool("studio_get_state", json!({}))
            }
            "studio_set_view" => Ok(json!({ "note": "Headless mode (start GUI MCP bridge to control live viewport camera/overlays)" })),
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
                let ws = self.armor_set.active().map(|c| &c.workspace).ok_or("No active armor piece to export")?;
                let (nv, nt, nm) = io_glb::export_glb_and_config(ws, &out_path)?;
                Ok(json!({ "exported": out_path.display().to_string(), "verts": nv, "tris": nt, "morphs": nm }))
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
        assert!(tools.len() >= 10);
        assert!(tools.iter().any(|t| t["name"] == "studio_smart_fit"));
        assert!(tools.iter().any(|t| t["name"] == "studio_conform_arap"));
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
