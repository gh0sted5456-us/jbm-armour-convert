use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const DEFAULT_APP_REPO: &str = "gh0sted5456-us/jbm-armour-convert";
pub const DEFAULT_MORPHS_REPO: &str = "gh0sted5456-us/jbm-armour-convert";
pub const DEFAULT_MORPHS_TAG: &str = "morphs-latest";
pub const DEFAULT_RSDW_REPO: &str = "RSDWArchive/RSDWArchive";
pub const DEFAULT_RSDW_BRANCH: &str = "main";

fn default_rsdw_repo() -> String { DEFAULT_RSDW_REPO.into() }
fn default_rsdw_branch() -> String { DEFAULT_RSDW_BRANCH.into() }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StudioConfig {
    pub app_repo: String,
    pub morphs_repo: String,
    pub morphs_tag: String,
    pub installed_morphs_version: Option<String>,
    #[serde(default = "default_rsdw_repo")]
    pub rsdw_repo: String,
    #[serde(default = "default_rsdw_branch")]
    pub rsdw_branch: String,
    #[serde(default)]
    pub installed_rsdw_version: Option<String>,
    #[serde(default)]
    pub rsdw_usmap_name: Option<String>,
    #[serde(default)]
    pub rsdw_file_shas: BTreeMap<String, String>,
    pub auto_check_updates: bool,
    pub setup_complete: bool,
    pub custom_game_toc: Option<String>,
}

impl Default for StudioConfig {
    fn default() -> Self {
        Self {
            app_repo: DEFAULT_APP_REPO.into(),
            morphs_repo: DEFAULT_MORPHS_REPO.into(),
            morphs_tag: DEFAULT_MORPHS_TAG.into(),
            installed_morphs_version: None,
            rsdw_repo: DEFAULT_RSDW_REPO.into(),
            rsdw_branch: DEFAULT_RSDW_BRANCH.into(),
            installed_rsdw_version: None,
            rsdw_usmap_name: None,
            rsdw_file_shas: BTreeMap::new(),
            auto_check_updates: true,
            setup_complete: false,
            custom_game_toc: None,
        }
    }
}

/// Cross-platform persistent AppData Local directory:
/// - Windows: `%LOCALAPPDATA%\JBM Armour Studio`
/// - Linux:   `$XDG_DATA_HOME/jbm-armour-studio` or `~/.local/share/jbm-armour-studio`
/// - Override via `JBM_STUDIO_DATA`.
pub fn app_data_dir() -> PathBuf {
    if let Some(ov) = env::var_os("JBM_STUDIO_DATA") {
        let p = PathBuf::from(ov);
        if p.is_absolute() {
            return p;
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(la) = env::var_os("LOCALAPPDATA") {
            return PathBuf::from(la).join("JBM Armour Studio");
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(xdg) = env::var_os("XDG_DATA_HOME") {
            let p = PathBuf::from(xdg);
            if p.is_absolute() {
                return p.join("jbm-armour-studio");
            }
        }
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(".local/share/jbm-armour-studio");
        }
    }
    env::temp_dir().join("jbm-armour-studio")
}

pub fn bodies_cache_dir() -> PathBuf {
    app_data_dir().join("bodies")
}

pub fn jbm_data_dir() -> PathBuf {
    app_data_dir().join("jbm-data")
}

pub fn rsdw_data_dir() -> PathBuf {
    app_data_dir().join("rsdw-data")
}

pub fn animations_dir() -> PathBuf {
    app_data_dir().join("animations")
}

pub fn updates_dir() -> PathBuf {
    app_data_dir().join("updates")
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

pub fn load_config() -> StudioConfig {
    let p = config_path();
    fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn save_config(cfg: &StudioConfig) -> Result<(), String> {
    let dir = app_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create AppData folder: {e}"))?;
    let bytes = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(config_path(), bytes).map_err(|e| format!("Cannot save config.json: {e}"))
}

pub fn sha256_file(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut sha = Sha256::new();
    io::copy(&mut f, &mut sha).map_err(|e| format!("Hash {}: {e}", path.display()))?;
    Ok(format!("{:X}", sha.finalize()))
}

fn validate_repo_slug(repo: &str) -> Result<&str, String> {
    let r = repo.trim().trim_matches('/');
    let Some((owner, name)) = r.split_once('/') else {
        return Err("GitHub repo must be in 'owner/repo' format.".into());
    };
    let ok = |s: &str| !s.is_empty() && s.len() <= 100 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));
    if !ok(owner) || !ok(name) || name.contains('/') {
        return Err("Invalid GitHub repository slug.".into());
    }
    Ok(r)
}

fn http_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .user_agent(format!("JBM-Armour-Studio/{APP_VERSION}"))
        .build()
        .into()
}

