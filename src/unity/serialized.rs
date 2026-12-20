use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::binary::BinaryReader;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct TypeTreeNode {
    pub version: u16,
    pub level: u8,
    pub type_flags: u8,
    pub type_name: String,
    pub name: String,
    pub byte_size: i32,
    pub index: i32,
    pub meta_flag: i32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct SerializedType {
    pub class_id: i32,
    pub is_stripped_type: bool,
    pub script_type_index: i16,
    pub tree: Vec<TypeTreeNode>,
}

#[derive(Debug, Clone)]
pub struct ObjectInfo {
    pub path_id: i64,
    pub byte_start: u64,
    pub byte_size: u32,
    pub type_index: usize,
    pub class_id: i32,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct FileIdentifier {
    pub path_name: String,
}

#[derive(Debug)]
#[allow(dead_code)]
pub struct SerializedFile {
    pub format_version: u32,
    pub unity_version: String,
    pub target_platform: i32,
    pub big_endian: bool,
    pub enable_type_tree: bool,
    pub types: Vec<SerializedType>,
    pub objects: Vec<ObjectInfo>,
    pub externals: Vec<FileIdentifier>,
    pub data_offset: u64,
    raw_data: Vec<u8>,
}

// Subset of Unity's standard CommonString buffer (indices with high bit 0x80000000).
fn lookup_common_string(offset: u32) -> Option<&'static str> {
    static TABLE: &[(u32, &str)] = &[
        (0, "AABB"),
        (5, "AnimationClip"),
        (19, "AnimationCurve"),
        (34, "AnimationState"),
        (49, "Array"),
        (55, "Base"),
        (60, "BitField"),
        (69, "bitset"),
        (76, "bool"),
        (81, "char"),
        (86, "ColorRGBA"),
        (96, "Component"),
        (106, "data"),
        (111, "deque"),
        (117, "double"),
        (124, "dynamic_array"),
        (138, "FastPropertyName"),
        (155, "first"),
        (161, "float"),
        (167, "Font"),
        (172, "GameObject"),
        (183, "Generic Mono"),
        (196, "GradientNEW"),
        (208, "GUID"),
        (213, "GUIStyle"),
        (222, "int"),
        (226, "list"),
        (231, "long long"),
        (241, "map"),
        (245, "Matrix4x4f"),
        (256, "MdFour"),
        (263, "MonoBehaviour"),
        (277, "MonoScript"),
        (288, "m_ByteSize"),
        (299, "m_Curve"),
        (307, "m_EditorClassIdentifier"),
        (331, "m_EditorHideFlags"),
        (349, "m_Enabled"),
        (359, "m_ExtensionPtr"),
        (374, "m_GameObject"),
        (387, "m_Index"),
        (395, "m_IsArray"),
        (405, "m_IsStatic"),
        (416, "m_MetaFlag"),
        (427, "m_Name"),
        (434, "m_ObjectHideFlags"),
        (452, "m_PrefabInternal"),
        (469, "m_PrefabParentObject"),
        (490, "m_Script"),
        (499, "m_StaticEditorFlags"),
        (519, "m_Type"),
        (526, "m_Version"),
        (536, "Object"),
        (543, "pair"),
        (548, "PPtr<Component>"),
        (564, "PPtr<GameObject>"),
        (581, "PPtr<Material>"),
        (596, "PPtr<MonoBehaviour>"),
        (616, "PPtr<MonoScript>"),
        (633, "PPtr<Object>"),
        (646, "PPtr<Prefab>"),
        (659, "PPtr<Sprite>"),
        (672, "PPtr<TextAsset>"),
        (688, "PPtr<Texture>"),
        (702, "PPtr<Texture2D>"),
        (718, "PPtr<Transform>"),
        (734, "Prefab"),
        (741, "Quaternionf"),
        (753, "Rectf"),
        (759, "RectInt"),
        (767, "RectOffset"),
        (778, "second"),
        (785, "set"),
        (789, "short"),
        (795, "size"),
        (800, "SInt16"),
        (807, "SInt32"),
        (814, "SInt64"),
        (821, "SInt8"),
        (827, "staticvector"),
        (840, "string"),
        (847, "TextAsset"),
        (857, "TextMesh"),
        (866, "Texture"),
        (874, "Texture2D"),
        (884, "Transform"),
        (894, "TypelessData"),
        (907, "UInt16"),
        (914, "UInt32"),
        (921, "UInt64"),
        (928, "UInt8"),
        (934, "unsigned int"),
        (947, "unsigned long long"),
        (966, "unsigned short"),
        (981, "vector"),
        (988, "Vector2f"),
        (997, "Vector3f"),
        (1006, "Vector4f"),
        (1015, "m_ScriptingClassIdentifier"),
        (1042, "Gradient"),
        (1051, "Type*"),
        (1057, "int2_storage"),
        (1070, "int3_storage"),
        (1083, "BoundsInt"),
        (1093, "m_CorrespondingSourceObject"),
        (1121, "m_PrefabInstance"),
        (1138, "m_PrefabAsset"),
        (1152, "FileSize"),
        (1161, "Hash128"),
    ];
    TABLE
        .binary_search_by_key(&offset, |(k, _)| *k)
        .ok()
        .map(|i| TABLE[i].1)
}

fn read_type_tree_string(string_buf: &[u8], offset: u32) -> String {
    let is_common = (offset & 0x8000_0000) != 0;
    if is_common {
        let idx = offset & 0x7FFF_FFFF;
        return lookup_common_string(idx)
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("__str_{idx}"));
    }
    let off = offset as usize;
    if off >= string_buf.len() {
        return format!("__str_{off}");
    }
    let mut end = off;
    while end < string_buf.len() && string_buf[end] != 0 {
        end += 1;
    }
    String::from_utf8_lossy(&string_buf[off..end]).into_owned()
}

