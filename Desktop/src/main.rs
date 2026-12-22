#![recursion_limit = "256"]
#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod animation;
mod app;
mod armor_set;
mod bvh;
mod cage;
mod cmd_console;
mod conversion;
mod io_fbx;
mod io_glb;
mod jbm_config;
mod jbm_morphs;
mod math;
mod mcp_bridge;
mod mesh;
mod project;
mod renderer;
mod runtime;
mod scripting;
mod smart_fit;
mod updater;

use conversion::{convert, inspect};
use serde_json::json;
use std::{env, fs, path::PathBuf};

fn is_ui_check() -> bool {
    env::args_os().nth(1).is_some_and(|s| s == "--ui-check")
}

fn is_cli_flag(flag: &str) -> bool {
    env::args_os().nth(1).is_some_and(|s| s == flag)
}

fn main() {
    if let Err(e) = start() {
        if is_ui_check()
            || is_cli_flag("--verify-portable")
            || is_cli_flag("--install")
            || is_cli_flag("--uninstall")
            || is_cli_flag("--mcp")
            || is_cli_flag("--run-script")
            || is_cli_flag("--cmd")
        {
            eprintln!("{e}");
            std::process::exit(7);
        }
        rfd::MessageDialog::new()
            .set_title("JBM Armour Studio")
            .set_description(e.to_string())
            .show();
    }
}

fn run_ui_check() -> Result<(), Box<dyn std::error::Error>> {
    // Verify wgpu hardware/software adapter + device + WGSL shader compile + BVH + AppData path
    let _data = updater::app_data_dir();
    let instance = wgpu::Instance::default();
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        .map_err(|e| format!("No wgpu adapter available: {e}"))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default()))?;
    let _gpu = renderer::StudioGpuState::new(&device, &queue, wgpu::TextureFormat::Bgra8UnormSrgb);
    let tri = mesh::Mesh3D::new(
        "SmokeTri".into(),
        vec![math::Vec3::new(-10.0, 0.0, 100.0), math::Vec3::new(10.0, 0.0, 100.0), math::Vec3::new(0.0, 5.0, 120.0)],
        Vec::new(),
        Vec::new(),
        vec![0, 1, 2],
        vec![0],
        Vec::new(),
        Vec::new(),
    );
    let ray = math::Ray { origin: math::Vec3::new(0.0, 40.0, 108.0), dir: math::Vec3::new(0.0, -1.0, 0.0) };
    let hit = tri.bvh.as_ref().and_then(|b| b.raycast(&tri.working_pos, &tri.working_norm, &tri.indices, ray));
    if hit.is_none() {
        return Err("BVH raycast self-check failed".into());
    }
    Ok(())
}

fn start() -> Result<(), Box<dyn std::error::Error>> {
    if is_cli_flag("--install") {
        let dest = updater::install_self(true)?;
        println!("Installed JBM Armour Studio to {}", dest.display());
        println!("AppData folder: {}", updater::app_data_dir().display());
        return Ok(());
    }
    if is_cli_flag("--uninstall") {
        updater::uninstall_self()?;
        println!("Uninstalled JBM Armour Studio shortcuts and registration.");
        return Ok(());
    }
    if is_cli_flag("--mcp") {
        let port = env::args()
            .skip_while(|a| a != "--port")
            .nth(1)
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(mcp_bridge::DEFAULT_MCP_PORT);
        return mcp_bridge::run_stdio_mcp_server(port);
    }
    if is_cli_flag("--run-script") {
        let p = env::args_os()
            .nth(2)
            .ok_or("Usage: --run-script <path-to-script.jbmscript.json>")?;
        return mcp_bridge::run_cli_script(std::path::Path::new(&p));
    }
    if is_cli_flag("--cmd") {
        let args: Vec<String> = env::args().skip(2).collect();
        if args.is_empty() {
            return Err("Usage: --cmd \"<command>\" (e.g. --cmd \"clean\" or --cmd \"help\")".into());
        }
        return mcp_bridge::run_cli_command(&args.join(" "), mcp_bridge::DEFAULT_MCP_PORT);
    }

    let root = runtime::prepare()?;
    if is_ui_check() {
        return run_ui_check();
    }

    if let Some(source) = env::args_os()
        .nth(1)
        .filter(|a| a == "--verify-portable")
        .and_then(|_| env::args_os().nth(2))
    {
        for (name, dir) in [("TEMP", "tmp"), ("TMP", "tmp"), ("TMPDIR", "tmp")] {
            let p = root.join(".work").join(dir);
            fs::create_dir_all(&p)?;
            unsafe { env::set_var(name, p) };
        }
        let item = inspect(&root, PathBuf::from(source))?;
        let selection = item.selection();
        let ids: Vec<_> = selection["batch"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["convert"] == true)
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        let all = env::args_os().any(|a| a == "--rigid");
        let legs = env::args_os().any(|a| a == "--rigid-legs");
        let mut rigid: Vec<_> = selection["batch"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                r["convert"] == true
                    && ((r["slot"] == "Legs" && (all || legs)) || (r["slot"] == "Torso" && all))
            })
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        if all && selection["batch"].is_null() {
            rigid.push("single".to_string());
        }
        let hidden: Vec<String> = selection["batch"]["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| {
                r["convert"] == true
                    && r["slot"] == "Head"
                    && env::args_os().any(|a| a == "--hide-hair")
            })
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect();
        let (zip, pairs) = convert(&root, &item, "Vanilla", "MeshOnly", &ids, "", &rigid, &hidden, None, |_, _| {})?;
        fs::write(
            root.join(".work/self-test.json"),
            serde_json::to_vec(&json!({"zip": zip, "pairs": pairs, "selected": ids.len()}))?,
        )?;
        return Ok(());
    }

    // Seed AppData Local jbm-data/ from local checkout if not yet pulled from GitHub
    let _ = updater::seed_local_jbm_data_if_missing(&root);

    let queued: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("JBM Armour Studio v{}", updater::APP_VERSION))
            .with_inner_size([1340.0, 820.0])
            .with_min_inner_size([920.0, 620.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native(
        "JBM Armour Studio",
        options,
        Box::new(move |cc| Ok(Box::new(app::StudioApp::new(cc, root, queued)))),
    )
    .map_err(|e| format!("Failed to start native wgpu window: {e}").into())
}
