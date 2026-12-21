use crate::math::{Mat4, Vec2, Vec3};
use crate::mesh::{ArmorWorkspace, MaterialData, Mesh3D, TextureData, apply_layer_to_positions, compute_smooth_normals};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;

/// Load a `.glb` (glTF 2.0 binary) or `.gltf` file into a single merged Dragonwilds Z-up cm `Mesh3D`.
pub fn load_glb_or_gltf(path: &Path) -> Result<Mesh3D, String> {
    let mut parts = load_glb_internal(path, false)?;
    parts.pop().ok_or_else(|| "No triangle geometry found in GLB/glTF.".into())
}

/// Load a `.glb`/`.gltf` file, automatically keeping multi-node armor sets (2..=16 named mesh nodes
/// such as Helmet / Chest / Legs / Pauldrons) as separate selectable components sharing one exact scale!
pub fn load_glb_or_gltf_parts(path: &Path) -> Result<Vec<Mesh3D>, String> {
    load_glb_internal(path, true)
}

fn load_glb_internal(path: &Path, split_nodes: bool) -> Result<Vec<Mesh3D>, String> {
    let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let (doc, bin_chunk): (Value, Vec<u8>) = if bytes.len() >= 12 && &bytes[0..4] == b"glTF" {
        let ver = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if ver != 2 {
            return Err(format!("Unsupported GLB version {ver} (expected glTF 2.0)."));
        }
        let mut off = 12usize;
        let mut json_bytes: Option<&[u8]> = None;
        let mut bin_bytes: Vec<u8> = Vec::new();
        while off + 8 <= bytes.len() {
            let chunk_len = u32::from_le_bytes(bytes[off..off + 4].try_into().unwrap()) as usize;
            let chunk_type = &bytes[off + 4..off + 8];
            off += 8;
            if off + chunk_len > bytes.len() {
                return Err("Truncated GLB chunk.".into());
            }
            if chunk_type == b"JSON" {
                json_bytes = Some(&bytes[off..off + chunk_len]);
            } else if chunk_type == b"BIN\0" {
                bin_bytes = bytes[off..off + chunk_len].to_vec();
            }
            off += chunk_len;
        }
        let jb = json_bytes.ok_or("GLB missing JSON chunk.")?;
        let doc: Value = serde_json::from_slice(jb).map_err(|e| format!("Invalid GLB JSON: {e}"))?;
        (doc, bin_bytes)
    } else {
        let doc: Value = serde_json::from_slice(&bytes).map_err(|e| format!("Invalid glTF JSON: {e}"))?;
        (doc, Vec::new())
    };

    // Load buffers
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let mut buffers: Vec<Vec<u8>> = Vec::new();
    if let Some(arr) = doc.get("buffers").and_then(|v| v.as_array()) {
        for (i, b) in arr.iter().enumerate() {
            if let Some(uri) = b.get("uri").and_then(|v| v.as_str()) {
                if let Some(b64) = uri.strip_prefix("data:").and_then(|s| s.split_once(",")).map(|x| x.1) {
                    buffers.push(decode_b64(b64)?);
                } else {
                    buffers.push(fs::read(base_dir.join(uri)).map_err(|e| format!("Missing glTF buffer {uri}: {e}"))?);
                }
            } else if i == 0 && !bin_chunk.is_empty() {
                buffers.push(bin_chunk.clone());
            } else {
                buffers.push(Vec::new());
            }
        }
    } else if !bin_chunk.is_empty() {
        buffers.push(bin_chunk);
    }

    let views = doc.get("bufferViews").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let accessors = doc.get("accessors").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let get_view = |bv_idx: usize| -> Result<(&[u8], usize), String> {
        let bv = views.get(bv_idx).ok_or("Invalid bufferView index.")?;
        let bi = bv.get("buffer").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bo = bv.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bl = bv.get("byteLength").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let stride = bv.get("byteStride").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let buf = buffers.get(bi).ok_or("Invalid buffer index.")?;
        if bo + bl > buf.len() {
            return Err("bufferView out of bounds.".into());
        }
        Ok((&buf[bo..bo + bl], stride))
    };

    // Decode embedded/external images
    let images_json = doc.get("images").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut decoded_images: Vec<Option<Arc<TextureData>>> = Vec::with_capacity(images_json.len());
    for img in &images_json {
        let raw_opt: Option<Vec<u8>> = if let Some(bvi) = img.get("bufferView").and_then(|v| v.as_u64()) {
            get_view(bvi as usize).ok().map(|(s, _)| s.to_vec())
        } else if let Some(uri) = img.get("uri").and_then(|v| v.as_str()) {
            if let Some(b64) = uri.strip_prefix("data:").and_then(|s| s.split_once(",")).map(|x| x.1) {
                decode_b64(b64).ok()
            } else {
                fs::read(base_dir.join(uri)).ok()
            }
        } else {
            None
        };
        let tex = raw_opt.and_then(|raw| {
            let dyn_img = image::load_from_memory(&raw).ok()?;
            let rgba = dyn_img.to_rgba8();
            Some(Arc::new(TextureData { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() }))
        });
        decoded_images.push(tex);
    }

    let textures_json = doc.get("textures").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let materials_json = doc.get("materials").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut materials: Vec<MaterialData> = Vec::new();
    for (i, mat) in materials_json.iter().enumerate() {
        let name = mat
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| format!("Material_{i}"));
        let pbr = mat.get("pbrMetallicRoughness");
        let mut bc = [0.75f32, 0.78, 0.82, 1.0];
        if let Some(arr) = pbr.and_then(|p| p.get("baseColorFactor")).and_then(|v| v.as_array()) {
            for k in 0..arr.len().min(4) {
                bc[k] = arr[k].as_f64().unwrap_or(1.0) as f32;
            }
        }
        let tex = pbr
            .and_then(|p| p.get("baseColorTexture"))
            .and_then(|t| t.get("index"))
            .and_then(|v| v.as_u64())
            .and_then(|ti| textures_json.get(ti as usize))
            .and_then(|t| t.get("source"))
            .and_then(|v| v.as_u64())
            .and_then(|si| decoded_images.get(si as usize))
            .and_then(|t| t.clone());
        materials.push(MaterialData { name, base_color: bc, texture: tex });
    }
    if materials.is_empty() {
        materials.push(MaterialData { name: "Material_0".into(), base_color: [0.75, 0.78, 0.82, 1.0], texture: None });
    }

    // Resolve world transforms for every node
    let nodes_json = doc.get("nodes").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let mut node_worlds = vec![Mat4::IDENTITY; nodes_json.len()];
    let mut has_parent = vec![false; nodes_json.len()];
    for n in &nodes_json {
        if let Some(ch) = n.get("children").and_then(|v| v.as_array()) {
            for c in ch {
                if let Some(ci) = c.as_u64() {
                    if (ci as usize) < has_parent.len() {
                        has_parent[ci as usize] = true;
                    }
                }
            }
        }
    }
    fn local_mat(n: &Value) -> Mat4 {
        if let Some(arr) = n.get("matrix").and_then(|v| v.as_array()) {
            if arr.len() == 16 {
                let mut m = [0.0f32; 16];
                for i in 0..16 { m[i] = arr[i].as_f64().unwrap_or(0.0) as f32; }
                return Mat4 { m };
            }
        }
        let t = n.get("translation").and_then(|v| v.as_array()).map(|a| {
            Vec3::new(
                a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
                a.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            )
        }).unwrap_or(Vec3::ZERO);
        let q = n.get("rotation").and_then(|v| v.as_array()).map(|a| [
            a.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            a.get(1).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            a.get(2).and_then(|v| v.as_f64()).unwrap_or(0.0) as f32,
            a.get(3).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
        ]).unwrap_or([0.0, 0.0, 0.0, 1.0]);
        let s = n.get("scale").and_then(|v| v.as_array()).map(|a| {
            Vec3::new(
                a.first().and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                a.get(1).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
                a.get(2).and_then(|v| v.as_f64()).unwrap_or(1.0) as f32,
            )
        }).unwrap_or(Vec3::ONE);
        Mat4::from_quat_trs(t, q, s)
    }
    fn walk_node(idx: usize, parent: Mat4, nodes: &[Value], worlds: &mut [Mat4]) {
        if idx >= nodes.len() { return; }
        let w = parent.mul(local_mat(&nodes[idx]));
        worlds[idx] = w;
        if let Some(ch) = nodes[idx].get("children").and_then(|v| v.as_array()) {
            for c in ch {
                if let Some(ci) = c.as_u64() {
                    walk_node(ci as usize, w, nodes, worlds);
                }
            }
        }
    }
    for i in 0..nodes_json.len() {
        if !has_parent[i] {
            walk_node(i, Mat4::IDENTITY, &nodes_json, &mut node_worlds);
        }
    }

    let read_vec3 = |acc_idx: usize| -> Result<Vec<Vec3>, String> {
        let acc = accessors.get(acc_idx).ok_or("Invalid accessor index.")?;
        let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bvi = acc.get("bufferView").and_then(|v| v.as_u64()).ok_or("Accessor missing bufferView.")? as usize;
        let ao = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let (slice, stride) = get_view(bvi)?;
        let step = if stride > 0 { stride } else { 12 };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = ao + i * step;
            if o + 12 > slice.len() { return Err("Position accessor out of bounds.".into()); }
            let x = f32::from_le_bytes(slice[o..o + 4].try_into().unwrap());
            let y = f32::from_le_bytes(slice[o + 4..o + 8].try_into().unwrap());
            let z = f32::from_le_bytes(slice[o + 8..o + 12].try_into().unwrap());
            out.push(Vec3::new(x, y, z));
        }
        Ok(out)
    };
    let read_vec2 = |acc_idx: usize| -> Result<Vec<Vec2>, String> {
        let acc = accessors.get(acc_idx).ok_or("Invalid UV accessor.")?;
        let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let bvi = acc.get("bufferView").and_then(|v| v.as_u64()).ok_or("UV accessor missing bufferView.")? as usize;
        let ao = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let (slice, stride) = get_view(bvi)?;
        let step = if stride > 0 { stride } else { 8 };
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let o = ao + i * step;
            if o + 8 > slice.len() { return Err("UV accessor out of bounds.".into()); }
            let u = f32::from_le_bytes(slice[o..o + 4].try_into().unwrap());
            let v = f32::from_le_bytes(slice[o + 4..o + 8].try_into().unwrap());
            out.push(Vec2::new(u, v));
        }
        Ok(out)
    };
    let read_indices = |acc_idx: usize| -> Result<Vec<u32>, String> {
        let acc = accessors.get(acc_idx).ok_or("Invalid index accessor.")?;
        let count = acc.get("count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let comp = acc.get("componentType").and_then(|v| v.as_u64()).unwrap_or(5123);
        let bvi = acc.get("bufferView").and_then(|v| v.as_u64()).ok_or("Index accessor missing bufferView.")? as usize;
        let ao = acc.get("byteOffset").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        let (slice, _) = get_view(bvi)?;
        let mut out = Vec::with_capacity(count);
        match comp {
            5121 => for i in 0..count { out.push(*slice.get(ao + i).ok_or("u8 index OOB")? as u32); },
            5123 => for i in 0..count {
                let o = ao + i * 2;
                out.push(u16::from_le_bytes(slice[o..o + 2].try_into().map_err(|_| "u16 index OOB")?) as u32);
            },
            5125 => for i in 0..count {
                let o = ao + i * 4;
                out.push(u32::from_le_bytes(slice[o..o + 4].try_into().map_err(|_| "u32 index OOB")?));
            },
            _ => return Err(format!("Unsupported glTF index type {comp}.")),
        }
        Ok(out)
    };

    let meshes_json = doc.get("meshes").and_then(|v| v.as_array()).ok_or("glTF contains no meshes.")?;
    let mut mesh_instances: Vec<(usize, Mat4, Option<String>)> = Vec::new();
    for (ni, n) in nodes_json.iter().enumerate() {
        if let Some(mi) = n.get("mesh").and_then(|v| v.as_u64()) {
            let nname = n
                .get("name")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from)
                .or_else(|| {
                    meshes_json
                        .get(mi as usize)
                        .and_then(|m| m.get("name"))
                        .and_then(|v| v.as_str())
                        .filter(|s| !s.trim().is_empty())
                        .map(String::from)
                });
            mesh_instances.push((mi as usize, node_worlds[ni], nname));
        }
    }
    if mesh_instances.is_empty() {
        for mi in 0..meshes_json.len() {
            let mname = meshes_json
                .get(mi)
                .and_then(|m| m.get("name"))
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
                .map(String::from);
            mesh_instances.push((mi, Mat4::IDENTITY, mname));
        }
    }

    let keep_separate = split_nodes && mesh_instances.len() >= 2 && mesh_instances.len() <= 16;
    struct RawPart {
        name: Option<String>,
        positions: Vec<Vec3>,
        uvs: Vec<Vec2>,
        indices: Vec<u32>,
        tri_materials: Vec<u32>,
    }
    let mut raw_parts: Vec<RawPart> = Vec::new();
    if !keep_separate {
        raw_parts.push(RawPart { name: None, positions: Vec::new(), uvs: Vec::new(), indices: Vec::new(), tri_materials: Vec::new() });
    }

    for (mi, world, nname) in mesh_instances {
        let Some(mesh_obj) = meshes_json.get(mi) else { continue; };
        let Some(prims) = mesh_obj.get("primitives").and_then(|v| v.as_array()) else { continue; };
        if keep_separate {
            raw_parts.push(RawPart { name: nname, positions: Vec::new(), uvs: Vec::new(), indices: Vec::new(), tri_materials: Vec::new() });
        }
        let dst = raw_parts.last_mut().unwrap();
        for prim in prims {
            if prim.get("mode").and_then(|v| v.as_u64()).unwrap_or(4) != 4 {
                continue;
            }
            let Some(attrs) = prim.get("attributes") else { continue; };
            let Some(pos_acc) = attrs.get("POSITION").and_then(|v| v.as_u64()) else { continue; };
            let prim_pos = read_vec3(pos_acc as usize)?;
            let prim_uv = attrs
                .get("TEXCOORD_0")
                .and_then(|v| v.as_u64())
                .and_then(|a| read_vec2(a as usize).ok())
                .unwrap_or_else(|| vec![Vec2::ZERO; prim_pos.len()]);
            let base_v = dst.positions.len() as u32;
            for p in &prim_pos {
                dst.positions.push(world.transform_point(*p));
            }
            dst.uvs.extend_from_slice(&prim_uv[..prim_pos.len().min(prim_uv.len())]);
            while dst.uvs.len() < dst.positions.len() {
                dst.uvs.push(Vec2::ZERO);
            }
            let prim_idx = if let Some(ia) = prim.get("indices").and_then(|v| v.as_u64()) {
                read_indices(ia as usize)?
            } else {
                (0..prim_pos.len() as u32).collect()
            };
            let mat_i = prim.get("material").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
            for tri in prim_idx.chunks_exact(3) {
                dst.indices.push(base_v + tri[0]);
                dst.indices.push(base_v + tri[1]);
                dst.indices.push(base_v + tri[2]);
                dst.tri_materials.push(mat_i.min(materials.len().saturating_sub(1) as u32));
            }
        }
    }

    raw_parts.retain(|p| !p.positions.is_empty() && !p.indices.is_empty());
    if raw_parts.is_empty() {
        return Err("No triangle geometry found in GLB/glTF.".into());
    }

    // glTF 2.0 is Y-up right-handed in meters (front = +Z).
    // Compute unified scene scale across all parts so multi-node armor sets keep exact relative alignment!
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for part in &raw_parts {
        for p in &part.positions {
            min_y = min_y.min(p.y); max_y = max_y.max(p.y);
            min_z = min_z.min(p.z); max_z = max_z.max(p.z);
        }
    }
    let y_span = max_y - min_y;
    let z_span = max_z - min_z;
    let already_z_up = doc.get("extras").and_then(|e| e.get("jbmSpace")).and_then(|v| v.as_str()) == Some("UE_ZUP_CM");
    if !already_z_up {
        let scale = if y_span.max(z_span) < 6.0 { 100.0 } else { 1.0 };
        for part in &mut raw_parts {
            for p in &mut part.positions {
                let (gx, gy, gz) = (p.x, p.y, p.z);
                *p = Vec3::new(-gx * scale, gz * scale, gy * scale);
            }
        }
    }

    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("CustomArmor")
        .to_string();
    let multi = raw_parts.len() > 1;
    let mut out = Vec::with_capacity(raw_parts.len());
    for (idx, part) in raw_parts.into_iter().enumerate() {
        let name = if !multi {
            stem.clone()
        } else if let Some(pn) = part.name {
            if pn.to_ascii_lowercase().contains(&stem.to_ascii_lowercase()) {
                pn
            } else {
                format!("{stem}_{pn}")
            }
        } else {
            format!("{stem}_Part{}", idx + 1)
        };
        let normals = compute_smooth_normals(&part.positions, &part.indices, None);
        out.push(Mesh3D::new(
            name,
            part.positions,
            normals,
            part.uvs,
            part.indices,
            part.tri_materials,
            materials.clone(),
            Vec::new(),
        ));
    }
    Ok(out)
}