fn get_bytes(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let agent = http_agent();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("Network request failed ({url}): {e}"))?;
    let mut out = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(max_bytes)
        .read_to_end(&mut out)
        .map_err(|e| format!("Download read error: {e}"))?;
    Ok(out)
}

fn download_to_file(url: &str, dest: &Path, expected_sha256: Option<&str>) -> Result<String, String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Create dir: {e}"))?;
    }
    let agent = http_agent();
    let mut resp = agent
        .get(url)
        .call()
        .map_err(|e| format!("Download failed ({url}): {e}"))?;
    let partial = dest.with_extension(format!("part.{}", std::process::id()));
    let mut file = fs::File::create(&partial).map_err(|e| format!("Create temp file: {e}"))?;
    let mut sha = Sha256::new();
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 65536];
    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("Stream error: {e}"))?;
        if n == 0 {
            break;
        }
        io::Write::write_all(&mut file, &buf[..n]).map_err(|e| format!("Write error: {e}"))?;
        sha.update(&buf[..n]);
    }
    drop(file);
    let actual = format!("{:X}", sha.finalize());
    if let Some(exp) = expected_sha256 {
        if !exp.is_empty() && !actual.eq_ignore_ascii_case(exp.trim()) {
            let _ = fs::remove_file(&partial);
            return Err(format!("SHA-256 verification failed for {} (got {actual}, expected {exp}).", dest.display()));
        }
    }
    fs::rename(&partial, dest).map_err(|e| format!("Finalize download: {e}"))?;
    Ok(actual)
}

#[derive(Clone, Debug)]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub latest_tag: String,
    pub is_newer: bool,
    pub notes: String,
    pub asset_name: Option<String>,
    pub asset_url: Option<String>,
    pub asset_sha256: Option<String>,
    pub release_url: String,
}

fn parse_semver(tag: &str) -> (u32, u32, u32) {
    let s = tag.trim().trim_start_matches(['v', 'V']);
    let mut parts = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty());
    let a = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let b = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let c = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (a, b, c)
}

