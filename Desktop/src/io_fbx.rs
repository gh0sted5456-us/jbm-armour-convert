use crate::math::{Mat4, Vec2, Vec3};
use crate::mesh::{MaterialData, Mesh3D, TextureData, compute_smooth_normals};
use flate2::read::ZlibDecoder;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

/// Pure-Rust Binary FBX (v7.1–7.7, 32-bit and 64-bit headers, zlib-compressed arrays) + ASCII FBX
/// importer that extracts meshes, fan-triangulates quads/n-gons, reads UVs, materials, local TRS,
/// embedded textures, AND external sidecar / Meshy ZIP PBR textures into Dragonwilds Z-up cm space.
pub fn load_fbx(path: &Path) -> Result<Mesh3D, String> {
    let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CustomFbx")
        .to_string();
    let tex_lib = path
        .parent()
        .map(TextureLibrary::from_dir)
        .unwrap_or_default();
    parse_fbx_bytes_with_textures(&bytes, name, &tex_lib)
}

/// Fast central-directory check: returns `true` if `path` is a `.zip` containing 3D meshes
/// (`.fbx` / `.glb` / `.gltf`) and NO Dragonwilds UE IoStore/Pak files (`.utoc` / `.ucas` / `.pak`).
pub fn is_3d_asset_zip(path: &Path) -> bool {
    if !path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
    {
        return false;
    }
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    let mut has_3d = false;
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index_raw(i) else {
            continue;
        };
        let lower = entry.name().replace('\\', "/").to_ascii_lowercase();
        if lower.starts_with("__macosx/") || lower.ends_with('/') {
            continue;
        }
        if lower.ends_with(".utoc") || lower.ends_with(".ucas") || lower.ends_with(".pak") {
            return false;
        }
        if lower.ends_with(".fbx") || lower.ends_with(".glb") || lower.ends_with(".gltf") {
            has_3d = true;
        }
    }
    has_3d
}

/// Loads a Meshy.ai / 3D Asset `.zip` containing `.fbx` (and/or `.glb`/`.gltf`) plus sidecar
/// `.png`/`.jpg`/`.webp`/`.tga`/`.bmp` textures (including inside `textures/` subfolders).
/// Automatically binds the BaseColor/Albedo texture (never accidentally binding Normal/Roughness/Metallic maps!).
pub fn load_3d_asset_zip(path: &Path) -> Result<Vec<Mesh3D>, String> {
    let file = fs::File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| format!("Invalid ZIP '{}': {e}", path.display()))?;

    let mut tex_lib = TextureLibrary::default();
    let mut fbx_entries: Vec<(String, String, Vec<u8>)> = Vec::new(); // (rel, stem, bytes)
    let mut glb_entries: Vec<(String, String)> = Vec::new(); // (rel, stem)
    let mut has_gltf = false;

    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| format!("ZIP entry {i} error: {e}"))?;
        if entry.is_dir() {
            continue;
        }
        let rel = entry.name().replace('\\', "/");
        let lower = rel.to_ascii_lowercase();
        if lower.starts_with("__macosx/") || lower.contains("/._") {
            continue;
        }
        if is_image_ext(&lower) {
            if entry.size() <= 64 * 1024 * 1024 {
                let mut buf = Vec::with_capacity(entry.size() as usize);
                if entry.read_to_end(&mut buf).is_ok() && !buf.is_empty() {
                    tex_lib.insert(&rel, buf);
                }
            }
        } else if lower.ends_with(".fbx") {
            let mut buf = Vec::with_capacity(entry.size() as usize);
            entry.read_to_end(&mut buf).map_err(|e| format!("Read FBX '{rel}' from ZIP: {e}"))?;
            let stem = Path::new(&rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("MeshyArmor")
                .to_string();
            fbx_entries.push((rel, stem, buf));
        } else if lower.ends_with(".glb") {
            let stem = Path::new(&rel)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("MeshyArmor")
                .to_string();
            glb_entries.push((rel, stem));
        } else if lower.ends_with(".gltf") {
            has_gltf = true;
        }
    }

    let mut out_meshes = Vec::new();
    let mut loaded_stems: HashSet<String> = HashSet::new();

    // 1. Parse all FBX files directly from memory with the ZIP's full sidecar texture library
    for (_rel, stem, bytes) in &fbx_entries {
        let mesh = parse_fbx_bytes_with_textures(bytes, stem.clone(), &tex_lib)?;
        loaded_stems.insert(stem.to_ascii_lowercase());
        out_meshes.push(mesh);
    }

    // 2. Also load any non-duplicate .glb / .gltf files (e.g. Meshy GLB/GLTF+textures ZIPs)
    if has_gltf || glb_entries.iter().any(|(_, s)| !loaded_stems.contains(&s.to_ascii_lowercase())) {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp_dir = std::env::temp_dir().join(format!("jbm_zip_3d_{}_{}", std::process::id(), stamp));
        fs::create_dir_all(&tmp_dir).map_err(|e| format!("Create temp extract dir: {e}"))?;

        let extract_res = (|| -> Result<Vec<Mesh3D>, String> {
            let file2 = fs::File::open(path).map_err(|e| format!("Reopen ZIP: {e}"))?;
            let mut ar2 = zip::ZipArchive::new(file2).map_err(|e| format!("Reopen ZIP: {e}"))?;
            let mut extracted_3d = Vec::new();
            for i in 0..ar2.len() {
                let mut e = ar2.by_index(i).map_err(|err| format!("ZIP entry: {err}"))?;
                if e.is_dir() {
                    continue;
                }
                let Some(safe_rel) = e.enclosed_name().map(|p| p.to_path_buf()) else {
                    continue;
                };
                let lower = safe_rel.to_string_lossy().replace('\\', "/").to_ascii_lowercase();
                if lower.starts_with("__macosx/") || lower.contains("/._") {
                    continue;
                }
                let dst = tmp_dir.join(&safe_rel);
                if let Some(par) = dst.parent() {
                    let _ = fs::create_dir_all(par);
                }
                let mut out_f = fs::File::create(&dst).map_err(|err| format!("Extract '{}': {err}", dst.display()))?;
                std::io::copy(&mut e, &mut out_f).map_err(|err| format!("Write '{}': {err}", dst.display()))?;
                if lower.ends_with(".glb") || lower.ends_with(".gltf") {
                    let stem = dst
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_ascii_lowercase();
                    if !loaded_stems.contains(&stem) {
                        extracted_3d.push(dst);
                    }
                }
            }
            let mut extra = Vec::new();
            for p3d in extracted_3d {
                let stem = p3d.file_stem().and_then(|s| s.to_str()).unwrap_or("MeshyArmor").to_string();
                if let Ok(parts) = crate::io_glb::load_glb_or_gltf_parts(&p3d) {
                    for mut m in parts {
                        // Attach best sidecar BaseColor if GLB/GLTF had an untextured material
                        for mat in &mut m.materials {
                            if mat.texture.is_none() {
                                if let Some(t) = tex_lib.best_albedo_for(&stem, &mat.name) {
                                    mat.texture = Some(t);
                                    mat.base_color = [1.0, 1.0, 1.0, 1.0];
                                }
                            }
                        }
                        extra.push(m);
                    }
                }
            }
            Ok(extra)
        })();
        let _ = fs::remove_dir_all(&tmp_dir);
        if let Ok(extra) = extract_res {
            out_meshes.extend(extra);
        } else if out_meshes.is_empty() {
            return extract_res;
        }
    }

    if out_meshes.is_empty() {
        return Err(format!("No readable .fbx / .glb / .gltf mesh found inside '{}'.", path.display()));
    }
    Ok(out_meshes)
}

