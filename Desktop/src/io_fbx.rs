use crate::math::{Mat4, Vec2, Vec3};
use crate::mesh::{MaterialData, Mesh3D, TextureData, compute_smooth_normals};
use flate2::read::ZlibDecoder;
use std::collections::HashMap;
use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

/// Pure-Rust Binary FBX (v7.1–7.7, 32-bit and 64-bit headers, zlib-compressed arrays) + ASCII FBX
/// importer that extracts meshes, fan-triangulates quads/n-gons, reads UVs, materials, local TRS,
/// and embedded textures into Dragonwilds Z-up cm coordinates.
pub fn load_fbx(path: &Path) -> Result<Mesh3D, String> {
    let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CustomFbx")
        .to_string();
    if bytes.len() >= 27 && &bytes[0..21] == b"Kaydara FBX Binary  \0" {
        parse_binary_fbx(&bytes, name)
    } else {
        parse_ascii_fbx(&String::from_utf8_lossy(&bytes), name)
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
        match self { Self::Str(s) => Some(s), _ => None }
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

fn parse_binary_fbx(bytes: &[u8], file_name: String) -> Result<Mesh3D, String> {
    let version = u32::from_le_bytes(bytes[23..27].try_into().unwrap());
    let is64 = version >= 7500;
    let mut o = 27usize;
    let mut roots = Vec::new();
    while let Some(node) = read_fbx_node(bytes, &mut o, is64)? {
        roots.push(node);
    }

    // Read GlobalSettings (UpAxis, UnitScaleFactor)
    let mut up_axis = 1i64; // 1 = Y-up (Blender/Maya default), 2 = Z-up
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

    // Collect Connections (child_id -> parent_id)
    let mut child_to_parents: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut parent_to_children: HashMap<i64, Vec<i64>> = HashMap::new();
    if let Some(conns) = roots.iter().find(|n| n.name == "Connections") {
        for c in &conns.children {
            if let (Some(ch), Some(par)) = (
                c.props.get(1).and_then(|p| p.as_i64()),
                c.props.get(2).and_then(|p| p.as_i64()),
            ) {
                child_to_parents.entry(ch).or_default().push(par);
                parent_to_children.entry(par).or_default().push(ch);
            }
        }
    }

    let objects = roots.iter().find(|n| n.name == "Objects").ok_or("FBX missing Objects section.")?;

    // Extract embedded Videos (textures), Materials, Models (TRS), and Geometries
    let mut video_tex: HashMap<i64, Arc<TextureData>> = HashMap::new();
    let mut tex_to_video: HashMap<i64, i64> = HashMap::new();
    let mut mat_map: HashMap<i64, (String, [f32; 4], Option<Arc<TextureData>>)> = HashMap::new();
    let mut model_trs: HashMap<i64, Mat4> = HashMap::new();

    for obj in &objects.children {
        let id = obj.props.first().and_then(|p| p.as_i64()).unwrap_or(0);
        match obj.name.as_str() {
            "Video" => {
                if let Some(content) = obj.child("Content").and_then(|c| c.props.first()) {
                    if let FbxProp::Bytes(raw) = content {
                        if let Ok(img) = image::load_from_memory(raw) {
                            let rgba = img.to_rgba8();
                            video_tex.insert(id, Arc::new(TextureData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }));
                        }
                    }
                }
            }
            "Material" => {
                let raw_name = obj.props.get(1).and_then(|p| p.as_str()).unwrap_or("Material");
                let clean = raw_name.split('\0').next().unwrap_or("Material").to_string();
                let mut col = [0.75f32, 0.78, 0.82, 1.0];
                if let Some(p70) = obj.child("Properties70") {
                    for p in &p70.children {
                        if matches!(p.props.first().and_then(|x| x.as_str()), Some("DiffuseColor" | "Diffuse")) {
                            col[0] = p.props.get(4).and_then(|x| x.as_f64()).unwrap_or(0.75) as f32;
                            col[1] = p.props.get(5).and_then(|x| x.as_f64()).unwrap_or(0.78) as f32;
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
    // Link Video -> Texture -> Material
    for (&vid, _) in &video_tex {
        if let Some(parents) = child_to_parents.get(&vid) {
            for &tid in parents {
                tex_to_video.insert(tid, vid);
            }
        }
    }
    for (&tid, &vid) in &tex_to_video {
        if let Some(parents) = child_to_parents.get(&tid) {
            for &mid in parents {
                if let Some(entry) = mat_map.get_mut(&mid) {
                    if entry.2.is_none() {
                        entry.2 = video_tex.get(&vid).cloned();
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
            .and_then(|ps| ps.iter().copied().find(|p| model_trs.contains_key(p)));
        let world = parent_model.and_then(|m| model_trs.get(&m).copied()).unwrap_or(Mat4::IDENTITY);

        let mut local_mat_slots = Vec::<u32>::new();
        if let Some(mid) = parent_model {
            if let Some(chs) = parent_to_children.get(&mid) {
                for &cid in chs {
                    if let Some((mname, col, tex)) = mat_map.get(&cid) {
                        let slot = *mat_id_to_slot.entry(cid).or_insert_with(|| {
                            let s = materials.len() as u32;
                            materials.push(MaterialData { name: mname.clone(), base_color: *col, texture: tex.clone() });
                            s
                        });
                        local_mat_slots.push(slot);
                    }
                }
            }
        }
        if local_mat_slots.is_empty() {
            if materials.is_empty() {
                materials.push(MaterialData { name: "Material_0".into(), base_color: [0.75, 0.78, 0.82, 1.0], texture: None });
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

fn parse_ascii_fbx(text: &str, file_name: String) -> Result<Mesh3D, String> {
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
    let positions: Vec<Vec3> = verts_raw
        .chunks_exact(3)
        .map(|c| Vec3::new(-c[0] as f32, c[2] as f32, c[1] as f32))
        .collect();
    let mut indices = Vec::new();
    let mut poly = Vec::new();
    for raw in poly_raw {
        let end = raw < 0;
        let vi = if end { (!raw) as u32 } else { raw as u32 };
        poly.push(vi);
        if end {
            if poly.len() >= 3 {
                for k in 1..(poly.len() - 1) {
                    if (poly[0] as usize) < positions.len()
                        && (poly[k] as usize) < positions.len()
                        && (poly[k + 1] as usize) < positions.len()
                    {
                        indices.push(poly[0]);
                        indices.push(poly[k]);
                        indices.push(poly[k + 1]);
                    }
                }
            }
            poly.clear();
        }
    }
    let uvs = vec![Vec2::ZERO; positions.len()];
    let normals = compute_smooth_normals(&positions, &indices, None);
    let tri_materials = vec![0; indices.len() / 3];
    Ok(Mesh3D::new(file_name, positions, normals, uvs, indices, tri_materials, Vec::new(), Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;
    use crate::mesh::ArmorWorkspace;

    #[test]
    fn ascii_fbx_quad_triangulation_and_plane_cut() {
        let sample = r#"
        Geometry: 1, "Geometry::Cuirass", "Mesh" {
            Vertices: *12 { a: -10,100,0, 10,100,0, 10,130,0, -10,130,0 }
            PolygonVertexIndex: *4 { a: 0,1,2,-4 }
        }
        "#;
        let mesh = parse_ascii_fbx(sample, "Cuirass".into()).unwrap();
        assert_eq!(mesh.base_pos.len(), 4);
        assert_eq!(mesh.active_tri_count(), 2);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);
        let cut = ws.plane_cut(2, 115.0, true, false);
        assert!(cut >= 1);
        ws.restore_cut_faces();
        assert_eq!(ws.mesh.active_tri_count(), 2);
    }
}