pub fn check_app_update(app_repo: &str) -> Result<AppUpdateInfo, String> {
    let repo = validate_repo_slug(app_repo)?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let raw = get_bytes(&url, 2 * 1024 * 1024)?;
    let doc: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| format!("Invalid GitHub JSON: {e}"))?;
    let latest_tag = doc["tag_name"].as_str().unwrap_or("").to_string();
    if latest_tag.is_empty() {
        return Err("No published GitHub release found yet.".into());
    }
    let notes = doc["body"].as_str().unwrap_or("").chars().take(600).collect();
    let release_url = doc["html_url"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| format!("https://github.com/{repo}/releases"));

    let want_substr = if cfg!(target_os = "windows") { "windows" } else { "linux" };
    let mut asset_name = None;
    let mut asset_url = None;
    let mut sums_url = None;
    if let Some(assets) = doc["assets"].as_array() {
        for a in assets {
            let name = a["name"].as_str().unwrap_or("");
            let dl = a["browser_download_url"].as_str().unwrap_or("");
            let low = name.to_ascii_lowercase();
            if low == "sha256sums.txt" {
                sums_url = Some(dl.to_string());
            } else if low.contains(want_substr) && (low.ends_with(".exe") || low.ends_with(".tar.gz") || !low.contains('.')) {
                asset_name = Some(name.to_string());
                asset_url = Some(dl.to_string());
            }
        }
    }
    let mut asset_sha256 = None;
    if let (Some(aname), Some(surl)) = (&asset_name, &sums_url) {
        if let Ok(sb) = get_bytes(surl, 256 * 1024) {
            let txt = String::from_utf8_lossy(&sb);
            for line in txt.lines() {
                let mut parts = line.split_whitespace();
                if let (Some(h), Some(f)) = (parts.next(), parts.next()) {
                    if f.trim_start_matches('*').eq_ignore_ascii_case(aname) && h.len() == 64 {
                        asset_sha256 = Some(h.to_ascii_uppercase());
                        break;
                    }
                }
            }
        }
    }
    let is_newer = parse_semver(&latest_tag) > parse_semver(APP_VERSION);
    Ok(AppUpdateInfo {
        current_version: format!("v{APP_VERSION}"),
        latest_tag,
        is_newer,
        notes,
        asset_name,
        asset_url,
        asset_sha256,
        release_url,
    })
}

