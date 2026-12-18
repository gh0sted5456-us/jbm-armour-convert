use sha2::{Digest, Sha256};
use std::os::windows::fs::MetadataExt;
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
};
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn digest(path: &Path) -> Result<String> {
    let mut sha = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut sha)?;
    Ok(format!("{:X}", sha.finalize()))
}

fn regular(path: &Path) -> Result<()> {
    if path.symlink_metadata()?.file_attributes() & 0x400 != 0 {
        return Err("The converter cache contains a linked path.".into());
    }
    Ok(())
}

// Probe common library folders only. The reader verifies the selected game,
// mapping and licensed decoder hashes before using them.
fn locate(variable: &str, suffixes: &[&str]) -> Option<PathBuf> {
    if let Some(path) = env::var_os(variable) {
        let path = PathBuf::from(path);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    for letter in 'C'..='Z' {
        for suffix in suffixes {
            let path = PathBuf::from(format!("{letter}:/{suffix}"));
            if path.is_file() {
                return Some(path);
            }
        }
    }
    None
}

fn configure_game() {
    let steam = locate(
        "JAC_STEAM_TOC",
        &[
            "Program Files (x86)/Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
            "SteamLibrary/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
            "Steam/steamapps/common/RSDragonwilds/RSDragonwilds/Content/Paks/RSDragonwilds-Windows.utoc",
        ],
    );
    let xbox = locate(
        "JAC_GAMEPASS_TOC",
        &[
            "XboxGames/RuneScape- Dragonwilds/Content/RSDragonwilds/Content/Paks/RSDragonwilds-WinGDK.utoc",
        ],
    );
    let oodle = locate(
        "JBM_OODLE",
        &["Program Files/Epic Games/UE_5.6/Engine/Binaries/Win64/oo2core_9_win64.dll"],
    );
    // No threads have been started yet. Configure only this process and its children.
    unsafe {
        let mut platforms = vec![];
        if let Some(p) = &steam {
            env::set_var("JAC_STEAM_TOC", p);
            platforms.push("Steam")
        }
        if let Some(p) = &xbox {
            env::set_var("JAC_GAMEPASS_TOC", p);
            platforms.push("GamePass")
        }
        env::set_var("JAC_PLATFORMS", platforms.join(","));
        if let Some(p) = steam.or(xbox).and_then(|p| p.parent().map(Path::to_owned)) {
            env::set_var("JAC_GAME_PAKS", p)
        }
        if let Some(p) = oodle {
            env::set_var("JBM_OODLE", p)
        }
    }
}

// Only the packaging build has an appended archive. Its manifest digest is compiled
// into the launcher. Never load scripts from beside a downloaded portable EXE.
pub fn prepare() -> Result<PathBuf> {
    let exe = env::current_exe()?;
    let Some(pin) = option_env!("JAC_PAYLOAD_MANIFEST") else {
        let project = exe.parent().unwrap();
        if !project.join("Desktop/Convert.ps1").is_file() {
            return Err(
                "This file is the development launcher. Open the single-file portable build."
                    .into(),
            );
        }
        return Ok(project.to_owned());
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
    let user = env::var_os("LOCALAPPDATA").ok_or("Windows user folder unavailable")?;
    let key = format!("{:X}", Sha256::digest(user.to_string_lossy().as_bytes()));
    let fallback = PathBuf::from(&user).join("JBM Armour Converter");
    let home = env::var_os("JAC_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            ["F:/", "D:/"]
                .iter()
                .map(Path::new)
                .filter(|p| p.is_dir())
                .map(|p| p.join("JBM Armour Converter").join(&key[..12]))
                .find(|p| fs::create_dir_all(p).is_ok())
                .unwrap_or(fallback)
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
    // All child processes use the private runtime, including on machines with an SDK.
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