fn read_type_tree_blob(r: &mut BinaryReader<'_>, version: u32) -> Result<Vec<TypeTreeNode>, String> {
    let node_count = r.read_i32()?;
    let string_buf_len = r.read_i32()?;
    if node_count < 0 || node_count > 100_000 || string_buf_len < 0 || string_buf_len > 16 * 1024 * 1024 {
        return Err("invalid TypeTree blob dimensions".into());
    }

    let node_size = if version >= 19 { 32 } else { 24 };
    let nodes_raw = r.read_bytes((node_count as usize) * node_size)?;
    let string_buf = r.read_bytes(string_buf_len as usize)?;

    let mut nr = BinaryReader::new(nodes_raw, r.is_big_endian());
    let mut nodes = Vec::with_capacity(node_count as usize);
    for _ in 0..node_count {
        let n_ver = nr.read_u16()?;
        let level = nr.read_u8()?;
        let type_flags = nr.read_u8()?;
        let type_str_off = nr.read_u32()?;
        let name_str_off = nr.read_u32()?;
        let byte_size = nr.read_i32()?;
        let index = nr.read_i32()?;
        let meta_flag = nr.read_i32()?;
        if version >= 19 {
            let _ref_type_hash = nr.read_u64()?;
        }
        nodes.push(TypeTreeNode {
            version: n_ver,
            level,
            type_flags,
            type_name: read_type_tree_string(string_buf, type_str_off),
            name: read_type_tree_string(string_buf, name_str_off),
            byte_size,
            index,
            meta_flag,
        });
    }
    Ok(nodes)
}

fn read_serialized_type(
    r: &mut BinaryReader<'_>,
    version: u32,
    enable_type_tree: bool,
    is_ref_type: bool,
) -> Result<SerializedType, String> {
    let class_id = r.read_i32()?;
    let is_stripped_type = if version >= 16 { r.read_bool()? } else { false };
    let script_type_index = if version >= 17 { r.read_i16()? } else { -1 };

    if version >= 13 {
        if (is_ref_type && script_type_index >= 0) || (version < 16 && class_id < 0) || (version >= 16 && class_id == 114) {
            let _script_id = r.read_bytes(16)?;
        }
        let _old_type_hash = r.read_bytes(16)?;
    }

    let tree = if enable_type_tree {
        let parsed = if version >= 12 || version == 10 {
            read_type_tree_blob(r, version)?
        } else {
            Vec::new()
        };
        if version >= 21 {
            if is_ref_type {
                let _class_name = r.read_c_string()?;
                let _namespace = r.read_c_string()?;
                let _asm_name = r.read_c_string()?;
            } else {
                let dep_count = r.read_i32()?;
                if dep_count > 0 && dep_count < 100_000 {
                    r.skip((dep_count as usize) * 4)?;
                }
            }
        }
        parsed
    } else {
        Vec::new()
    };

    Ok(SerializedType {
        class_id,
        is_stripped_type,
        script_type_index,
        tree,
    })
}