fn is_image_ext(lower: &str) -> bool {
    lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".tga")
        || lower.ends_with(".bmp")
}

/// Splits a filename/path into lowercase alphanumeric tokens for accurate PBR map classification.
fn name_tokens(s: &str) -> Vec<String> {
    let norm = s.replace('\\', "/");
    let base = norm.rsplit('/').next().unwrap_or(&norm);
    let stem = base.rsplit_once('.').map(|(a, _)| a).unwrap_or(base);
    stem.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect()
}

/// Returns `true` if a texture filename or FBX property clearly denotes a non-albedo utility map
/// (Normal, Roughness, Metallic, AO, ORM, Emissive, Height/Displacement, Opacity/Alpha, Specular).
fn is_non_albedo_name(name: &str) -> bool {
    let toks = name_tokens(name);
    for t in &toks {
        if matches!(
            t.as_str(),
            "normal" | "normals" | "nrm" | "norm" | "nor" | "bump" | "normalmap" | "normalgl" | "normaldx"
                | "roughness" | "rough" | "rgh"
                | "metallic" | "metalness" | "metal" | "met" | "mtl"
                | "ao" | "ambient" | "occlusion" | "ambientocclusion"
                | "orm" | "arm" | "rma" | "mra" | "mrao" | "metallicroughness"
                | "emissive" | "emission" | "emit" | "glow"
                | "height" | "disp" | "displacement"
                | "opacity" | "alpha" | "mask" | "trans" | "transparency"
                | "specular" | "spec" | "gloss" | "glossiness" | "cavity" | "curv" | "curvature"
        ) {
            return true;
        }
    }
    false
}

/// Scores how likely a texture filename is to be the BaseColor / Albedo / Diffuse texture for a mesh/material.
fn albedo_score(rel_path: &str, mesh_stem: &str, mat_name: &str) -> i32 {
    if is_non_albedo_name(rel_path) {
        return -1000;
    }
    let toks = name_tokens(rel_path);
    let mut score = 20i32;
    for t in &toks {
        if matches!(
            t.as_str(),
            "basecolor" | "albedo" | "diffuse" | "diff" | "color" | "colour" | "col" | "bc" | "d" | "c" | "tex" | "texture"
        ) {
            score += 100;
        }
    }
    let lower = rel_path.to_ascii_lowercase();
    if lower.contains("base_color") || lower.contains("basecolor") || lower.contains("albedo") || lower.contains("diffuse") {
        score += 120;
    }
    let mlow = mat_name.to_ascii_lowercase();
    if !mlow.is_empty() && mlow != "material" && mlow != "material_0" && lower.contains(&mlow) {
        score += 70;
    }
    let slow = mesh_stem.to_ascii_lowercase();
    if !slow.is_empty() && lower.contains(&slow) {
        score += 45;
    }
    score
}

#[derive(Default)]
struct TextureLibrary {
    entries: Vec<(String, Vec<u8>)>, // (normalized_rel_lower, raw_bytes)
    by_rel: HashMap<String, usize>,
    by_file: HashMap<String, usize>,
    decoded_cache: std::cell::RefCell<HashMap<usize, Arc<TextureData>>>,
}

impl TextureLibrary {
    fn insert(&mut self, rel_path: &str, bytes: Vec<u8>) {
        let norm = rel_path.replace('\\', "/").trim_start_matches("./").to_ascii_lowercase();
        let file = norm.rsplit('/').next().unwrap_or(&norm).to_string();
        let idx = self.entries.len();
        self.entries.push((norm.clone(), bytes));
        self.by_rel.entry(norm).or_insert(idx);
        self.by_file.entry(file).or_insert(idx);
    }

