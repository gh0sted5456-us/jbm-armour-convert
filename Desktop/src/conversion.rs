use crate::updater;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, BufRead, Read};
#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const FIGHTER: &str = "TikoOSRS_FighterTorso";
const STEEL: &str = "RSHCRBBB3_P";
#[cfg(target_os = "windows")]
const HIDE: u32 = 0x08000000;

fn hide_window(cmd: &mut Command) -> &mut Command {
    #[cfg(target_os = "windows")]
    {
        cmd.creation_flags(HIDE);
    }
    cmd
}

fn reader_exe(root: &Path) -> PathBuf {
    #[cfg(target_os = "windows")]
    { root.join("Reader/bin/Release/net10.0/JbmArmour.exe") }
    #[cfg(not(target_os = "windows"))]
    { root.join("Reader/bin/Release/net10.0/JbmArmour") }
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Piece {
    Batch,
    Fighter,
    Steel,
}
#[derive(Debug, Clone)]
pub struct Input {
    path: PathBuf,
    pub piece: Piece,
    pub full: bool,
    license: Option<PathBuf>,
    review: Value,
    details: Value,
    batch: Value,
}

impl Input {
    pub fn selection(&self) -> Value {
        let (name, body) = match self.piece {
            Piece::Batch if self.batch["supported"] != true => ("Wearable inventory", "Vanilla"),
            Piece::Batch if self.batch["automatic"] == true => ("JBM automatic fit", "Vanilla"),
            Piece::Batch => ("TikoMods armour collection", "Vanilla"),
            Piece::Fighter => ("Fighter Torso", "Vanilla"),
            Piece::Steel => ("Steel Armour chest", "RBBB"),
        };
        json!({"state":"picked","name":name,"file":self.path.file_name().unwrap_or_default().to_string_lossy(),"body":body,"full":self.full,"batch":self.batch,"details":self.details,"files":self.review["files"]})
    }
    pub fn set_license(&mut self, root: &Path, license: Option<PathBuf>) -> Result<(), String> {
        let mut cmd = Command::new(reader_exe(root));
        hide_window(&mut cmd);
        let result = cmd
            .arg("--notices")
            .arg(&self.path)
            .arg(license.as_deref().unwrap_or(Path::new("-")))
            .output()
            .map_err(|_| "Cannot start the notice scanner.")?;
        if !result.status.success() {
            return Err(String::from_utf8_lossy(&result.stderr)
                .trim()
                .chars()
                .take(200)
                .collect());
        }
        let review: Value =
            serde_json::from_slice(&result.stdout).map_err(|_| "Notice check failed.")?;
        if !review["files"].is_array() || !review["fingerprint"].is_string() {
            return Err("Notice list missing.".into());
        }
        self.review = review;
        self.license = license;
        Ok(())
    }
    pub fn check(&self, body: &str, mode: &str) -> Result<(), String> {
        if !matches!(mode, "MeshOnly" | "Standalone") {
            return Err("Only full replacements can be exported.".into());
        }
        match (self.piece, body, mode) {
            (Piece::Batch, "Vanilla", "Standalone" | "MeshOnly")
                if self.batch["supported"] == true =>
            {
                Ok(())
            }
            (Piece::Fighter, "Vanilla", "Standalone" | "MeshOnly") if self.full => Ok(()),
            (Piece::Fighter, "Vanilla", "Standalone" | "MeshOnly") => {
                Err("Drop the full Fighter Torso folder or ZIP to include the recipe.".into())
            }
            (Piece::Steel, "RBBB", _) => {
                Err("Steel proof cannot replace a full mod.".into())
            }
            _ => Err("Choose the body this armour was made for.".into()),
        }
    }
}

fn hash(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|_| "Could not read the mod. Check file access.")?;
    let mut sha = Sha256::new();
    io::copy(&mut file, &mut sha).map_err(|_| "Failed to read the mod.")?;
    Ok(format!("{:X}", sha.finalize()))
}