pub fn looks_like_serialized_file(data: &[u8]) -> bool {
    if data.len() < 24 {
        return false;
    }
    let mut r = BinaryReader::new(data, true);
    let Ok(meta_size) = r.read_u32() else { return false };
    let Ok(file_size) = r.read_u32() else { return false };
    let Ok(version) = r.read_u32() else { return false };
    let Ok(data_offset) = r.read_u32() else { return false };

    if !(9..=30).contains(&version) {
        return false;
    }
    if version >= 22 {
        if data.len() < 48 {
            return false;
        }
        if let Ok(large_file_size) = r.read_u64() {
            let _ = large_file_size;
        }
        return true;
    }
    meta_size > 0
        && (meta_size as usize) < data.len()
        && file_size as usize <= data.len().saturating_add(16)
        && data_offset as usize <= data.len()
}

impl SerializedFile {
    pub fn parse(raw_data: Vec<u8>) -> Result<Self, String> {
        if raw_data.len() < 20 {
            return Err("file too small to be a Unity SerializedFile".into());
        }

        // Header is Big-Endian
        let mut r = BinaryReader::new(&raw_data, true);
        let metadata_size = r.read_u32()? as u64;
        let mut file_size = r.read_u32()? as u64;
        let version = r.read_u32()?;
        let mut data_offset = r.read_u32()? as u64;

        if !(9..=30).contains(&version) {
            return Err(format!("unsupported SerializedFile format version: {version}"));
        }

        let big_endian = r.read_bool()?;
        let _reserved = r.read_bytes(3)?;

        if version >= 22 {
            let _meta_size_v22 = r.read_u32()? as u64;
            file_size = r.read_i64()? as u64;
            data_offset = r.read_i64()? as u64;
            let _unknown = r.read_i64()?;
        } else {
            let _ = metadata_size;
        }

        if data_offset as usize > raw_data.len() && file_size > raw_data.len() as u64 {
            return Err("SerializedFile appears truncated or invalid header offsets".into());
        }

        r.set_big_endian(big_endian);

        let unity_version = r.read_c_string()?;
        let target_platform = r.read_i32()?;
        let enable_type_tree = if version >= 13 { r.read_bool()? } else { true };

        let type_count = r.read_i32()?;
        if type_count < 0 || type_count > 100_000 {
            return Err(format!("invalid type count: {type_count}"));
        }
        let mut types = Vec::with_capacity(type_count as usize);
        for _ in 0..type_count {
            types.push(read_serialized_type(&mut r, version, enable_type_tree, false)?);
        }

        let big_id_enabled = if (7..14).contains(&version) {
            r.read_i32()? != 0
        } else {
            false
        };

        let object_count = r.read_i32()?;
        if object_count < 0 || object_count > 5_000_000 {
            return Err(format!("invalid object count: {object_count}"));
        }

        let mut objects = Vec::with_capacity((object_count as usize).min(100_000));
        for _ in 0..object_count {
            let path_id = if big_id_enabled {
                r.read_i64()?
            } else if version >= 14 {
                r.align4()?;
                r.read_i64()?
            } else {
                r.read_i32()? as i64
            };

            let byte_start = if version >= 22 {
                r.read_i64()? as u64
            } else {
                r.read_u32()? as u64
            };
            let byte_size = r.read_u32()?;
            let type_id = r.read_i32()?;

            let (type_index, class_id) = if version < 16 {
                let c_id = r.read_u16()? as i32;
                let idx = types
                    .iter()
                    .position(|t| t.class_id == c_id)
                    .unwrap_or(usize::MAX);
                (idx, c_id)
            } else {
                let idx = type_id as usize;
                let c_id = types.get(idx).map(|t| t.class_id).unwrap_or(-1);
                (idx, c_id)
            };

            if version < 11 {
                let _is_destroyed = r.read_u16()?;
            }
            if (11..17).contains(&version) {
                let _script_type_index = r.read_i16()?;
            }
            if version == 15 || version == 16 {
                let _stripped = r.read_u8()?;
            }

            objects.push(ObjectInfo {
                path_id,
                byte_start: data_offset.saturating_add(byte_start),
                byte_size,
                type_index,
                class_id,
            });
        }

        // Optional script types table
        if version >= 11 {
            if let Ok(script_count) = r.read_i32() {
                if script_count >= 0 && script_count < 100_000 {
                    for _ in 0..script_count {
                        let _ = r.read_i32();
                        if version >= 14 {
                            let _ = r.align4();
                            let _ = r.read_i64();
                        } else {
                            let _ = r.read_i32();
                        }
                    }
                }
            }
        }

        // Externals table
        let mut externals = Vec::new();
        if let Ok(ext_count) = r.read_i32() {
            if ext_count >= 0 && ext_count < 10_000 {
                for _ in 0..ext_count {
                    if version >= 6 {
                        let _ = r.read_c_string();
                    }
                    let _ = r.read_bytes(16); // guid
                    let _ = r.read_i32(); // type
                    if let Ok(path_name) = r.read_c_string() {
                        externals.push(FileIdentifier { path_name });
                    }
                }
            }
        }

        Ok(Self {
            format_version: version,
            unity_version,
            target_platform,
            big_endian,
            enable_type_tree,
            types,
            objects,
            externals,
            data_offset,
            raw_data,
        })
    }