    fn from_dir(dir: &Path) -> Self {
        let mut lib = Self::default();
        let mut dirs_to_scan = vec![dir.to_path_buf()];
        if let Ok(rd) = fs::read_dir(dir) {
            for ent in rd.flatten() {
                let p = ent.path();
                if p.is_dir() {
                    let dname = p.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
                    if dname == "textures" || dname == "texture" || dname == "maps" || dname.ends_with(".fbm") {
                        dirs_to_scan.push(p);
                    }
                }
            }
        }
        for d in dirs_to_scan {
            let Ok(rd) = fs::read_dir(&d) else { continue; };
            for ent in rd.flatten() {
                let p = ent.path();
                if !p.is_file() { continue; }
                let lower = p.to_string_lossy().to_ascii_lowercase();
                if !is_image_ext(&lower) { continue; }
                if fs::metadata(&p).map(|m| m.len()).unwrap_or(u64::MAX) > 64 * 1024 * 1024 {
                    continue;
                }
                if let Ok(bytes) = fs::read(&p) {
                    let rel = p.strip_prefix(dir).unwrap_or(&p).to_string_lossy().into_owned();
                    lib.insert(&rel, bytes);
                }
            }
        }
        lib
    }

    fn decode_idx(&self, idx: usize) -> Option<Arc<TextureData>> {
        if let Some(cached) = self.decoded_cache.borrow().get(&idx) {
            return Some(cached.clone());
        }
        let (_, raw) = self.entries.get(idx)?;
        let img = image::load_from_memory(raw).ok()?;
        let rgba = img.to_rgba8();
        let arc = Arc::new(TextureData {
            width: rgba.width(),
            height: rgba.height(),
            rgba: rgba.into_raw(),
        });
        self.decoded_cache.borrow_mut().insert(idx, arc.clone());
        Some(arc)
    }

    /// Resolves an FBX `RelativeFilename` or `FileName` string against sidecar / ZIP images.
    fn resolve_ref(&self, fbx_path: &str) -> Option<(String, Arc<TextureData>)> {
        let trimmed = fbx_path.trim().trim_matches('\0');
        if trimmed.is_empty() {
            return None;
        }
        let norm = trimmed.replace('\\', "/").trim_start_matches("./").to_ascii_lowercase();
        let file = norm.rsplit('/').next().unwrap_or(&norm).to_string();
        let idx = self
            .by_rel
            .get(&norm)
            .copied()
            .or_else(|| self.by_file.get(&file).copied())?;
        let tex = self.decode_idx(idx)?;
        Some((self.entries[idx].0.clone(), tex))
    }

    /// Picks the highest-scoring BaseColor / Albedo image (skipping Normal/Roughness/Metallic/AO maps).
    fn best_albedo_for(&self, mesh_stem: &str, mat_name: &str) -> Option<Arc<TextureData>> {
        let mut best: Option<(i32, usize)> = None;
        for (idx, (rel, _)) in self.entries.iter().enumerate() {
            let sc = albedo_score(rel, mesh_stem, mat_name);
            if sc < 0 {
                continue;
            }
            if best.is_none_or(|(bs, _)| sc > bs) {
                best = Some((sc, idx));
            }
        }
        let (_, idx) = best?;
        self.decode_idx(idx)
    }
}

fn parse_fbx_bytes_with_textures(bytes: &[u8], name: String, tex_lib: &TextureLibrary) -> Result<Mesh3D, String> {
    if bytes.len() >= 27 && &bytes[0..21] == b"Kaydara FBX Binary  \0" {
        parse_binary_fbx(bytes, name, tex_lib)
    } else {
        parse_ascii_fbx(&String::from_utf8_lossy(bytes), name, tex_lib)
    }
}

#[derive(Debug)]
enum FbxProp {
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    FloatArr(Vec<f64>),
    IntArr(Vec<i32>),
}

impl FbxProp {
    fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(v) => Some(*v),
            Self::Float(v) => Some(*v as i64),
            _ => None,
        }
    }
    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(v) => Some(*v),
            Self::Int(v) => Some(*v as f64),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct FbxNode {
    name: String,
    props: Vec<FbxProp>,
    children: Vec<FbxNode>,
}

impl FbxNode {
    fn child(&self, name: &str) -> Option<&FbxNode> {
        self.children.iter().find(|c| c.name == name)
    }
}

fn read_u32(b: &[u8], o: &mut usize) -> Result<u32, String> {
    if *o + 4 > b.len() { return Err("Truncated FBX u32.".into()); }
    let v = u32::from_le_bytes(b[*o..*o + 4].try_into().unwrap());
    *o += 4;
    Ok(v)
}

fn read_u64(b: &[u8], o: &mut usize) -> Result<u64, String> {
    if *o + 8 > b.len() { return Err("Truncated FBX u64.".into()); }
    let v = u64::from_le_bytes(b[*o..*o + 8].try_into().unwrap());
    *o += 8;
    Ok(v)
}

fn read_fbx_array(b: &[u8], o: &mut usize, elem_size: usize) -> Result<Vec<u8>, String> {
    let arr_len = read_u32(b, o)? as usize;
    let encoding = read_u32(b, o)?;
    let comp_len = read_u32(b, o)? as usize;
    if *o + comp_len > b.len() { return Err("Truncated FBX array.".into()); }
    let raw = &b[*o..*o + comp_len];
    *o += comp_len;
    let expected = arr_len.checked_mul(elem_size).ok_or("FBX array overflow.")?;
    if encoding == 0 {
        if raw.len() < expected { return Err("Short raw FBX array.".into()); }
        Ok(raw[..expected].to_vec())
    } else if encoding == 1 {
        let mut dec = ZlibDecoder::new(raw);
        let mut out = Vec::with_capacity(expected);
        dec.read_to_end(&mut out).map_err(|e| format!("FBX zlib decode failed: {e}"))?;
        if out.len() < expected { return Err("Short decompressed FBX array.".into()); }
        Ok(out)
    } else {
        Err(format!("Unsupported FBX array encoding {encoding}."))
    }
}