/// Export the edited armor (with vanilla-compatible neutral geometry, material/dye slots, embedded PNG
/// textures, and all projected + user-edited JBM morph targets) as a clean glTF 2.0 `.glb` plus
/// companion `.jbm-armor.json` config!
pub fn export_glb_and_config(ws: &ArmorWorkspace, out_glb: &Path) -> Result<(usize, usize, usize), String> {
    // 1. Compute final neutral positions (baking translate/rotate/scale/inflate/sculpt)
    let mut neutral_pos = ws.mesh.base_pos.clone();
    apply_layer_to_positions(
        &mut neutral_pos,
        &ws.mesh.base_pos,
        &ws.mesh.base_norm,
        ws.mesh.center,
        &ws.neutral,
        1.0,
    );
    let neutral_norm = compute_smooth_normals(&neutral_pos, &ws.mesh.indices, Some(&ws.mesh.deleted_tris));

    // 2. Collect all active morph target names (projected + user-authored)
    let mut morph_names: Vec<String> = ws.mesh.morphs.iter().map(|m| m.name.clone()).collect();
    for k in ws.morph_edits.keys() {
        if !morph_names.contains(k) && ws.morph_edits[k].has_effect() {
            morph_names.push(k.clone());
        }
    }
    let mut dense_morphs: Vec<(String, Vec<Vec3>)> = Vec::new();
    for mname in &morph_names {
        let mut d = vec![Vec3::ZERO; neutral_pos.len()];
        if let Some(&mi) = ws.mesh.morph_index.get(mname) {
            let sm = &ws.mesh.morphs[mi];
            for (&vi, &dv) in sm.indices.iter().zip(sm.deltas.iter()) {
                d[vi as usize] = Vec3::from_array(dv);
            }
        }
        if let Some(layer) = ws.morph_edits.get(mname) {
            apply_layer_to_positions(
                &mut d,
                &ws.mesh.base_pos,
                &ws.mesh.base_norm,
                ws.mesh.center,
                layer,
                1.0,
            );
        }
        if d.iter().any(|v| v.len_sq() > 1e-6) {
            dense_morphs.push((mname.clone(), d));
        }
    }

    // 3. Group active non-deleted triangles by material slot and compact vertices per primitive
    let mut bin = Vec::<u8>::new();
    let mut buffer_views = Vec::<Value>::new();
    let mut accessors = Vec::<Value>::new();
    let mut primitives = Vec::<Value>::new();
    let mut total_verts = 0usize;
    let mut total_tris = 0usize;

    let push_bytes = |bin: &mut Vec<u8>, bvs: &mut Vec<Value>, data: &[u8], target: Option<u32>| -> usize {
        while bin.len() % 4 != 0 { bin.push(0); }
        let offset = bin.len();
        bin.extend_from_slice(data);
        let idx = bvs.len();
        let mut bv = json!({"buffer": 0, "byteOffset": offset, "byteLength": data.len()});
        if let Some(t) = target { bv["target"] = json!(t); }
        bvs.push(bv);
        idx
    };

    // Convert UE Z-up cm -> glTF Y-up meters cleanly for universal Blender/UE5 glTF import
    let to_gltf = |p: Vec3| -> [f32; 3] { [-p.x * 0.01, p.z * 0.01, p.y * 0.01] };
    let dir_to_gltf = |d: Vec3| -> [f32; 3] { [-d.x, d.z, d.y] };

    let mat_count = ws.mesh.materials.len().max(1);
    for mat_idx in 0..mat_count {
        let mut remap = HashMap::<u32, u32>::new();
        let mut p_pos = Vec::<[f32; 3]>::new();
        let mut p_nrm = Vec::<[f32; 3]>::new();
        let mut p_uv = Vec::<[f32; 2]>::new();
        let mut p_orig_v = Vec::<usize>::new();
        let mut p_idx = Vec::<u32>::new();
        let nt = ws.mesh.indices.len() / 3;
        for t in 0..nt {
            if ws.mesh.deleted_tris[t] || ws.mesh.tri_materials[t] as usize != mat_idx {
                continue;
            }
            for k in 0..3 {
                let ov = ws.mesh.indices[t * 3 + k];
                let nv = *remap.entry(ov).or_insert_with(|| {
                    let id = p_pos.len() as u32;
                    p_pos.push(to_gltf(neutral_pos[ov as usize]));
                    p_nrm.push(dir_to_gltf(neutral_norm[ov as usize]));
                    p_uv.push([ws.mesh.uvs[ov as usize].x, ws.mesh.uvs[ov as usize].y]);
                    p_orig_v.push(ov as usize);
                    id
                });
                p_idx.push(nv);
            }
        }
        if p_idx.is_empty() {
            continue;
        }
        total_verts += p_pos.len();
        total_tris += p_idx.len() / 3;

        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        for p in &p_pos {
            for k in 0..3 { lo[k] = lo[k].min(p[k]); hi[k] = hi[k].max(p[k]); }
        }

        let pos_bv = push_bytes(&mut bin, &mut buffer_views, bytemuck::cast_slice(&p_pos), Some(34962));
        let pos_acc = accessors.len();
        accessors.push(json!({"bufferView": pos_bv, "componentType": 5126, "count": p_pos.len(), "type": "VEC3", "min": lo, "max": hi}));

        let nrm_bv = push_bytes(&mut bin, &mut buffer_views, bytemuck::cast_slice(&p_nrm), Some(34962));
        let nrm_acc = accessors.len();
        accessors.push(json!({"bufferView": nrm_bv, "componentType": 5126, "count": p_nrm.len(), "type": "VEC3"}));

        let uv_bv = push_bytes(&mut bin, &mut buffer_views, bytemuck::cast_slice(&p_uv), Some(34962));
        let uv_acc = accessors.len();
        accessors.push(json!({"bufferView": uv_bv, "componentType": 5126, "count": p_uv.len(), "type": "VEC2"}));

        let idx_bv = push_bytes(&mut bin, &mut buffer_views, bytemuck::cast_slice(&p_idx), Some(34963));
        let idx_acc = accessors.len();
        accessors.push(json!({"bufferView": idx_bv, "componentType": 5125, "count": p_idx.len(), "type": "SCALAR"}));

        let mut targets = Vec::<Value>::new();
        for (_, dm) in &dense_morphs {
            let mut td = Vec::<[f32; 3]>::with_capacity(p_orig_v.len());
            let mut mlo = [f32::INFINITY; 3];
            let mut mhi = [f32::NEG_INFINITY; 3];
            for &ov in &p_orig_v {
                let v = to_gltf(dm[ov]);
                for k in 0..3 { mlo[k] = mlo[k].min(v[k]); mhi[k] = mhi[k].max(v[k]); }
                td.push(v);
            }
            let t_bv = push_bytes(&mut bin, &mut buffer_views, bytemuck::cast_slice(&td), Some(34962));
            let t_acc = accessors.len();
            accessors.push(json!({"bufferView": t_bv, "componentType": 5126, "count": td.len(), "type": "VEC3", "min": mlo, "max": mhi}));
            targets.push(json!({"POSITION": t_acc}));
        }

        let mut prim = json!({
            "attributes": {"POSITION": pos_acc, "NORMAL": nrm_acc, "TEXCOORD_0": uv_acc},
            "indices": idx_acc,
            "material": mat_idx
        });
        if !targets.is_empty() {
            prim["targets"] = Value::Array(targets);
        }
        primitives.push(prim);
    }

    if primitives.is_empty() {
        return Err("All triangles were cut — nothing left to export.".into());
    }

    // 4. Embed diffuse textures as PNGs + write JBM shader/color metadata in material extras
    let mut images = Vec::<Value>::new();
    let mut textures = Vec::<Value>::new();
    let mut materials_json = Vec::<Value>::new();
    for (i, mat) in ws.mesh.materials.iter().enumerate() {
        let cfg = ws.config.material_slots.get(i);
        let bc = cfg.map(|c| c.base_color).unwrap_or(mat.base_color);
        let mut pbr = json!({
            "baseColorFactor": bc,
            "metallicFactor": cfg.map(|c| c.metallic).unwrap_or(0.35),
            "roughnessFactor": cfg.map(|c| c.roughness).unwrap_or(0.48)
        });
        if let Some(tex) = &mat.texture {
            if let Some(img) = image::RgbaImage::from_raw(tex.width, tex.height, tex.rgba.clone()) {
                let mut png_bytes = Vec::new();
                if image::DynamicImage::ImageRgba8(img)
                    .write_to(&mut std::io::Cursor::new(&mut png_bytes), image::ImageFormat::Png)
                    .is_ok()
                {
                    let bv = push_bytes(&mut bin, &mut buffer_views, &png_bytes, None);
                    let img_idx = images.len();
                    images.push(json!({"bufferView": bv, "mimeType": "image/png"}));
                    let tex_idx = textures.len();
                    textures.push(json!({"source": img_idx}));
                    pbr["baseColorTexture"] = json!({"index": tex_idx});
                }
            }
        }
        let mut mat_obj = json!({
            "name": cfg.map(|c| c.name.as_str()).unwrap_or(&mat.name),
            "pbrMetallicRoughness": pbr,
            "doubleSided": true
        });
        if let Some(c) = cfg {
            mat_obj["extras"] = json!({
                "jbmDyeChannel": c.dye_channel,
                "jbmColorParam": c.color_param_name,
                "jbmBaseColorTexParam": c.base_color_tex_param,
                "jbmNormalTexParam": c.normal_tex_param,
                "jbmOrmTexParam": c.orm_tex_param,
                "jbmTintMaskTexParam": c.tint_mask_tex_param
            });
        }
        materials_json.push(mat_obj);
    }

    while bin.len() % 4 != 0 { bin.push(0); }
    let target_names: Vec<&str> = dense_morphs.iter().map(|(n, _)| n.as_str()).collect();
    let weights = vec![0.0f32; target_names.len()];
    let mut gltf = json!({
        "asset": {"version": "2.0", "generator": "JBM Armour Studio (Rust)"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": ws.config.asset_name, "mesh": 0}],
        "meshes": [{
            "name": ws.config.asset_name,
            "primitives": primitives,
            "weights": weights,
            "extras": {"targetNames": target_names}
        }],
        "materials": materials_json,
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": buffer_views,
        "accessors": accessors,
        "extras": {"jbm": ws.config}
    });
    if !images.is_empty() {
        gltf["images"] = Value::Array(images);
        gltf["textures"] = Value::Array(textures);
    }

    let mut json_bytes = serde_json::to_vec(&gltf).map_err(|e| e.to_string())?;
    while json_bytes.len() % 4 != 0 { json_bytes.push(b' '); }

    let total_len = 12 + 8 + json_bytes.len() + 8 + bin.len();
    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);

    if let Some(p) = out_glb.parent() {
        fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    fs::write(out_glb, &out).map_err(|e| format!("Failed to write GLB: {e}"))?;

    // Write companion JBM armor config JSON for UE5/JBM authoring reference
    let cfg_path = out_glb.with_extension("jbm-armor.json");
    let cfg_doc = json!({
        "config": ws.config,
        "vertices": total_verts,
        "triangles": total_tris,
        "morphTargets": target_names,
    });
    fs::write(&cfg_path, serde_json::to_vec_pretty(&cfg_doc).unwrap())
        .map_err(|e| format!("Failed to write JBM armor config: {e}"))?;

    Ok((total_verts, total_tris, target_names.len()))
}

fn decode_b64(input: &str) -> Result<Vec<u8>, String> {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut map = [255u8; 256];
    for (i, &c) in TABLE.iter().enumerate() { map[c as usize] = i as u8; }
    let mut out = Vec::with_capacity(input.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in input.bytes() {
        if b == b'=' || b.is_ascii_whitespace() { continue; }
        let v = map[b as usize];
        if v == 255 { return Err("Invalid base64 in glTF URI.".into()); }
        buf = (buf << 6) | (v as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jbm_config::ArmorSlot;
    use crate::mesh::SparseMorph;

    #[test]
    fn glb_roundtrip_with_morphs_and_jbm_config() {
        let pos = vec![Vec3::new(-10.0, 0.0, 100.0), Vec3::new(10.0, 0.0, 100.0), Vec3::new(0.0, 5.0, 120.0)];
        let nrm = compute_smooth_normals(&pos, &[0, 1, 2], None);
        let uvs = vec![Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(0.5, 1.0)];
        let morph = SparseMorph {
            name: "JBM_F_StandardShape".into(),
            indices: vec![2],
            deltas: vec![[0.0, 2.0, 0.5]],
        };
        let mesh = Mesh3D::new("TestPlate".into(), pos, nrm, uvs, vec![0, 1, 2], vec![0], vec![], vec![morph]);
        let mut ws = ArmorWorkspace::from_mesh(mesh, ArmorSlot::Torso, 'F', None);
        ws.config.material_slots[0].color_param_name = "Primary Tint".into();
        let tmp = std::env::temp_dir().join("jbm_test_roundtrip.glb");
        let (nv, nt, nm) = export_glb_and_config(&ws, &tmp).unwrap();
        assert_eq!((nv, nt, nm), (3, 1, 1));
        let loaded = load_glb_or_gltf(&tmp).unwrap();
        assert_eq!(loaded.base_pos.len(), 3);
        assert_eq!(loaded.indices.len(), 3);
        assert!((loaded.base_pos[2].z - 120.0).abs() < 0.01);
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(tmp.with_extension("jbm-armor.json"));
    }
}