    pub fn object_bytes(&self, obj: &ObjectInfo) -> Option<&[u8]> {
        let start = obj.byte_start as usize;
        let end = start.checked_add(obj.byte_size as usize)?;
        self.raw_data.get(start..end)
    }

    pub fn object_type(&self, obj: &ObjectInfo) -> Option<&SerializedType> {
        self.types.get(obj.type_index)
    }

    /// Reads the leading `m_Name` aligned string if the object is a NamedObject.
    #[allow(dead_code)]
    pub fn try_read_object_name(&self, obj: &ObjectInfo) -> Option<String> {
        let data = self.object_bytes(obj)?;
        let mut r = BinaryReader::new(data, self.big_endian);
        let name = r.read_aligned_string().ok()?;
        if name.len() <= 256 && name.chars().all(|c| !c.is_control()) {
            Some(name)
        } else {
            None
        }
    }

    /// Generic TypeTree-guided JSON dump (best-effort, bounded depth & array sizes).
    pub fn dump_object_json(&self, obj: &ObjectInfo) -> Option<Value> {
        let ty = self.object_type(obj)?;
        if ty.tree.is_empty() {
            return None;
        }
        let data = self.object_bytes(obj)?;
        let mut r = BinaryReader::new(data, self.big_endian);
        let mut idx = 0usize;
        let val = read_tree_value(&ty.tree, &mut idx, &mut r, 0).ok()?;
        Some(val)
    }

    pub fn class_counts(&self) -> HashMap<i32, usize> {
        let mut map = HashMap::new();
        for o in &self.objects {
            *map.entry(o.class_id).or_insert(0) += 1;
        }
        map
    }
}

fn find_subtree_end(nodes: &[TypeTreeNode], start: usize) -> usize {
    let base_level = nodes[start].level;
    let mut end = start + 1;
    while end < nodes.len() && nodes[end].level > base_level {
        end += 1;
    }
    end
}