fn read_fbx_prop(b: &[u8], o: &mut usize) -> Result<FbxProp, String> {
    if *o >= b.len() { return Err("Truncated FBX property.".into()); }
    let tag = b[*o];
    *o += 1;
    match tag {
        b'Y' => {
            if *o + 2 > b.len() { return Err("Truncated FBX i16.".into()); }
            let v = i16::from_le_bytes(b[*o..*o + 2].try_into().unwrap()); *o += 2;
            Ok(FbxProp::Int(v as i64))
        }
        b'C' => {
            if *o + 1 > b.len() { return Err("Truncated FBX bool.".into()); }
            let v = b[*o]; *o += 1;
            Ok(FbxProp::Int(v as i64))
        }
        b'I' => Ok(FbxProp::Int(read_u32(b, o)? as i32 as i64)),
        b'L' => Ok(FbxProp::Int(read_u64(b, o)? as i64)),
        b'F' => Ok(FbxProp::Float(f32::from_bits(read_u32(b, o)?) as f64)),
        b'D' => Ok(FbxProp::Float(f64::from_bits(read_u64(b, o)?))),
        b'S' => {
            let len = read_u32(b, o)? as usize;
            if *o + len > b.len() { return Err("Truncated FBX string.".into()); }
            let s = String::from_utf8_lossy(&b[*o..*o + len]).into_owned();
            *o += len;
            Ok(FbxProp::Str(s))
        }
        b'R' => {
            let len = read_u32(b, o)? as usize;
            if *o + len > b.len() { return Err("Truncated FBX bytes.".into()); }
            let v = b[*o..*o + len].to_vec();
            *o += len;
            Ok(FbxProp::Bytes(v))
        }
        b'd' => {
            let raw = read_fbx_array(b, o, 8)?;
            let mut out = Vec::with_capacity(raw.len() / 8);
            for c in raw.chunks_exact(8) { out.push(f64::from_le_bytes(c.try_into().unwrap())); }
            Ok(FbxProp::FloatArr(out))
        }
        b'f' => {
            let raw = read_fbx_array(b, o, 4)?;
            let mut out = Vec::with_capacity(raw.len() / 4);
            for c in raw.chunks_exact(4) { out.push(f32::from_le_bytes(c.try_into().unwrap()) as f64); }
            Ok(FbxProp::FloatArr(out))
        }
        b'i' => {
            let raw = read_fbx_array(b, o, 4)?;
            let mut out = Vec::with_capacity(raw.len() / 4);
            for c in raw.chunks_exact(4) { out.push(i32::from_le_bytes(c.try_into().unwrap())); }
            Ok(FbxProp::IntArr(out))
        }
        b'l' => {
            let raw = read_fbx_array(b, o, 8)?;
            let mut out = Vec::with_capacity(raw.len() / 8);
            for c in raw.chunks_exact(8) { out.push(i64::from_le_bytes(c.try_into().unwrap()) as i32); }
            Ok(FbxProp::IntArr(out))
        }
        b'b' | b'c' => {
            let raw = read_fbx_array(b, o, 1)?;
            Ok(FbxProp::Bytes(raw))
        }
        other => Err(format!("Unknown FBX property type '{}'.", other as char)),
    }
}

fn read_fbx_node(b: &[u8], o: &mut usize, is64: bool) -> Result<Option<FbxNode>, String> {
    let sentinel_len = if is64 { 25 } else { 13 };
    if *o + sentinel_len > b.len() {
        return Ok(None);
    }
    let (end_off, num_props, _prop_list_len) = if is64 {
        (read_u64(b, o)? as usize, read_u64(b, o)? as usize, read_u64(b, o)? as usize)
    } else {
        (read_u32(b, o)? as usize, read_u32(b, o)? as usize, read_u32(b, o)? as usize)
    };
    let name_len = b[*o] as usize;
    *o += 1;
    if end_off == 0 && num_props == 0 && name_len == 0 {
        return Ok(None);
    }
    if *o + name_len > b.len() || end_off > b.len() {
        return Err("Corrupt FBX node header.".into());
    }
    let name = String::from_utf8_lossy(&b[*o..*o + name_len]).into_owned();
    *o += name_len;
    let mut props = Vec::with_capacity(num_props);
    for _ in 0..num_props {
        props.push(read_fbx_prop(b, o)?);
    }
    let mut children = Vec::new();
    while *o + sentinel_len <= end_off {
        if let Some(ch) = read_fbx_node(b, o, is64)? {
            children.push(ch);
        } else {
            break;
        }
    }
    *o = end_off;
    Ok(Some(FbxNode { name, props, children }))
}

fn is_diffuse_connection_prop(prop: &str) -> bool {
    let low = prop.to_ascii_lowercase();
    low.contains("diffuse")
        || low.contains("basecolor")
        || low.contains("base_color")
        || low.contains("albedo")
        || low == "color"
}

fn is_non_diffuse_connection_prop(prop: &str) -> bool {
    let low = prop.to_ascii_lowercase();
    !low.is_empty()
        && !is_diffuse_connection_prop(&low)
        && (low.contains("normal")
            || low.contains("bump")
            || low.contains("rough")
            || low.contains("metal")
            || low.contains("shininess")
            || low.contains("spec")
            || low.contains("reflect")
            || low.contains("emissive")
            || low.contains("ambient")
            || low.contains("opacity")
            || low.contains("transparent")
            || low.contains("displacement")
            || low.contains("height"))
}

