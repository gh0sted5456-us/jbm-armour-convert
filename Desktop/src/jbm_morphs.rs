use crate::bvh::Bvh;
use crate::math::Vec3;
use crate::mesh::{Mesh3D, SparseMorph};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read;
use std::path::Path;

/// Dynamically parsed JBM reference morph pack (`Female.npz` or `Male.npz`).
/// Reads the morph count and name stride from the NumPy header so JBM can add or update
/// morphs independently on GitHub without recompiling the studio!
#[derive(Clone, Debug)]
pub struct JbmMorphPack {
    pub points: Vec<Vec3>,
    pub indices: Vec<u32>,
    pub morphs: Vec<(String, Vec<Vec3>)>,
}

fn parse_npy_header(bytes: &[u8]) -> Result<(String, usize), String> {
    if bytes.len() < 10 || &bytes[0..6] != b"\x93NUMPY" {
        return Err("Invalid NPY header.".into());
    }
    let major = bytes[6];
    let (hdr_len, start) = if major == 1 {
        (u16::from_le_bytes(bytes[8..10].try_into().unwrap()) as usize, 10)
    } else {
        if bytes.len() < 12 { return Err("Truncated NPY v2 header.".into()); }
        (u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize, 12)
    };
    if start + hdr_len > bytes.len() {
        return Err("NPY header exceeds file size.".into());
    }
    let hdr = String::from_utf8_lossy(&bytes[start..start + hdr_len]).into_owned();
    Ok((hdr, start + hdr_len))
}

fn parse_npy_shape(hdr: &str) -> Vec<usize> {
    let Some(pos) = hdr.find("'shape'") else { return Vec::new(); };
    let rest = &hdr[pos..];
    let Some(l) = rest.find('(') else { return Vec::new(); };
    let Some(r) = rest[l..].find(')') else { return Vec::new(); };
    rest[l + 1..l + r]
        .split(',')
        .filter_map(|s| s.trim().parse::<usize>().ok())
        .collect()
}

fn parse_npy_u_stride(hdr: &str) -> usize {
    // e.g. '<U24' -> 24 UTF-32 code units = 96 bytes
    if let Some(pos) = hdr.find("<U").or_else(|| hdr.find("|U")) {
        let digits: String = hdr[pos + 2..].chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(chars) = digits.parse::<usize>() {
            return chars * 4;
        }
    }
    96
}

pub fn load_npz_pack(path: &Path) -> Result<JbmMorphPack, String> {
    let f = fs::File::open(path).map_err(|e| format!("Open {}: {e}", path.display()))?;
    let mut zip = zip::ZipArchive::new(f).map_err(|e| format!("Invalid NPZ archive: {e}"))?;
    let mut read_entry = |name: &str| -> Result<Vec<u8>, String> {
        let mut e = zip.by_name(name).map_err(|_| format!("Missing {name} in NPZ"))?;
        let mut buf = Vec::new();
        e.read_to_end(&mut buf).map_err(|err| format!("Read {name}: {err}"))?;
        Ok(buf)
    };

    let p_raw = read_entry("P.npy")?;
    let (p_hdr, p_off) = parse_npy_header(&p_raw)?;
    let p_shape = parse_npy_shape(&p_hdr);
    let n_pts = p_shape.first().copied().unwrap_or(0);
    if n_pts == 0 || p_off + n_pts * 12 > p_raw.len() {
        return Err("Invalid P.npy shape.".into());
    }
    let mut points = Vec::with_capacity(n_pts);
    for i in 0..n_pts {
        let o = p_off + i * 12;
        points.push(Vec3::new(
            f32::from_le_bytes(p_raw[o..o + 4].try_into().unwrap()),
            f32::from_le_bytes(p_raw[o + 4..o + 8].try_into().unwrap()),
            f32::from_le_bytes(p_raw[o + 8..o + 12].try_into().unwrap()),
        ));
    }

    let t_raw = read_entry("T.npy")?;
    let (t_hdr, t_off) = parse_npy_header(&t_raw)?;
    let t_shape = parse_npy_shape(&t_hdr);
    let n_tris = t_shape.first().copied().unwrap_or(0);
    if n_tris == 0 || t_off + n_tris * 12 > t_raw.len() {
        return Err("Invalid T.npy shape.".into());
    }
    let mut indices = Vec::with_capacity(n_tris * 3);
    for i in 0..(n_tris * 3) {
        let o = t_off + i * 4;
        indices.push(u32::from_le_bytes(t_raw[o..o + 4].try_into().unwrap()));
    }

    let n_raw = read_entry("names.npy")?;
    let (n_hdr, n_off) = parse_npy_header(&n_raw)?;
    let n_shape = parse_npy_shape(&n_hdr);
    let count = n_shape.first().copied().unwrap_or(0);
    let stride = parse_npy_u_stride(&n_hdr);
    if count == 0 || n_off + count * stride > n_raw.len() {
        return Err("Invalid names.npy shape.".into());
    }
    let mut names = Vec::with_capacity(count);
    for i in 0..count {
        let o = n_off + i * stride;
        let mut s = String::new();
        for c in n_raw[o..o + stride].chunks_exact(4) {
            let u = u32::from_le_bytes(c.try_into().unwrap());
            if u == 0 { break; }
            if let Some(ch) = char::from_u32(u) { s.push(ch); }
        }
        names.push(s);
    }

    let d_raw = read_entry("D.npy")?;
    let (_d_hdr, d_off) = parse_npy_header(&d_raw)?;
    if d_off + count * n_pts * 12 > d_raw.len() {
        return Err("Invalid D.npy length.".into());
    }
    let mut morphs = Vec::with_capacity(count);
    for m in 0..count {
        let mut field = Vec::with_capacity(n_pts);
        let base = d_off + m * n_pts * 12;
        for i in 0..n_pts {
            let o = base + i * 12;
            field.push(Vec3::new(
                f32::from_le_bytes(d_raw[o..o + 4].try_into().unwrap()),
                f32::from_le_bytes(d_raw[o + 4..o + 8].try_into().unwrap()),
                f32::from_le_bytes(d_raw[o + 8..o + 12].try_into().unwrap()),
            ));
        }
        morphs.push((names[m].clone(), field));
    }

    Ok(JbmMorphPack { points, indices, morphs })
}