pub fn download_and_apply_app_update(info: &AppUpdateInfo) -> Result<String, String> {
    let url = info.asset_url.as_deref().ok_or("No downloadable binary found for this OS in the latest release.")?;
    let name = info.asset_name.as_deref().unwrap_or("update.bin");
    let dest = updates_dir().join(name);
    download_to_file(url, &dest, info.asset_sha256.as_deref())?;

    let cur_exe = env::current_exe().map_err(|e| format!("Current exe: {e}"))?;
    #[cfg(target_os = "windows")]
    {
        if name.to_ascii_lowercase().ends_with(".exe") {
            let script = updates_dir().join("apply-update.cmd");
            let pid = std::process::id();
            let body = format!(
                "@echo off\r\n\
                 :wait\r\n\
                 tasklist /FI \"PID eq {pid}\" 2>NUL | find /I \"{pid}\" >NUL && (timeout /t 1 /nobreak >NUL & goto wait)\r\n\
                 copy /Y \"{}\" \"{}\" >NUL\r\n\
                 start \"\" \"{}\"\r\n",
                dest.display(),
                cur_exe.display(),
                cur_exe.display()
            );
            fs::write(&script, body).map_err(|e| format!("Write updater script: {e}"))?;
            std::process::Command::new("cmd.exe")
                .args(["/C", "start", "", "/MIN", &script.to_string_lossy()])
                .spawn()
                .map_err(|e| format!("Launch updater: {e}"))?;
            return Ok(format!("Update {} downloaded & verified. Close the window (or wait 2s) to finish applying.", info.latest_tag));
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        if !name.ends_with(".tar.gz") {
            fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).ok();
            let _ = fs::rename(&dest, &cur_exe);
            return Ok(format!("Update {} installed to {}. Restart to use the new version.", info.latest_tag, cur_exe.display()));
        }
    }
    Ok(format!("Update downloaded and verified at {}", dest.display()))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MorphsManifest {
    pub schema: u32,
    pub version: String,
    #[serde(default)]
    pub published_utc: String,
    #[serde(default)]
    pub notes: String,
    /// Map of relative filename (e.g. "Female.npz", "Male.npz", "vanilla-armor-morphs.json") -> entry
    pub files: BTreeMap<String, MorphFileEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MorphFileEntry {
    pub sha256: String,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct MorphSyncResult {
    pub version: String,
    pub downloaded: usize,
    pub up_to_date: usize,
    pub notes: String,
}

/// Pulls the latest JBM morph pack & vanilla armor morph catalog from GitHub into AppData Local (`jbm-data/`).
/// Supports independent GitHub Releases (`morphs-latest` / `latest`) AND raw repo folders (`jbm-morphs/`).
pub fn pull_latest_jbm_morphs(morphs_repo: &str, morphs_tag: &str) -> Result<MorphSyncResult, String> {
    let repo = validate_repo_slug(morphs_repo)?;
    let tag = morphs_tag.trim();
    let candidates = vec![
        (
            format!("https://github.com/{repo}/releases/download/{tag}/morphs-manifest.json"),
            format!("https://github.com/{repo}/releases/download/{tag}/"),
        ),
        (
            format!("https://github.com/{repo}/releases/latest/download/morphs-manifest.json"),
            format!("https://github.com/{repo}/releases/latest/download/"),
        ),
        (
            format!("https://raw.githubusercontent.com/{repo}/main/jbm-morphs/morphs-manifest.json"),
            format!("https://raw.githubusercontent.com/{repo}/main/jbm-morphs/"),
        ),
    ];

    let mut manifest_opt: Option<(MorphsManifest, String)> = None;
    let mut last_err = String::new();
    for (m_url, base_url) in candidates {
        match get_bytes(&m_url, 2 * 1024 * 1024) {
            Ok(bytes) => {
                if let Ok(m) = serde_json::from_slice::<MorphsManifest>(&bytes) {
                    if m.schema == 1 && !m.files.is_empty() {
                        manifest_opt = Some((m, base_url));
                        break;
                    }
                }
            }
            Err(e) => last_err = e,
        }
    }
    let (manifest, base_url) = manifest_opt.ok_or_else(|| {
        format!("Could not fetch JBM morphs-manifest.json from GitHub ({repo} @ {tag}). {last_err}")
    })?;

    let dir = jbm_data_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Cannot create jbm-data folder: {e}"))?;

    let mut downloaded = 0usize;
    let mut up_to_date = 0usize;
    for (fname, entry) in &manifest.files {
        if fname.is_empty() || fname.contains("..") || fname.contains('/') || fname.contains('\\') {
            return Err(format!("Unsafe filename in morphs manifest: {fname}"));
        }
        let dest = dir.join(fname);
        if dest.is_file() {
            if let Ok(cur) = sha256_file(&dest) {
                if cur.eq_ignore_ascii_case(&entry.sha256) {
                    up_to_date += 1;
                    continue;
                }
            }
        }
        let dl_url = entry
            .url
            .clone()
            .unwrap_or_else(|| format!("{base_url}{fname}"));
        download_to_file(&dl_url, &dest, Some(&entry.sha256))?;
        downloaded += 1;
    }

    let m_bytes = serde_json::to_vec_pretty(&manifest).map_err(|e| e.to_string())?;
    fs::write(dir.join("morphs-manifest.json"), m_bytes).map_err(|e| format!("Save manifest: {e}"))?;

    let mut cfg = load_config();
    cfg.morphs_repo = repo.to_string();
    cfg.morphs_tag = tag.to_string();
    cfg.installed_morphs_version = Some(manifest.version.clone());
    let _ = save_config(&cfg);

    Ok(MorphSyncResult {
        version: manifest.version,
        downloaded,
        up_to_date,
        notes: manifest.notes,
    })
}

#[derive(Clone, Debug)]
pub struct RsdwSyncResult {
    pub dataset_version: String,
    pub usmap_name: Option<String>,
    pub downloaded: usize,
    pub up_to_date: usize,
}

/// Pulls versioned Dragonwilds game data (current `.usmap`, `ItemData.json`, `RecipeData.json`, `data.config.json`)
/// from the RSDWArchive GitHub repository into AppData Local (`rsdw-data/<version>/`), comparing GitHub blob SHAs
/// so only changed files are ever re-downloaded when the game updates!
pub fn sync_rsdw_archive(rsdw_repo: &str, rsdw_branch: &str) -> Result<RsdwSyncResult, String> {
    let repo = validate_repo_slug(rsdw_repo)?;
    let branch = rsdw_branch.trim();
    if branch.is_empty() || branch.contains("..") || branch.contains('/') {
        return Err("Invalid RSDW branch name.".into());
    }

    // 1. Read website/data.config.json to discover active datasetVersion (e.g. "1.1.0.1")
    let cfg_url = format!("https://raw.githubusercontent.com/{repo}/{branch}/website/data.config.json");
    let cfg_bytes = get_bytes(&cfg_url, 256 * 1024)?;
    let cfg_doc: serde_json::Value = serde_json::from_slice(&cfg_bytes)
        .map_err(|e| format!("Invalid RSDWArchive data.config.json: {e}"))?;
    let dataset_version = cfg_doc["datasetVersion"]
        .as_str()
        .filter(|s| !s.is_empty() && !s.contains("..") && !s.contains('/') && !s.contains('\\'))
        .ok_or("RSDWArchive data.config.json missing datasetVersion.")?
        .to_string();
    let active_branch = cfg_doc["repoBranch"].as_str().filter(|s| !s.is_empty()).unwrap_or(branch);

    let root_dir = rsdw_data_dir();
    let ver_dir = root_dir.join(&dataset_version);
    fs::create_dir_all(&ver_dir).map_err(|e| format!("Create rsdw-data dir: {e}"))?;
    let _ = fs::write(ver_dir.join("data.config.json"), &cfg_bytes);

    let mut local_cfg = load_config();
    let mut downloaded = 0usize;
    let mut up_to_date = 0usize;
    let mut usmap_name: Option<String> = None;

    // Helper: inspect a GitHub directory via Contents API and sync matching files by Git blob SHA
    let sync_github_dir = |api_subpath: &str,
                           want_file: &dyn Fn(&str) -> bool,
                           local_cfg: &mut StudioConfig,
                           downloaded: &mut usize,
                           up_to_date: &mut usize|
     -> Result<Vec<(String, PathBuf)>, String> {
        let api_url = format!("https://api.github.com/repos/{repo}/contents/{api_subpath}?ref={active_branch}");
        let raw = get_bytes(&api_url, 2 * 1024 * 1024)?;
        let arr = serde_json::from_slice::<serde_json::Value>(&raw)
            .map_err(|e| format!("Invalid GitHub contents JSON for {api_subpath}: {e}"))?;
        let mut synced = Vec::new();
        if let Some(items) = arr.as_array() {
            for item in items {
                let name = item["name"].as_str().unwrap_or("");
                let sha = item["sha"].as_str().unwrap_or("");
                let dl = item["download_url"].as_str().unwrap_or("");
                if name.is_empty() || dl.is_empty() || name.contains("..") || name.contains('/') || name.contains('\\') {
                    continue;
                }
                if !want_file(name) {
                    continue;
                }
                let dest = ver_dir.join(name);
                let key = format!("{dataset_version}/{api_subpath}/{name}");
                if dest.is_file() && local_cfg.rsdw_file_shas.get(&key).is_some_and(|s| s == sha) {
                    *up_to_date += 1;
                } else {
                    download_to_file(dl, &dest, None)?;
                    local_cfg.rsdw_file_shas.insert(key, sha.to_string());
                    *downloaded += 1;
                }
                synced.push((name.to_string(), dest));
            }
        }
        Ok(synced)
    };

    // 2. Sync latest versioned .usmap mapping file
    let usmap_sub = format!("{dataset_version}/usmap");
    let usmaps = sync_github_dir(
        &usmap_sub,
        &|n| n.to_ascii_lowercase().ends_with(".usmap"),
        &mut local_cfg,
        &mut downloaded,
        &mut up_to_date,
    )?;
    if let Some((uname, upath)) = usmaps.into_iter().next() {
        let _ = fs::copy(&upath, root_dir.join("current.usmap"));
        usmap_name = Some(uname);
    }

    // 3. Sync compiled ItemData.json & RecipeData.json (differential by Git blob SHA)
    let _ = sync_github_dir(
        "website/tools/ItemData",
        &|n| n.eq_ignore_ascii_case("ItemData.json"),
        &mut local_cfg,
        &mut downloaded,
        &mut up_to_date,
    );
    let _ = sync_github_dir(
        "website/tools/RecipeData",
        &|n| n.eq_ignore_ascii_case("RecipeData.json"),
        &mut local_cfg,
        &mut downloaded,
        &mut up_to_date,
    );

    local_cfg.rsdw_repo = repo.to_string();
    local_cfg.rsdw_branch = active_branch.to_string();
    local_cfg.installed_rsdw_version = Some(dataset_version.clone());
    if usmap_name.is_some() {
        local_cfg.rsdw_usmap_name = usmap_name.clone();
    }
    let _ = save_config(&local_cfg);

    let sync_doc = serde_json::json!({
        "schema": 1,
        "repo": repo,
        "branch": active_branch,
        "datasetVersion": dataset_version,
        "usmap": usmap_name,
        "fileShas": local_cfg.rsdw_file_shas,
    });
    let _ = fs::write(
        root_dir.join("rsdw-sync.json"),
        serde_json::to_vec_pretty(&sync_doc).unwrap_or_default(),
    );

    Ok(RsdwSyncResult {
        dataset_version,
        usmap_name,
        downloaded,
        up_to_date,
    })
}

/// Seed AppData Local `jbm-data/` from local workspace `private/` + `.work/portable/armour-index.json`
/// when offline or before the first GitHub morph release is published.
pub fn seed_local_jbm_data_if_missing(project_root: &Path) -> usize {
    let dir = jbm_data_dir();
    let _ = fs::create_dir_all(&dir);
    let mut copied = 0;
    let pairs = [
        (project_root.join("private/Female.npz"), dir.join("Female.npz")),
        (project_root.join("private/Male.npz"), dir.join("Male.npz")),
        (project_root.join("private/FemaleUV.bin"), dir.join("FemaleUV.bin")),
        (project_root.join("private/Motion-v1.bin"), dir.join("Motion-v1.bin")),
        (project_root.join("private/armour-index.json"), dir.join("armour-index.json")),
        (project_root.join(".work/portable/armour-index.json"), dir.join("armour-index.json")),
    ];
    for (src, dst) in pairs {
        if src.is_file() && !dst.is_file() {
            if fs::copy(&src, &dst).is_ok() {
                copied += 1;
            }
        }
    }
    copied
}

/// Built-in cross-platform per-user installer (`--install`):
/// - Windows: `%LOCALAPPDATA%\Programs\JBM Armour Studio\JBM Armour Studio.exe` + Start Menu & Desktop shortcuts + Uninstall entry
/// - Linux:   `~/.local/bin/jbm-armour-studio` + `~/.local/share/applications/jbm-armour-studio.desktop`
pub fn install_self(desktop_shortcut: bool) -> Result<PathBuf, String> {
    let cur = env::current_exe().map_err(|e| format!("Locate executable: {e}"))?;
    fs::create_dir_all(app_data_dir()).map_err(|e| format!("Create AppData: {e}"))?;

    #[cfg(target_os = "windows")]
    {
        let la = env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA unavailable")?;
        let install_dir = PathBuf::from(&la).join("Programs").join("JBM Armour Studio");
        fs::create_dir_all(&install_dir).map_err(|e| format!("Create install dir: {e}"))?;
        let target = install_dir.join("JBM Armour Studio.exe");
        if cur != target {
            fs::copy(&cur, &target).map_err(|e| format!("Copy executable: {e}"))?;
        }
        // Create Start Menu shortcut + optional Desktop shortcut + per-user Uninstall registry entry
        let start_menu = PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
            .join(r"Microsoft\Windows\Start Menu\Programs\JBM Armour Studio.lnk");
        let desktop_lnk = PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default())
            .join(r"Desktop\JBM Armour Studio.lnk");
        let t_esc = target.to_string_lossy().replace('\'', "''");
        let sm_esc = start_menu.to_string_lossy().replace('\'', "''");
        let dk_esc = desktop_lnk.to_string_lossy().replace('\'', "''");
        let id_esc = install_dir.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "$ws=New-Object -ComObject WScript.Shell; \
             $s=$ws.CreateShortcut('{sm_esc}'); $s.TargetPath='{t_esc}'; $s.WorkingDirectory='{id_esc}'; $s.Save(); \
             if ({}) {{ $d=$ws.CreateShortcut('{dk_esc}'); $d.TargetPath='{t_esc}'; $d.WorkingDirectory='{id_esc}'; $d.Save(); }} \
             $rk='HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\JBMArmourStudio'; \
             New-Item -Path $rk -Force | Out-Null; \
             Set-ItemProperty $rk DisplayName 'JBM Armour Studio'; \
             Set-ItemProperty $rk DisplayVersion '{APP_VERSION}'; \
             Set-ItemProperty $rk Publisher 'JBM'; \
             Set-ItemProperty $rk InstallLocation '{id_esc}'; \
             Set-ItemProperty $rk UninstallString ('\"{t_esc}\" --uninstall');",
            if desktop_shortcut { "$true" } else { "$false" }
        );
        let _ = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &ps])
            .status();
        Ok(target)
    }

    #[cfg(not(target_os = "windows"))]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = desktop_shortcut;
        let home = PathBuf::from(env::var_os("HOME").ok_or("HOME unavailable")?);
        let bin_dir = home.join(".local/bin");
        fs::create_dir_all(&bin_dir).map_err(|e| format!("Create ~/.local/bin: {e}"))?;
        let target = bin_dir.join("jbm-armour-studio");
        if cur != target {
            fs::copy(&cur, &target).map_err(|e| format!("Copy binary: {e}"))?;
        }
        fs::set_permissions(&target, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("chmod +x: {e}"))?;
        let apps_dir = home.join(".local/share/applications");
        fs::create_dir_all(&apps_dir).ok();
        let desktop_entry = format!(
            "[Desktop Entry]\n\
             Type=Application\n\
             Name=JBM Armour Studio\n\
             Comment=Dragonwilds 3D Armor Editor & JBM Morph Converter\n\
             Exec=\"{}\" %f\n\
             Terminal=false\n\
             Categories=Graphics;3DGraphics;Game;\n",
            target.display()
        );
        let _ = fs::write(apps_dir.join("jbm-armour-studio.desktop"), desktop_entry);
        Ok(target)
    }
}