fn parse_binary_fbx(bytes: &[u8], file_name: String, tex_lib: &TextureLibrary) -> Result<Mesh3D, String> {
    let version = u32::from_le_bytes(bytes[23..27].try_into().unwrap());
    let is64 = version >= 7500;
    let mut o = 27usize;
    let mut roots = Vec::new();
    while let Some(node) = read_fbx_node(bytes, &mut o, is64)? {
        roots.push(node);
    }

    // Read GlobalSettings (UpAxis, UnitScaleFactor)
    let mut up_axis = 1i64; // 1 = Y-up (Blender/Maya/Meshy default), 2 = Z-up
    let mut unit_scale = 1.0f64; // cm = 1.0
    if let Some(gs) = roots.iter().find(|n| n.name == "GlobalSettings") {
        if let Some(p70) = gs.child("Properties70") {
            for p in &p70.children {
                if p.props.first().and_then(|x| x.as_str()) == Some("UpAxis") {
                    if let Some(v) = p.props.get(4).and_then(|x| x.as_i64()) { up_axis = v; }
                } else if p.props.first().and_then(|x| x.as_str()) == Some("UnitScaleFactor") {
                    if let Some(v) = p.props.get(4).and_then(|x| x.as_f64()) { unit_scale = v; }
                }
            }
        }
    }

    // Collect Connections (child_id -> (parent_id, optional OP property name))
    let mut child_to_parents: HashMap<i64, Vec<(i64, String)>> = HashMap::new();
    let mut parent_to_children: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Some(conns) = roots.iter().find(|n| n.name == "Connections") {
        for c in &conns.children {
            if let (Some(ch), Some(par)) = (
                c.props.get(1).and_then(|p| p.as_i64()),
                c.props.get(2).and_then(|p| p.as_i64()),
            ) {
                let prop_name = c.props.get(3).and_then(|p| p.as_str()).unwrap_or("").to_string();
                child_to_parents.entry(ch).or_default().push((par, prop_name));
                parent_to_children.entry(par).or_default().push(ch);
            }
        }
    }

    let objects = roots.iter().find(|n| n.name == "Objects").ok_or("FBX missing Objects section.")?;

    // Extract embedded & external Videos, Texture nodes, Materials, and Models (TRS)
    let mut video_tex: HashMap<i64, (String, Arc<TextureData>)> = HashMap::new();
    let mut tex_node_tex: HashMap<i64, (String, Arc<TextureData>)> = HashMap::new();
    let mut mat_map: HashMap<i64, (String, [f32; 4], Option<(i32, Arc<TextureData>)>)> = HashMap::new();
    let mut model_trs: HashMap<i64, Mat4> = HashMap::new();

    for obj in &objects.children {
        let id = obj.props.first().and_then(|p| p.as_i64()).unwrap_or(0);
        match obj.name.as_str() {
            "Video" => {
                let rel_ref = obj.child("RelativeFilename").and_then(|c| c.props.first()).and_then(|p| p.as_str()).unwrap_or("");
                let file_ref = obj.child("Filename").or_else(|| obj.child("FileName")).and_then(|c| c.props.first()).and_then(|p| p.as_str()).unwrap_or("");
                let hint_name = if !rel_ref.is_empty() { rel_ref } else if !file_ref.is_empty() { file_ref } else {
                    obj.props.get(1).and_then(|p| p.as_str()).unwrap_or("")
                };
                if let Some(FbxProp::Bytes(raw)) = obj.child("Content").and_then(|c| c.props.first()) {
                    if let Ok(img) = image::load_from_memory(raw) {
                        let rgba = img.to_rgba8();
                        let tex = Arc::new(TextureData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() });
                        video_tex.insert(id, (hint_name.to_string(), tex));
                        continue;
                    }
                }
                if let Some(found) = tex_lib.resolve_ref(rel_ref).or_else(|| tex_lib.resolve_ref(file_ref)) {
                    video_tex.insert(id, found);
                }
            }
            "Texture" => {
                let rel_ref = obj.child("RelativeFilename").and_then(|c| c.props.first()).and_then(|p| p.as_str()).unwrap_or("");
                let file_ref = obj.child("FileName").or_else(|| obj.child("Filename")).and_then(|c| c.props.first()).and_then(|p| p.as_str()).unwrap_or("");
                if let Some(found) = tex_lib.resolve_ref(rel_ref).or_else(|| tex_lib.resolve_ref(file_ref)) {
                    tex_node_tex.insert(id, found);
                }
            }
            "Material" => {
                let raw_name = obj.props.get(1).and_then(|p| p.as_str()).unwrap_or("Material");
                let clean = raw_name.split('\0').next().unwrap_or("Material").to_string();
                let mut col = [0.80f32, 0.80, 0.82, 1.0];
                if let Some(p70) = obj.child("Properties70") {
                    for p in &p70.children {
                        if matches!(p.props.first().and_then(|x| x.as_str()), Some("DiffuseColor" | "Diffuse")) {
                            col[0] = p.props.get(4).and_then(|x| x.as_f64()).unwrap_or(0.80) as f32;
                            col[1] = p.props.get(5).and_then(|x| x.as_f64()).unwrap_or(0.80) as f32;
                            col[2] = p.props.get(6).and_then(|x| x.as_f64()).unwrap_or(0.82) as f32;
                        }
                    }
                }
                mat_map.insert(id, (clean, col, None));
            }
            "Model" => {
                let mut t = Vec3::ZERO;
                let mut r = Vec3::ZERO;
                let mut s = Vec3::ONE;
                if let Some(p70) = obj.child("Properties70") {
                    for p in &p70.children {
                        let k = p.props.first().and_then(|x| x.as_str()).unwrap_or("");
                        let v3 = || Vec3::new(
                            p.props.get(4).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                            p.props.get(5).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                            p.props.get(6).and_then(|x| x.as_f64()).unwrap_or(0.0) as f32,
                        );
                        match k {
                            "Lcl Translation" => t = v3(),
                            "Lcl Rotation" => r = v3(),
                            "Lcl Scaling" => s = v3(),
                            _ => {}
                        }
                    }
                }
                model_trs.insert(id, Mat4::from_trs(t, r, s));
            }
            _ => {}
        }
    }

    // Link Video -> Texture (fill any Texture node whose image lives in a Video node)
    for (&vid, vpair) in &video_tex {
        if let Some(parents) = child_to_parents.get(&vid) {
            for (tid, _) in parents {
                tex_node_tex.entry(*tid).or_insert_with(|| vpair.clone());
            }
        }
    }

    // Link Texture -> Material prioritizing DiffuseColor / BaseColor connections & NEVER picking Normal/Roughness/Metallic maps!
    for (&tid, (tname, tex_arc)) in &tex_node_tex {
        if let Some(parents) = child_to_parents.get(&tid) {
            for (mid, prop_name) in parents {
                if let Some(entry) = mat_map.get_mut(mid) {
                    if is_non_diffuse_connection_prop(prop_name) {
                        continue;
                    }
                    let mut prio = albedo_score(tname, &file_name, &entry.0);
                    if is_diffuse_connection_prop(prop_name) {
                        prio += 500;
                    }
                    if prio < 0 {
                        continue;
                    }
                    if entry.2.as_ref().is_none_or(|(best_p, _)| prio > *best_p) {
                        entry.2 = Some((prio, tex_arc.clone()));
                    }
                }
            }
        }
    }

    let mut positions = Vec::<Vec3>::new();
    let mut uvs = Vec::<Vec2>::new();
    let mut indices = Vec::<u32>::new();
    let mut tri_materials = Vec::<u32>::new();
    let mut materials = Vec::<MaterialData>::new();
    let mut mat_id_to_slot = HashMap::<i64, u32>::new();

    for obj in &objects.children {
        if obj.name != "Geometry" {
            continue;
        }
        let geom_id = obj.props.first().and_then(|p| p.as_i64()).unwrap_or(0);
        let Some(FbxProp::FloatArr(verts_raw)) = obj.child("Vertices").and_then(|c| c.props.first()) else {
            continue;
        };
        let Some(FbxProp::IntArr(poly_idx)) = obj.child("PolygonVertexIndex").and_then(|c| c.props.first()) else {
            continue;
        };
        if verts_raw.len() < 9 || poly_idx.is_empty() {
            continue;
        }

        // Resolve parent Model transform and ordered materials
        let parent_model = child_to_parents
            .get(&geom_id)
            .and_then(|ps| ps.iter().map(|(p, _)| *p).find(|p| model_trs.contains_key(p)));
        let world = parent_model.and_then(|m| model_trs.get(&m).copied()).unwrap_or(Mat4::IDENTITY);

        let mut local_mat_slots = Vec::<u32>::new();
        if let Some(mid) = parent_model {
            if let Some(chs) = parent_to_children.get(&mid) {
                for &cid in chs {
                    if let Some((mname, col, tex_opt)) = mat_map.get(&cid) {
                        let slot = *mat_id_to_slot.entry(cid).or_insert_with(|| {
                            let s = materials.len() as u32;
                            let tex = tex_opt
                                .as_ref()
                                .map(|(_, t)| t.clone())
                                .or_else(|| tex_lib.best_albedo_for(&file_name, mname));
                            // When a BaseColor texture is bound, use neutral white multiplier so shader doesn't darken/blacken PBR materials!
                            let base_color = if tex.is_some() { [1.0, 1.0, 1.0, 1.0] } else { *col };
                            materials.push(MaterialData { name: mname.clone(), base_color, texture: tex });
                            s
                        });
                        local_mat_slots.push(slot);
                    }
                }
            }
        }
        if local_mat_slots.is_empty() {
            if materials.is_empty() {
                let tex = tex_lib.best_albedo_for(&file_name, "Material_0");
                let base_color = if tex.is_some() { [1.0, 1.0, 1.0, 1.0] } else { [0.80, 0.80, 0.82, 1.0] };
                materials.push(MaterialData { name: "Material_0".into(), base_color, texture: tex });
            }
            local_mat_slots.push(0);
        }

        // Parse optional UV layer
        let uv_node = obj.child("LayerElementUV");
        let uv_mapping = uv_node
            .and_then(|n| n.child("MappingInformationType"))
            .and_then(|c| c.props.first())
            .and_then(|p| p.as_str())
            .unwrap_or("");
        let uv_vals: &[f64] = uv_node
            .and_then(|n| n.child("UV"))
            .and_then(|c| c.props.first())
            .and_then(|p| match p { FbxProp::FloatArr(a) => Some(a.as_slice()), _ => None })
            .unwrap_or(&[]);
        let uv_indices: &[i32] = uv_node
            .and_then(|n| n.child("UVIndex"))
            .and_then(|c| c.props.first())
            .and_then(|p| match p { FbxProp::IntArr(a) => Some(a.as_slice()), _ => None })
            .unwrap_or(&[]);

        // Parse optional per-polygon material layer
        let mat_node = obj.child("LayerElementMaterial");
        let mat_mapping = mat_node
            .and_then(|n| n.child("MappingInformationType"))
            .and_then(|c| c.props.first())
            .and_then(|p| p.as_str())
            .unwrap_or("AllSame");
        let mat_indices: &[i32] = mat_node
            .and_then(|n| n.child("Materials"))
            .and_then(|c| c.props.first())
            .and_then(|p| match p { FbxProp::IntArr(a) => Some(a.as_slice()), _ => None })
            .unwrap_or(&[]);

        let get_uv = |pv_i: usize, ctrl_i: usize| -> Vec2 {
            let raw_i = if uv_mapping == "ByVertice" || uv_mapping == "ByVertex" {
                if !uv_indices.is_empty() { uv_indices.get(ctrl_i).copied().unwrap_or(0) } else { ctrl_i as i32 }
            } else if !uv_indices.is_empty() {
                uv_indices.get(pv_i).copied().unwrap_or(0)
            } else {
                pv_i as i32
            };
            if raw_i >= 0 && ((raw_i as usize) * 2 + 1) < uv_vals.len() {
                let u = uv_vals[(raw_i as usize) * 2] as f32;
                let v = 1.0 - uv_vals[(raw_i as usize) * 2 + 1] as f32;
                Vec2::new(u, v)
            } else {
                Vec2::ZERO
            }
        };

        // Split by polygon vertex (so UV seams are preserved cleanly!) and fan-triangulate quads/n-gons
        let mut poly_verts = Vec::<(usize, usize)>::with_capacity(8); // (ctrl_idx, pv_idx)
        let mut poly_num = 0usize;
        let mut unique_map = HashMap::<(usize, i32, i32), u32>::new();

        for (pv_i, &raw_vi) in poly_idx.iter().enumerate() {
            let end = raw_vi < 0;
            let ctrl_i = if end { (!raw_vi) as usize } else { raw_vi as usize };
            poly_verts.push((ctrl_i, pv_i));
            if end {
                if poly_verts.len() >= 3 {
                    let local_mi = if mat_mapping == "ByPolygon" {
                        mat_indices.get(poly_num).copied().unwrap_or(0).max(0) as usize
                    } else {
                        mat_indices.first().copied().unwrap_or(0).max(0) as usize
                    };
                    let slot = local_mat_slots.get(local_mi).copied().unwrap_or(local_mat_slots[0]);
                    let mut emit = |ci: usize, pvi: usize| -> Option<u32> {
                        if ci * 3 + 2 >= verts_raw.len() { return None; }
                        let uv = get_uv(pvi, ci);
                        let key = (ci, (uv.x * 10000.0) as i32, (uv.y * 10000.0) as i32);
                        let id = *unique_map.entry(key).or_insert_with(|| {
                            let idx = positions.len() as u32;
                            let p = Vec3::new(
                                verts_raw[ci * 3] as f32,
                                verts_raw[ci * 3 + 1] as f32,
                                verts_raw[ci * 3 + 2] as f32,
                            );
                            positions.push(world.transform_point(p));
                            uvs.push(uv);
                            idx
                        });
                        Some(id)
                    };
                    if let Some(v0) = emit(poly_verts[0].0, poly_verts[0].1) {
                        for k in 1..(poly_verts.len() - 1) {
                            if let (Some(v1), Some(v2)) = (
                                emit(poly_verts[k].0, poly_verts[k].1),
                                emit(poly_verts[k + 1].0, poly_verts[k + 1].1),
                            ) {
                                indices.push(v0);
                                indices.push(v1);
                                indices.push(v2);
                                tri_materials.push(slot);
                            }
                        }
                    }
                }
                poly_verts.clear();
                poly_num += 1;
            }
        }
    }

    if positions.is_empty() || indices.is_empty() {
        return Err("No triangle geometry found in FBX.".into());
    }

    // Normalize FBX coordinate space -> Dragonwilds Z-up cm
    let scale = (unit_scale as f32).clamp(0.01, 100.0);
    if up_axis == 1 {
        for p in &mut positions {
            let (x, y, z) = (p.x * scale, p.y * scale, p.z * scale);
            *p = Vec3::new(-x, z, y);
        }
    } else if (scale - 1.0).abs() > 1e-4 {
        for p in &mut positions {
            *p = *p * scale;
        }
    }

    let normals = compute_smooth_normals(&positions, &indices, None);
    Ok(Mesh3D::new(file_name, positions, normals, uvs, indices, tri_materials, materials, Vec::new()))
}