fn read_tree_value(
    nodes: &[TypeTreeNode],
    idx: &mut usize,
    r: &mut BinaryReader<'_>,
    depth: usize,
) -> Result<Value, String> {
    if depth > 24 || *idx >= nodes.len() {
        return Ok(Value::Null);
    }
    let start = *idx;
    let node = &nodes[start];
    let end = find_subtree_end(nodes, start);
    let align = (node.meta_flag & 0x4000) != 0;

    let value = match node.type_name.as_str() {
        "SInt8" => Value::from(r.read_u8()? as i8),
        "UInt8" | "char" => Value::from(r.read_u8()?),
        "bool" => Value::from(r.read_bool()?),
        "SInt16" | "short" => Value::from(r.read_i16()?),
        "UInt16" | "unsigned short" => Value::from(r.read_u16()?),
        "SInt32" | "int" => Value::from(r.read_i32()?),
        "UInt32" | "unsigned int" | "Type*" => Value::from(r.read_u32()?),
        "SInt64" | "long long" => Value::from(r.read_i64()?),
        "UInt64" | "unsigned long long" | "FileSize" => Value::from(r.read_u64()?),
        "float" => {
            let v = r.read_f32()?;
            if v.is_finite() {
                Value::from(v)
            } else {
                Value::from(0.0)
            }
        }
        "double" => {
            let v = r.read_f64()?;
            if v.is_finite() {
                Value::from(v)
            } else {
                Value::from(0.0)
            }
        }
        "string" => {
            let s = r.read_aligned_string()?;
            *idx = end;
            return Ok(Value::String(s));
        }
        "TypelessData" => {
            let len = r.read_i32()?.max(0) as usize;
            if len > r.remaining() {
                return Err("TypelessData out of bounds".into());
            }
            r.skip(len)?;
            *idx = end;
            return Ok(Value::String(format!("<{len} bytes>")));
        }
        _ => {
            // Check if this is an Array node
            if node.type_name == "Array" || node.type_flags != 0 {
                let size = r.read_i32()?;
                if size < 0 || size > 200_000 {
                    return Err(format!("array size out of bounds: {size}"));
                }
                let data_idx = start + 2; // Array -> size -> data
                if data_idx >= end {
                    *idx = end;
                    return Ok(Value::Array(Vec::new()));
                }
                let elem_type = &nodes[data_idx].type_name;
                // Cap huge binary arrays in JSON dumps to keep files clean and fast
                if elem_type == "UInt8" || elem_type == "SInt8" || elem_type == "char" {
                    let skip_len = size as usize;
                    if skip_len > r.remaining() {
                        return Err("byte array out of bounds".into());
                    }
                    r.skip(skip_len)?;
                    if align {
                        let _ = r.align4();
                    }
                    *idx = end;
                    return Ok(Value::String(format!("<{skip_len} bytes>")));
                }
                let cap = (size as usize).min(256);
                let mut arr = Vec::with_capacity(cap);
                for i in 0..(size as usize) {
                    let mut elem_idx = data_idx;
                    let elem = read_tree_value(nodes, &mut elem_idx, r, depth + 1)?;
                    if i < 256 {
                        arr.push(elem);
                    }
                }
                if align {
                    let _ = r.align4();
                }
                *idx = end;
                if size as usize > 256 {
                    arr.push(Value::String(format!("... ({} more)", size as usize - 256)));
                }
                return Ok(Value::Array(arr));
            }

            if start + 1 < end {
                let mut map = Map::new();
                let mut child = start + 1;
                while child < end {
                    let field_name = nodes[child].name.clone();
                    let child_val = read_tree_value(nodes, &mut child, r, depth + 1)?;
                    map.insert(field_name, child_val);
                }
                Value::Object(map)
            } else {
                Value::Null
            }
        }
    };

    if align {
        let _ = r.align4();
    }
    *idx = end;
    Ok(value)
}

pub fn platform_name(id: i32) -> String {
    match id {
        -2 => "Unknown".into(),
        5 => "Windows x86".into(),
        9 => "iOS".into(),
        13 => "Android".into(),
        17 => "Linux".into(),
        19 => "Windows x64".into(),
        20 => "WebGL".into(),
        24 => "Linux x64".into(),
        2 => "macOS".into(),
        27 => "macOS Universal".into(),
        other => format!("Platform #{other}"),
    }
}
