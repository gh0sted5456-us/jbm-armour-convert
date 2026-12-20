use crate::updater;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
#[cfg(target_os = "windows")]
use std::os::windows::fs::MetadataExt;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn digest(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:X}", sha.finalize()))
}

fn regular(path: &Path) -> Result<()> {
    #[cfg(target_os = "windows")]
    {
        if path.symlink_metadata()?.file_attributes() & 0x400 != 0 {
            return Err("The converter cache contains a linked path.".into());
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if path.symlink_metadata()?.file_type().is_symlink() {
            return Err("The converter cache contains a symbolic link.".into());
        }
    }
    Ok(())
}

// Probe common library folders on both Windows (Steam / GamePass / UE5) and Linux (Steam / Proton).
pub fn locate(variable: &str, suffixes: &[&str]) -> Option<PathBuf> {
    if let Some(path) = env::var_os(variable) {
        let path = PathBuf::from(path);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    #[cfg(target_os = "windows")]
    {
        for letter in 'C'..='Z' {
            for suffix in suffixes {
                let path = PathBuf::from(format!("{letter}:/{suffix}"));
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut roots = Vec::<PathBuf>::new();
        if let Some(home) = env::var_os("HOME") {
            let h = PathBuf::from(home);
            roots.push(h.join(".local/share/Steam/steamapps/common"));
            roots.push(h.join(".steam/steam/steamapps/common"));
            roots.push(h.join(".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common"));
        }
        for r in roots {
            for suffix in suffixes {
                let path = r.join(suffix);
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

pub fn configure_game() {
    let cfg = updater::load_config();
    if let Some(custom) = cfg.custom_game_toc.filter(|s| !s.is_empty()) {
        if Path::new(&custom).is_file() {
            unsafe { env::set_var("JAC_STEAM_TOC", &custom); }
        }
    }
    #[cfg(target_os = "windows")]
    let steam = locate(
        "JAC_STEAM_TOC",
        &[
            "Program Files (x86)/Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
            "SteamLibrary/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
            "Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
            "Games/SteamLibrary/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
        ],
    );
    #[cfg(not(target_os = "windows"))]
    let steam = locate(
        "JAC_STEAM_TOC",
        &["RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc"],
    );

    #[cfg(target_os = "windows")]
    let xbox = locate(
        "JAC_GAMEPASS_TOC",
        &["XboxGames/RuneScape- Dragonwilds/Content/RSDragonwilds/Content/Paks/RSDragonwilds-WinGDK.utoc"],
    );
    #[cfg(not(target_os = "windows"))]
    let xbox: Option<PathBuf> = None;

    #[cfg(target_os = "windows")]
    let oodle = locate(
        "JBM_OODLE",
        &[
            "Program Files/Epic Games/UE_5.6/Engine/Binaries/Win64/oo2core_9_win64.dll",
            "Program Files/Epic Games/UE_5.5/Engine/Binaries/Win64/oo2core_9_win64.dll",
            "Program Files/Epic Games/UE_5.7/Engine/Binaries/Win64/oo2core_9_win64.dll",
            "Program Files/Epic Games/UE_5.4/Engine/Binaries/Win64/oo2core_9_win64.dll",
            "Epic Games/UE_5.6/Engine/Binaries/Win64/oo2core_9_win64.dll",
        ],
    );
    #[cfg(not(target_os = "windows"))]
    let oodle: Option<PathBuf> = env::var_os("JBM_OODLE").map(PathBuf::from).filter(|p| p.is_file());

    unsafe {
        let mut platforms = vec![];
        if let Some(p) = &steam {
            env::set_var("JAC_STEAM_TOC", p);
            platforms.push("Steam");
        }
        if let Some(p) = &xbox {
            env::set_var("JAC_GAMEPASS_TOC", p);
            platforms.push("GamePass");
        }
        env::set_var("JAC_PLATFORMS", platforms.join(","));
        if let Some(p) = steam.or(xbox).and_then(|p| p.parent().map(Path::to_owned)) {
            env::set_var("JAC_GAME_PAKS", p);
        }
        if let Some(p) = oodle {
            env::set_var("JBM_OODLE", p);
        }
        // Expose synced GitHub JBM morph pack to child processes when present in AppData
        let jbm_dir = updater::jbm_data_dir();
        if jbm_dir.join("Female.npz").is_file() && jbm_dir.join("Male.npz").is_file() {
            env::set_var("JBM_MORPHS_DIR", &jbm_dir);
        }
        // Auto-prefer RSDWArchive-synced versioned .usmap when user hasn't pinned JBM_USMAP
        if env::var_os("JBM_USMAP").is_none() {
            let rsdw_usmap = updater::rsdw_data_dir().join("current.usmap");
            if rsdw_usmap.is_file() {
                env::set_var("JBM_USMAP", &rsdw_usmap);
            }
        }
    }
}

pub fn prepare() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let Some(pin) = option_env!("JAC_PAYLOAD_MANIFEST") else {
        let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
        if exe_dir.join("Desktop/Convert.ps1").is_file() {
            configure_game();
            return Ok(exe_dir.to_owned());
        }
        // Standalone GitHub Release binary (Windows or Linux): operate out of AppData Local!
        let data = updater::app_data_dir();
        fs::create_dir_all(&data)?;
        configure_game();
        return Ok(data);
    };
    let mut zip = zip::ZipArchive::new(fs::File::open(&exe)?)?;
    let mut bytes = Vec::new();
    zip.by_name("runtime.json")?
        .take(2_000_000)
        .read_to_end(&mut bytes)?;
    if format!("{:X}", Sha256::digest(&bytes)) != pin {
        return Err("The embedded runtime manifest is damaged.".into());
    }
    let manifest: std::collections::BTreeMap<String, String> = serde_json::from_slice(&bytes)?;
    let fallback = updater::app_data_dir();
    let user = env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("HOME"))
        .unwrap_or_else(|| "jbm".into());
    let key = format!("{:X}", Sha256::digest(user.to_string_lossy().as_bytes()));
    let home = env::var_os("JAC_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            #[cfg(target_os = "windows")]
            {
                ["F:/", "D:/"]
                    .iter()
                    .map(Path::new)
                    .filter(|p| p.is_dir())
                    .map(|p| p.join("JBM Armour Converter").join(&key[..12]))
                    .find(|p| fs::create_dir_all(p).is_ok())
                    .unwrap_or_else(|| fallback.clone())
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = &key;
                fallback.clone()
            }
        });
    if !home.is_absolute() {
        return Err("JAC_DATA_DIR needs an absolute path.".into());
    }
    let root = home.join(&pin[..16]);
    fs::create_dir_all(&root)?;
    for ancestor in root.ancestors() {
        regular(ancestor)?
    }
    for (name, expected) in manifest {
        let mut entry = zip.by_name(&name)?;
        let dest = root.join(entry.enclosed_name().ok_or("Invalid runtime path")?);
        let parent = dest.parent().ok_or("Invalid runtime directory")?;
        fs::create_dir_all(parent)?;
        for dir in parent.ancestors().take_while(|p| *p != root) {
            regular(dir)?
        }
        if dest.exists() {
            regular(&dest)?;
            if digest(&dest)? == expected {
                continue;
            }
        }
        let temp = dest.with_added_extension(format!("{}.partial", std::process::id()));
        let mut out = fs::File::create_new(&temp)?;
        io::copy(&mut entry, &mut out)?;
        drop(out);
        if digest(&temp)? != expected {
            return Err(format!("Embedded file failed verification: {name}").into());
        }
        fs::rename(temp, dest)?;
    }
    let dotnet = root.join("dotnet");
    unsafe {
        env::set_var("DOTNET_ROOT_X64", &dotnet);
        env::set_var("DOTNET_ROOT", &dotnet);
        env::set_var("DOTNET_MULTILEVEL_LOOKUP", "0");
        env::set_var("PSModulePath", root.join("PowerShell/Modules"));
        env::set_var("POWERSHELL_TELEMETRY_OPTOUT", "1");
        env::set_var("POWERSHELL_UPDATECHECK", "Off");
        env::set_var("JAC_PORTABLE", "1");
    }
    configure_game();
    env::set_current_dir(&root)?;
    Ok(root)
}