fn parse_ascii_fbx(text: &str, file_name: String, tex_lib: &TextureLibrary) -> Result<Mesh3D, String> {
    let extract_nums = |marker: &str| -> Vec<f64> {
        let Some(pos) = text.find(marker) else { return Vec::new(); };
        let rest = &text[pos + marker.len()..];
        let Some(a) = rest.find("a:") else { return Vec::new(); };
        let body = &rest[a + 2..];
        let end = body.find('}').unwrap_or(body.len());
        body[..end]
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter_map(|t| t.parse::<f64>().ok())
            .collect()
    };
    let verts_raw = extract_nums("Vertices:");
    let poly_raw: Vec<i32> = extract_nums("PolygonVertexIndex:").into_iter().map(|v| v as i32).collect();
    if verts_raw.len() < 9 || poly_raw.is_empty() {
        return Err("No readable mesh geometry found in ASCII FBX.".into());
    }
    let uv_vals = extract_nums("UV:");
    let uv_indices: Vec<i32> = extract_nums("UVIndex:").into_iter().map(|v| v as i32).collect();

    let raw_pts: Vec<Vec3> = verts_raw
        .chunks_exact(3)
        .map(|c| Vec3::new(-c[0] as f32, c[2] as f32, c[1] as f32))
        .collect();

    let get_uv = |pv_i: usize, ctrl_i: usize| -> Vec2 {
        let raw_i = if !uv_indices.is_empty() {
            uv_indices.get(pv_i).copied().unwrap_or(0)
        } else if (ctrl_i * 2 + 1) < uv_vals.len() {
            ctrl_i as i32
        } else {
            -1
        };
        if raw_i >= 0 && ((raw_i as usize) * 2 + 1) < uv_vals.len() {
            Vec2::new(uv_vals[(raw_i as usize) * 2] as f32, 1.0 - uv_vals[(raw_i as usize) * 2 + 1] as f32)
        } else {
            Vec2::ZERO
        }
    };

    let mut positions = Vec::new();
    let mut uvs = Vec::new();
    let mut indices = Vec::new();
    let mut unique_map = HashMap::<(usize, i32, i32), u32>::new();
    let mut poly = Vec::<(usize, usize)>::new();

    for (pv_i, raw) in poly_raw.into_iter().enumerate() {
        let end = raw < 0;
        let vi = if end { (!raw) as usize } else { raw as usize };
        poly.push((vi, pv_i));
        if end {
            if poly.len() >= 3 {
                let mut emit = |ci: usize, pvi: usize| -> Option<u32> {
                    if ci >= raw_pts.len() { return None; }
                    let uv = get_uv(pvi, ci);
                    let key = (ci, (uv.x * 10000.0) as i32, (uv.y * 10000.0) as i32);
                    let id = *unique_map.entry(key).or_insert_with(|| {
                        let idx = positions.len() as u32;
                        positions.push(raw_pts[ci]);
                        uvs.push(uv);
                        idx
                    });
                    Some(id)
                };
                if let Some(v0) = emit(poly[0].0, poly[0].1) {
                    for k in 1..(poly.len() - 1) {
                        if let (Some(v1), Some(v2)) = (emit(poly[k].0, poly[k].1), emit(poly[k + 1].0, poly[k + 1].1)) {
                            indices.push(v0);
                            indices.push(v1);
                            indices.push(v2);
                        }
                    }
                }
            }
            poly.clear();
        }
    }
    let normals = compute_smooth_normals(&positions, &indices, None);
    let tri_materials = vec![0; indices.len() / 3];
    let tex = tex_lib.best_albedo_for(&file_name, "Material_0");
    let materials = if tex.is_some() {
        vec![MaterialData { name: "Material_0".into(), base_color: [1.0, 1.0, 1.0, 1.0], texture: tex }]
    } else {
        Vec::new()
    };
    Ok(Mesh3D::new(file_name, positions, normals, uvs, indices, tri_materials, materials, Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;
    use crate::mesh::ArmorWorkspace;
    use std::io::Write;

    #[test]
    fn ascii_fbx_quad_triangulation_and_plane_cut() {
        let sample = r#"
        Geometry: 1, "Geometry::Cuirass", "Mesh" {
            Vertices: *12 { a: -10,100,0, 10,100,0, 10,130,0, -10,130,0 }
            PolygonVertexIndex: *4 { a: 0,1,2,-4 }
        }
        "#;
        let mesh = parse_ascii_fbx(sample, "Cuirass".into(), &TextureLibrary::default()).unwrap();
        assert_eq!(mesh.base_pos.len(), 4);
        assert_eq!(mesh.active_tri_count(), 2);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);
        let cut = ws.plane_cut(2, 115.0, true, false);
        assert!(cut >= 1);
        ws.restore_cut_faces();
        assert_eq!(ws.mesh.active_tri_count(), 2);
    }

    #[test]
    fn meshy_fbx_zip_with_pbr_sidecar_textures_binds_albedo_not_normal() {
        let make_png = |r: u8, g: u8, b: u8| -> Vec<u8> {
            let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([r, g, b, 255]));
            let mut cursor = std::io::Cursor::new(Vec::new());
            img.write_to(&mut cursor, image::ImageFormat::Png).unwrap();
            cursor.into_inner()
        };
        let fbx = r#"
        Geometry: 1, "Geometry::MeshyArmor", "Mesh" {
            Vertices: *12 { a: -10,100,0, 10,100,0, 10,130,0, -10,130,0 }
            PolygonVertexIndex: *4 { a: 0,1,2,-4 }
            UV: *8 { a: 0,0, 1,0, 1,1, 0,1 }
            UVIndex: *4 { a: 0,1,2,3 }
        }
        "#;

        let tmp = std::env::temp_dir().join(format!("jbm_test_meshy_fbx_{}.zip", std::process::id()));
        {
            let f = fs::File::create(&tmp).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("Meshy_AI_Ranger.fbx", opts).unwrap();
            zw.write_all(fbx.as_bytes()).unwrap();
            // Intentionally put Normal, Roughness, and Metallic BEFORE BaseColor!
            zw.start_file("textures/Meshy_AI_Ranger_normal.png", opts).unwrap();
            zw.write_all(&make_png(128, 128, 255)).unwrap();
            zw.start_file("textures/Meshy_AI_Ranger_roughness.png", opts).unwrap();
            zw.write_all(&make_png(90, 90, 90)).unwrap();
            zw.start_file("textures/Meshy_AI_Ranger_metallic.png", opts).unwrap();
            zw.write_all(&make_png(10, 10, 10)).unwrap();
            zw.start_file("textures/Meshy_AI_Ranger_basecolor.png", opts).unwrap();
            zw.write_all(&make_png(30, 190, 75)).unwrap();
            zw.finish().unwrap();
        }

        assert!(is_3d_asset_zip(&tmp), "Meshy FBX+textures ZIP must be recognized as 3D asset ZIP!");
        let meshes = load_3d_asset_zip(&tmp).expect("load_3d_asset_zip should succeed");
        let _ = fs::remove_file(&tmp);

        assert_eq!(meshes.len(), 1);
        let m = &meshes[0];
        assert_eq!(m.name, "Meshy_AI_Ranger");
        assert_eq!(m.active_tri_count(), 2);
        assert!(m.uvs.iter().any(|u| u.x > 0.5), "ASCII FBX UVs should be parsed!");
        assert_eq!(m.materials.len(), 1);
        assert_eq!(m.materials[0].base_color, [1.0, 1.0, 1.0, 1.0]);
        let tex = m.materials[0].texture.as_ref().expect("BaseColor texture should be auto-bound");
        assert_eq!(tex.rgba[0], 30, "Expected emerald BaseColor R=30, not Normal/Roughness!");
        assert_eq!(tex.rgba[1], 190, "Expected emerald BaseColor G=190!");
        assert_eq!(tex.rgba[2], 75, "Expected emerald BaseColor B=75!");
    }

    #[test]
    fn dragonwilds_mod_zip_with_utoc_is_not_3d_asset_zip() {
        let tmp = std::env::temp_dir().join(format!("jbm_test_mod_utoc_{}.zip", std::process::id()));
        {
            let f = fs::File::create(&tmp).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("Content/Paks/MyMod_P.utoc", opts).unwrap();
            zw.write_all(b"utoc").unwrap();
            zw.start_file("preview/sample.fbx", opts).unwrap();
            zw.write_all(b"fbx").unwrap();
            zw.finish().unwrap();
        }
        assert!(!is_3d_asset_zip(&tmp), "Dragonwilds Mod ZIP with .utoc must stay routed to Mod Converter!");
        let _ = fs::remove_file(&tmp);
    }
}