/// Re-projects a freshly pulled GitHub JBM morph pack (`Female.npz`/`Male.npz`) directly onto
/// a cached body mesh in parallel via Rayon, preserving `JBM_F_StandardShape`!
pub fn apply_npz_to_body_mesh(body: &mut Mesh3D, pack: &JbmMorphPack) -> Vec<String> {
    let std_shape = body
        .morph_index
        .get("JBM_F_StandardShape")
        .map(|&i| body.morphs[i].clone());

    let mut fitted = body.base_pos.clone();
    if let Some(ref std_m) = std_shape {
        for (&vi, &d) in std_m.indices.iter().zip(std_m.deltas.iter()) {
            fitted[vi as usize] += Vec3::from_array(d);
        }
    }

    let ref_bvh = Bvh::build(&pack.points, &pack.indices, None);
    let hits: Vec<(usize, [f32; 3])> = fitted
        .par_iter()
        .map(|&p| {
            ref_bvh
                .nearest_surface(&pack.points, &pack.indices, p)
                .map(|h| (h.tri_idx, h.bary))
                .unwrap_or((0, [1.0, 0.0, 0.0]))
        })
        .collect();

    let mut new_morphs: Vec<SparseMorph> = pack
        .morphs
        .par_iter()
        .filter_map(|(name, field)| {
            let mut idx = Vec::new();
            let mut del = Vec::new();
            for (vi, &(ti, bary)) in hits.iter().enumerate() {
                let ia = pack.indices[ti * 3] as usize;
                let ib = pack.indices[ti * 3 + 1] as usize;
                let ic = pack.indices[ti * 3 + 2] as usize;
                let d = field[ia] * bary[0] + field[ib] * bary[1] + field[ic] * bary[2];
                if d.len_sq() > 1e-6 {
                    idx.push(vi as u32);
                    del.push(d.to_array());
                }
            }
            if idx.is_empty() { None } else { Some(SparseMorph { name: name.clone(), indices: idx, deltas: del }) }
        })
        .collect();

    if let Some(std_m) = std_shape {
        new_morphs.insert(0, std_m);
    }
    let names: Vec<String> = new_morphs.iter().map(|m| m.name.clone()).collect();
    body.morph_index = new_morphs.iter().enumerate().map(|(i, m)| (m.name.clone(), i)).collect();
    body.morphs = new_morphs;
    names
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VanillaArmorEntry {
    pub path: String,
    pub sex: String,
    pub slot: String,
    pub skeleton: String,
    pub bones: usize,
    pub morphs: usize,
}

/// Loads the packaged vanilla Dragonwilds armor morph catalog from AppData (`vanilla-armor-morphs.json`
/// or `armour-index.json`), so users can browse all vanilla armor JBM morph profiles offline or after GitHub sync.
pub fn load_vanilla_armor_catalog(jbm_dir: &Path, project_root: &Path) -> Vec<VanillaArmorEntry> {
    let candidates = [
        jbm_dir.join("vanilla-armor-morphs.json"),
        jbm_dir.join("armour-index.json"),
        project_root.join(".work/portable/armour-index.json"),
        project_root.join("private/armour-index.json"),
    ];
    for p in candidates {
        if let Ok(bytes) = fs::read(&p) {
            if let Ok(doc) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                let arr = doc
                    .as_array()
                    .or_else(|| doc.get("armors").and_then(|v| v.as_array()))
                    .or_else(|| doc.get("meshes").and_then(|v| v.as_array()));
                if let Some(items) = arr {
                    let mut out = Vec::with_capacity(items.len());
                    for it in items {
                        let path = it["path"].as_str().unwrap_or("").to_string();
                        if path.is_empty() { continue; }
                        let fname = path.rsplit('/').next().unwrap_or(&path);
                        let sex = it["sex"].as_str().map(String::from).unwrap_or_else(|| {
                            if fname.contains("_M_") { "M".into() } else { "F".into() }
                        });
                        let slot = it["slot"].as_str().map(String::from).unwrap_or_else(|| {
                            let low = fname.to_ascii_lowercase();
                            if low.contains("head") || low.contains("helm") || low.contains("hood") { "Head".into() }
                            else if low.contains("legs") || low.contains("lower") || low.contains("skirt") { "Legs".into() }
                            else { "Torso".into() }
                        });
                        let skeleton = it["skeleton"]
                            .as_str()
                            .or_else(|| it["rig"].as_str())
                            .unwrap_or("")
                            .to_string();
                        let bones = it["joints"]
                            .as_array()
                            .or_else(|| it["bones"].as_array())
                            .map(|a| a.len())
                            .or_else(|| it["bones"].as_u64().map(|n| n as usize))
                            .unwrap_or(0);
                        let morphs = it["morphs"]
                            .as_u64()
                            .map(|n| n as usize)
                            .or_else(|| it["morphs"].as_array().map(|a| a.len()))
                            .unwrap_or(0);
                        out.push(VanillaArmorEntry { path, sex, slot, skeleton, bones, morphs });
                    }
                    if !out.is_empty() {
                        out.sort_by(|a, b| a.path.cmp(&b.path));
                        return out;
                    }
                }
            }
        }
    }
    Vec::new()
}