pub fn uninstall_self() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        let start_menu = PathBuf::from(env::var_os("APPDATA").unwrap_or_default())
            .join(r"Microsoft\Windows\Start Menu\Programs\JBM Armour Studio.lnk");
        let desktop_lnk = PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default())
            .join(r"Desktop\JBM Armour Studio.lnk");
        let _ = fs::remove_file(start_menu);
        let _ = fs::remove_file(desktop_lnk);
        let _ = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command",
                "Remove-Item 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\JBMArmourStudio' -Force -ErrorAction SilentlyContinue"])
            .status();
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(home) = env::var_os("HOME") {
            let h = PathBuf::from(home);
            let _ = fs::remove_file(h.join(".local/share/applications/jbm-armour-studio.desktop"));
            let _ = fs::remove_file(h.join(".local/bin/jbm-armour-studio"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_and_repo_validation() {
        assert!(parse_semver("v0.4.0") > parse_semver("0.3.0"));
        assert!(parse_semver("v0.3.1") > parse_semver("v0.3.0"));
        assert!(parse_semver("v0.3.0") == parse_semver("0.3.0"));
        assert!(validate_repo_slug("gh0sted5456-us/jbm-armour-convert").is_ok());
        assert!(validate_repo_slug("../bad/repo").is_err());
        assert!(validate_repo_slug("onlyone").is_err());
    }
}