fn detect(root: &Path, mut path: PathBuf) -> Result<Input, String> {
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    if !path.exists() {
        return Err("This item is no longer available. Drop it again.".into());
    }
    let is_trio_file = path.is_file() && matches!(ext.as_str(), "pak" | "utoc" | "ucas");
    if is_trio_file {
        for e in ["pak", "utoc", "ucas"] {
            let sibling = path.with_extension(e);
            if !sibling.is_file() {
                return Err(format!(
                    "Missing {}. Keep all three files (.pak, .utoc, .ucas) together.",
                    sibling.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }
    let has_any_trio_in_dir = path.is_dir()
        && fs::read_dir(&path)
            .ok()
            .is_some_and(|rd| {
                rd.flatten().any(|e| {
                    e.path()
                        .extension()
                        .is_some_and(|x| x.eq_ignore_ascii_case("utoc"))
                        || e.path().join("paks").is_dir()
                })
            });
    let scan_folder = path.is_dir()
        && !path
            .join(format!("paks/{FIGHTER}/{FIGHTER}.utoc"))
            .is_file()
        && (has_any_trio_in_dir
            || ["assets", "RuneSchema", "mods", "paks"]
                .iter()
                .any(|name| path.join(name).is_dir()));
    // Support ANY mod .zip, ANY standalone pak trio (.pak/.utoc/.ucas), or ANY folder containing pak trios!
    if (path.is_file() && ext == "zip") || is_trio_file || scan_folder {
        let mut cmd = Command::new(reader_exe(root));
        hide_window(&mut cmd);
        let scan = cmd
            .arg("--scan-zip")
            .arg(&path)
            .output()
            .map_err(|_| "Cannot start the pak trio / archive reader.")?;
        if !scan.status.success() {
            let err_txt = String::from_utf8_lossy(&scan.stderr).trim().to_string();
            return Err(if err_txt.is_empty() {
                "Cannot read the pak trio or archive.".into()
            } else {
                err_txt.chars().take(200).collect()
            });
        }
        let batch: Value =
            serde_json::from_slice(&scan.stdout).map_err(|_| "Invalid pak trio inventory.")?;
        if batch["wearables"].as_u64().unwrap_or(0) > 0
            || batch["trios"].as_array().is_some_and(|a| !a.is_empty())
        {
            return Ok(Input {
                path,
                piece: Piece::Batch,
                full: true,
                license: None,
                review: Value::Null,
                details: Value::Null,
                batch,
            });
        }
        // If it's a single known Steel proof trio, fall through to legacy Steel proof handling
        if !is_trio_file {
            return Err("No PAK, UTOC or UCAS files or wearable armor meshes were found.".into());
        }
    }
    if path.is_dir() {
        let module = path.join(format!("paks/{FIGHTER}/{FIGHTER}.utoc"));
        let fighter = path.join(format!("{FIGHTER}.utoc"));
        let steel = path.join(format!("{STEEL}.utoc"));
        let found: Vec<_> = [module, fighter, steel]
            .into_iter()
            .filter(|p| p.is_file())
            .collect();
        if found.len() != 1 {
            return Err("No .pak/.utoc/.ucas trio or armor meshes found in this folder.".into());
        }
        path = found.into_iter().next().unwrap();
    } else if !matches!(ext.as_str(), "pak" | "utoc" | "ucas") {
        return Err("Choose a mod ZIP, a folder, or a PAK / UTOC / UCAS trio.".into());
    }
    for e in ["pak", "utoc", "ucas"] {
        let sibling = path.with_extension(e);
        if !sibling.is_file() {
            return Err(format!(
                "Missing {}. Keep all three files together.",
                sibling.file_name().unwrap().to_string_lossy()
            ));
        }
    }
    let piece =
        match hash(&path.with_extension("utoc"))?.as_str() {
            "B9F5000785F7712B2DCF876FA945EAB70218A59D5FE2B1AE62CFB0E1246E45E8" => Piece::Fighter,
            "3BA6145311CD9BFA6FC1E088B3E3580B8C73ECA3ACF29EA9481F3F7B30297B91" => Piece::Steel,
            _ => return Err(
                "This build supports the original Fighter Torso 1.0.0 and RBBB 3 Steel chest only."
                    .into(),
            ),
        };
    let full = piece == Piece::Steel
        || path.ancestors().nth(3).is_some_and(|root| {
            root.join("mod.json").is_file()
                && root.join("assets/10-items.jsonc").is_file()
                && root.join("recipes/20-recipes.jsonc").is_file()
        });
    Ok(Input {
        path,
        piece,
        full,
        license: None,
        review: Value::Null,
        details: Value::Null,
        batch: Value::Null,
    })
}

fn validate_motion(items: &[Value], ids: &[String], rigid: &[String]) -> Result<(), String> {
    let mut groups = std::collections::HashMap::new();
    let mut count = 0;
    for row in items {
        let Some(id) = row["id"].as_str() else { continue };
        if !ids.iter().any(|s| s == id) { continue }
        let off = rigid.iter().any(|s| s == id);
        if off {
            if row["convert"] != true || !matches!(row["slot"].as_str(), Some("Legs" | "Torso")) {
                return Err("Only selected chest and leg pieces have jiggle settings.".into());
            }
            count += 1;
        }
        if let Some(group) = row["shared"].as_str() {
            if groups.insert(group, off).is_some_and(|old| old != off) {
                return Err("Colours sharing one mesh must use the same jiggle setting.".into());
            }
        }
    }
    if count != rigid.len() {return Err("Invalid or duplicate rigid item.".into())}
    Ok(())
}

fn validate_hair(items: &[Value], ids: &[String], hidden: &[String]) -> Result<(),String> {
    let mut count=0;
    let mut groups=std::collections::HashMap::new();
    for row in items {
        let Some(id)=row["id"].as_str() else {continue};
        if !ids.iter().any(|s|s==id){continue}
        let hide=hidden.iter().any(|s|s==id);
        if hide {
            if row["slot"]!="Head" || row["convert"]!=true {return Err("Hide hair requires a selected hat or hood.".into())}
            count+=1;
        }
        if let Some(group)=row["shared"].as_str() {
            if groups.insert(group,hide).is_some_and(|old|old!=hide){return Err("Shared headwear needs one hair setting.".into())}
        }
    }
    if count!=hidden.len(){return Err("Invalid or duplicate headwear.".into())}
    Ok(())
}

/// Loads or extracts Vanilla Male, Vanilla Female & JBM Female character models + heads + textures
/// into persistent AppData Local (`<appdata>/bodies/`). Subsequent launches load straight from AppData!
pub fn preview_bodies(root: &Path, force_refresh: bool) -> Result<(PathBuf, Value), String> {
    let out_dir = updater::bodies_cache_dir();
    fs::create_dir_all(&out_dir).map_err(|_| "Cannot create AppData bodies cache folder.")?;
    let stamp = out_dir.join("bodies.json");
    if !force_refresh && stamp.is_file() && out_dir.join("female.jbm3").is_file() && out_dir.join("male.jbm3").is_file() {
        if let Ok(bytes) = fs::read(&stamp) {
            if let Ok(val) = serde_json::from_slice::<Value>(&bytes) {
                return Ok((out_dir, val));
            }
        }
    }
    let exe = reader_exe(root);
    if !exe.is_file() {
        return Err(format!(
            "Character models not cached in {} yet, and local game reader is unavailable. Run Initial Setup on a machine with Dragonwilds installed.",
            out_dir.display()
        ));
    }
    let mut cmd = Command::new(&exe);
    hide_window(&mut cmd);
    let jbm_dir = updater::jbm_data_dir();
    if jbm_dir.join("Female.npz").is_file() && jbm_dir.join("Male.npz").is_file() {
        cmd.env("JBM_MORPHS_DIR", &jbm_dir);
    }
    let result = cmd
        .arg("--preview-bodies")
        .arg(&out_dir)
        .output()
        .map_err(|_| "Cannot start the 3D body extractor.")?;
    if !result.status.success() {
        let msg = String::from_utf8_lossy(&result.stderr);
        let first = msg.lines().next().unwrap_or("Failed to extract Dragonwilds character models.");
        return Err(first.chars().take(180).collect());
    }
    let val: Value = serde_json::from_slice(&result.stdout).map_err(|_| "Invalid 3D body metadata.")?;
    Ok((out_dir, val))
}

pub fn preview_armor(
    root: &Path,
    input: &Input,
    mesh: &str,
    sex: &str,
    slot: &str,
) -> Result<(PathBuf, Value), String> {
    let out_dir = updater::app_data_dir().join("preview/armors");
    fs::create_dir_all(&out_dir).map_err(|_| "Cannot create armor preview folder.")?;
    let mut sha = Sha256::new();
    sha.update(input.path.to_string_lossy().as_bytes());
    sha.update(b"|");
    sha.update(mesh.as_bytes());
    sha.update(b"|");
    sha.update(sex.as_bytes());
    let key = format!("armor-{:X}.jbm3", sha.finalize());
    let out_file = out_dir.join(format!("{}.jbm3", &key[..22]));
    let mut cmd = Command::new(reader_exe(root));
    hide_window(&mut cmd);
    let jbm_dir = updater::jbm_data_dir();
    if jbm_dir.join("Female.npz").is_file() && jbm_dir.join("Male.npz").is_file() {
        cmd.env("JBM_MORPHS_DIR", &jbm_dir);
    }
    let result = cmd
        .arg("--preview-armor")
        .arg(&input.path)
        .arg(mesh)
        .arg(sex)
        .arg(slot)
        .arg(&out_file)
        .output()
        .map_err(|_| "Cannot start the 3D armor preview exporter.")?;
    if !result.status.success() {
        let msg = String::from_utf8_lossy(&result.stderr);
        let first = msg.lines().next().unwrap_or("Failed to load 3D armor mesh.");
        return Err(first.chars().take(180).collect());
    }
    let val: Value =
        serde_json::from_slice(&result.stdout).map_err(|_| "Invalid 3D armor metadata.")?;
    Ok((out_file, val))
}

pub fn convert(
    root: &Path,
    input: &Input,
    body: &str,
    mode: &str,
    ids: &[String],
    url: &str,
    rigid: &[String],
    hidden: &[String],
    overrides: Option<&Value>,
    mut progress: impl FnMut(u8, &str),
) -> Result<(PathBuf, Value), String> {
    input.check(body, mode)?;
    if !hidden.is_empty() && (input.piece != Piece::Batch || mode != "MeshOnly") {
        return Err("Hide hair requires standalone headwear.".into());
    }
    if url.len() > 2048 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Use a full mod page URL without spaces.".into());
    }
    if input.piece == Piece::Batch {
        let items = input.batch["items"].as_array().ok_or("Missing inventory")?;
        let found = items
            .iter()
            .filter(|r| r["convert"] == true && ids.iter().any(|s| r["id"] == s.as_str()))
            .count();
        if ids.is_empty() || ids.len() > items.len() || found != ids.len() {
            return Err("Select available armour pieces.".into());
        }
        validate_motion(items, ids, rigid)?;
        validate_hair(items, ids, hidden)?;
    } else if !rigid.is_empty() && (input.piece != Piece::Fighter || rigid != ["single"]) {
        return Err("Invalid single-piece motion setting.".into());
    }
    let runner = if option_env!("JAC_PAYLOAD_MANIFEST").is_some() {
        root.join("PowerShell/pwsh.exe")
    } else {
        PathBuf::from(
            fs::read_to_string(root.join(".work/pwsh.txt"))
                .map_err(|_| "Run Build.ps1 to register PowerShell 7.")?
                .trim(),
        )
    };
    if !runner.is_absolute()
        || runner
            .file_name()
            .is_none_or(|s| !s.eq_ignore_ascii_case("pwsh.exe"))
        || !runner.is_file()
    {
        return Err("PowerShell 7 moved. Run Build.ps1 again.".into());
    }
    let overrides_file = if let Some(ov) = overrides.filter(|v| v.as_object().is_some_and(|m| !m.is_empty())) {
        let dir = root.join(".work/preview");
        fs::create_dir_all(&dir).map_err(|_| "Cannot create overrides folder.")?;
        let bytes = serde_json::to_vec(ov).map_err(|_| "Invalid manual fit overrides.")?;
        let mut sha = Sha256::new();
        sha.update(&bytes);
        let path = dir.join(format!("overrides-{:X}.json", sha.finalize()));
        fs::write(&path, &bytes).map_err(|_| "Cannot save manual fit overrides.")?;
        Some(path)
    } else {
        None
    };
    let mut cmd = Command::new(&runner);
    hide_window(&mut cmd);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(root.join("Desktop/Convert.ps1"))
        .current_dir(root)
        .env("JAC_INPUT", &input.path)
        .env("JAC_AUTOFIT", if input.batch["automatic"] == true { "1" } else { "0" })
        .env("JAC_SOURCE_HASH", input.batch["sourceHash"].as_str().unwrap_or(""))
        .env(
            "JAC_BATCH",
            if input.piece == Piece::Batch {
                "1"
            } else {
                "0"
            },
        )
        .env("JAC_BODY", body)
        .env("JAC_MODE", mode)
        .env("JAC_JIGGLE", if input.piece == Piece::Fighter && !rigid.is_empty() { "0" } else { "1" })
        .env("JAC_HIDE_HAIR", json!(hidden).to_string())
        .env("JAC_RIGID", json!(rigid).to_string())
        .env("JAC_SOURCE_URL", url)
        .env("JAC_SELECTION", json!(ids).to_string())
        .env(
            "JAC_NOTICE_HASH",
            input.review["fingerprint"]
                .as_str()
                .ok_or("Check notices before conversion.")?,
        )
        .env(
            "JAC_LICENSE",
            input.license.as_deref().unwrap_or(Path::new("")),
        )
        .env_remove("JBM_GAME_TOC")
        .env("POWERSHELL_TELEMETRY_OPTOUT", "1");
    if let Some(ref ov_path) = overrides_file {
        cmd.env("JAC_FIT_OVERRIDES", ov_path);
    } else {
        cmd.env_remove("JAC_FIT_OVERRIDES");
    }
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .spawn()
        .map_err(|_| "Could not start the local converter.")?;
    let stderr = child.stderr.take().unwrap();
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.take(1024 * 1024).read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let mut output = None;
    for line in io::BufReader::new(child.stdout.take().unwrap())
        .split(b'\n')
        .map_while(Result::ok)
    {
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end();
        if let Some(path) = text.strip_prefix("JAC_OUTPUT=") {
            output = Some(PathBuf::from(path));
        }
        if let Some((n, label)) = text
            .strip_prefix("JAC_PROGRESS=")
            .and_then(|s| s.split_once('|'))
        {
            if let Ok(percent @ 1..=99) = n.parse::<u8>() {
                progress(percent, label);
            }
        }
    }
    let status = child
        .wait()
        .map_err(|_| "Could not check converter status.")?;
    let err = errors.join().unwrap_or_default();
    if !status.success() {
        let msg = err
            .lines()
            .find_map(|s| s.strip_prefix("JAC_ERROR="))
            .unwrap_or("Conversion failed. Check the original mod and local tools.");
        return Err(msg.chars().take(156).collect());
    }
    let zip = output.ok_or("No verified ZIP was returned.")?;
    if !zip.is_file()
        || !zip.starts_with(root.join(".work"))
        || zip.extension().is_none_or(|e| e != "zip")
    {
        return Err("Unexpected output location.".into());
    }
    let bytes =
        fs::read(zip.with_file_name("comparison.json")).map_err(|_| "Missing mesh comparison.")?;
    let comparison: Value =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid mesh comparison.")?;
    if !comparison.as_array().is_some_and(|pairs| !pairs.is_empty()) {
        return Err("No converted meshes found.".into());
    }
    // Keep the player-facing folder separate from converter work files.
    let folder = zip.with_file_name("Output");
    fs::create_dir_all(&folder).map_err(|_| "Could not create a clean output folder.")?;
    let deliverable = folder.join(zip.file_name().ok_or("Missing ZIP name.")?);
    fs::rename(&zip, &deliverable).map_err(|_| "Could not finalize the replacement ZIP.")?;
    // Also expose loose converted pak trio (.pak/.utoc/.ucas/.jbmfit) right in Output/PakTrio/ if produced!
    let loose_src = zip.with_file_name("PakTrio");
    if loose_src.is_dir() {
        let loose_dst = folder.join("PakTrio");
        let _ = fs::create_dir_all(&loose_dst);
        if let Ok(rd) = fs::read_dir(&loose_src) {
            for ent in rd.flatten() {
                if ent.path().is_file() {
                    let _ = fs::copy(ent.path(), loose_dst.join(ent.file_name()));
                }
            }
        }
    }
    Ok((deliverable, comparison))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn independent_motion() {
        let rows = [json!({"id":"a","slot":"Torso","convert":true}),
                    json!({"id":"b","slot":"Legs","convert":true,"shared":"leg"}),
                    json!({"id":"c","slot":"Legs","convert":true,"shared":"leg"}),
                    json!({"id":"hat","slot":"Head","convert":true})];
        let ids = ["a","b","c","hat"].map(String::from);
        assert!(validate_motion(&rows,&ids,&ids[1..3]).is_ok());
        assert!(validate_motion(&rows,&ids,&ids[..1]).is_ok());
        assert!(validate_motion(&rows,&ids,&ids[1..2]).is_err());
        assert!(validate_motion(&rows,&ids,&ids[3..]).is_err());
        assert!(validate_motion(&rows,&ids[..1],&ids[1..3]).is_err());
    }
    #[test]
    fn supported_combinations() {
        let mut file = Input {
            path: "a".into(),
            piece: Piece::Fighter,
            full: false,
            license: None,
            review: Value::Null,
            details: Value::Null,
            batch: Value::Null,
        };
        assert!(file.check("Vanilla", "AddOn").is_err());
        assert!(file.check("Vanilla", "MeshOnly").is_err());
        assert!(file.check("Vanilla", "Standalone").is_err());
        file.full = true;
        assert!(file.check("Vanilla", "Standalone").is_ok());
        assert!(file.check("Vanilla", "MeshOnly").is_ok());
        assert!(file.check("RBBB", "Standalone").is_err());
        file.piece = Piece::Steel;
        assert!(file.check("RBBB", "AddOn").is_err());
        assert!(file.check("RBBB", "Standalone").is_err());
        assert!(file.check("Vanilla", "AddOn").is_err());
    }
}
const PACK: &str = "RBBB.jbm-source.json";
const PROFILE: &str = include_str!("../Optional/RBBB.jbm-source.json");
fn valid_pack(bytes: &[u8]) -> bool {
    let Ok(json) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    json == serde_json::from_str::<Value>(PROFILE).unwrap()
}
pub fn enabled(root: &Path) -> bool {
    let file = root.join("Sources").join(PACK);
    fs::metadata(&file).is_ok_and(|m| m.len() < 4096)
        && fs::read(file).is_ok_and(|data| valid_pack(&data))
}
pub fn import(root: &Path, file: &Path) -> Result<(), String> {
    if !fs::metadata(file).is_ok_and(|m| m.len() < 4096)
        || !valid_pack(&fs::read(file).map_err(|_| "Cannot read the source profile.")?)
    {
        return Err("Unrecognised source profile. Use the supported RBBB source file.".into());
    }
    let dir = root.join("Sources");
    fs::create_dir_all(&dir).map_err(|_| "Cannot create Sources.")?;
    if enabled(root) {
        return Ok(());
    }
    use std::io::Write;
    let mut target = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(dir.join(PACK))
        .map_err(|_| "Check your Sources folder. An existing profile was left untouched.")?;
    target
        .write_all(PROFILE.as_bytes())
        .map_err(|_| "Cannot save the RBBB profile.".into())
}
pub fn inspect(root: &Path, path: PathBuf) -> Result<Input, String> {
    let mut item = detect(root, path)?;
    if item.piece == Piece::Batch && item.batch["supported"] != true {
        return Ok(item);
    }
    if item.piece == Piece::Steel {
        if !enabled(root) {
            return Err(
                "This armour uses RBBB. Drop the optional RBBB source profile first.".into(),
            );
        }
    } else {
        if item.piece != Piece::Batch || item.batch["roots"].get(FIGHTER).is_some() {
            let mut cmd = Command::new(reader_exe(root));
            hide_window(&mut cmd);
            let result = cmd
                .arg(&item.path)
                .arg("--identify-fighter")
                .output()
                .map_err(|_| "Build the local armour reader first.")?;
            if !result.status.success()
                || String::from_utf8_lossy(&result.stdout).trim() != "IronArmour_01"
            {
                return Err("Could not verify the Fighter Torso 1.0.0 Iron Armour bindings.".into());
            }
        }
        let profile = root.join("private/Motion-v1.bin");
        if hash(&profile).ok().as_deref()
            != Some("CE1DFC41B2A59CFEE8D6DEC9292C284C9208261F6E226D6DE93882104AF706D6")
        {
            return Err(
                "The local JBM motion data is missing or changed."
                    .into(),
            );
        }
    }
    if item.piece != Piece::Batch {
        let mut cmd = Command::new(reader_exe(root));
        hide_window(&mut cmd);
        let result = cmd
            .arg("--piece-details")
            .arg(&item.path)
            .arg(if item.piece == Piece::Steel {
                "Steel"
            } else {
                "Fighter"
            })
            .output()
            .map_err(|_| "Cannot start the mesh reader.")?;
        if !result.status.success() {
            return Err("Could not verify the original mesh and skeleton. Check the source trio and game mapping.".into());
        }
        item.details =
            serde_json::from_slice(&result.stdout).map_err(|_| "Invalid mesh details.")?;
    }
    item.set_license(root, None)?;
    Ok(item)
}

#[cfg(test)]
mod checks {
    use super::*;
    #[test]
    fn hair_only_on_selected_heads(){
        let rows=[json!({"id":"a","convert":true,"slot":"Head","shared":"h"}),json!({"id":"b","convert":true,"slot":"Head","shared":"h"}),json!({"id":"c","convert":true,"slot":"Legs"})];
        let ids=["a".into(),"b".into(),"c".into()];
        assert!(validate_hair(&rows,&ids,&ids[..2]).is_ok());
        assert!(validate_hair(&rows,&ids,&ids[..1]).is_err());
        assert!(validate_hair(&rows,&ids,&ids[2..]).is_err());
        assert!(validate_hair(&rows,&ids[2..],&ids[..2]).is_err());
    }
    #[test]
    fn data_only() {
        assert!(valid_pack(PROFILE.as_bytes()));
        assert!(!valid_pack(br#"{"id":"RBBB","run":"anything"}"#));
        assert!(!valid_pack(
            PROFILE.replace("Standalone", "AddOn").as_bytes()
        ));
    }
    #[test]
    #[ignore]
    fn local_conversion() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .to_path_buf();
        let path = PathBuf::from(std::env::var_os("JAC_TEST_MODULE").unwrap());
        let item = inspect(&root, path).unwrap();
        if item.piece == Piece::Batch {
            assert_eq!(item.batch["items"].as_array().unwrap().len(), 52);
            assert_eq!(item.batch["eligible"], 41);
            assert!(item.check("Vanilla", "Standalone").is_ok());
            assert!(item.check("Vanilla", "MeshOnly").is_ok());
            assert!(item.check("RBBB", "AddOn").is_err());
        }
        let ids: Vec<String> = item.batch["items"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| r["convert"] == true)
            .map(|r| r["id"].as_str().unwrap().to_string())
            .collect();
        let mut last = 0;
        let (zip, pairs) = convert(
            &root,
            &item,
            "Vanilla",
            "MeshOnly",
            &ids,
            "",
            &[],
            &[],
            None,
            |pct, label| {
                assert!(pct >= last && !label.is_empty());
                last = pct;
            },
        )
        .unwrap();
        assert_eq!(last, 96);
        for pair in pairs.as_array().unwrap() {
            for key in ["mesh", "skeleton", "materials"] {
                assert_eq!(pair["original"][key], pair["converted"][key]);
            }
            assert!(!pair["converted"]["morphs"].as_array().unwrap().is_empty());
        }
        assert_eq!(
            pairs.as_array().unwrap().len(),
            if item.piece == Piece::Batch { 34 } else { 2 }
        );
        println!("{}", zip.display());
    }
}
