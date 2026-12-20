use std::io::Cursor;

use crate::binary::BinaryReader;

#[derive(Debug)]
#[allow(dead_code)]
pub struct BundleNode {
    pub path: String,
    pub flags: u32,
    pub data: Vec<u8>,
}

#[derive(Debug)]
#[allow(dead_code)]
pub struct UnityBundle {
    pub version: u32,
    pub unity_version: String,
    pub unity_revision: String,
    pub nodes: Vec<BundleNode>,
}

const COMP_TYPE_MASK: u32 = 0x3F;
const BLOCKS_COMBINED_INFO: u32 = 0x40;
const BLOCKS_INFO_AT_END: u32 = 0x80;
const BLOCK_INFO_NEED_PADDING_AT_START: u32 = 0x200;

/// Checks if raw bytes start with the standard `"UnityFS\0"` signature.
pub fn is_unityfs(data: &[u8]) -> bool {
    data.len() >= 8 && &data[..8] == b"UnityFS\0"
}

fn decompress_block(comp_type: u32, input: &[u8], uncompressed_size: usize) -> Result<Vec<u8>, String> {
    match comp_type {
        0 => Ok(input.to_vec()),
        1 => {
            // LZMA (Unity uses 5-byte props + raw LZMA stream without 8-byte size header)
            if input.len() < 5 {
                return Err("LZMA block too short".into());
            }
            let mut framed = Vec::with_capacity(input.len() + 8);
            framed.extend_from_slice(&input[..5]);
            framed.extend_from_slice(&(uncompressed_size as u64).to_le_bytes());
            framed.extend_from_slice(&input[5..]);
            let mut out = Vec::with_capacity(uncompressed_size.min(64 * 1024 * 1024));
            let mut cursor = Cursor::new(&framed);
            lzma_rs::lzma_decompress(&mut cursor, &mut out)
                .map_err(|e| format!("LZMA decompress failed: {e}"))?;
            Ok(out)
        }
        2 | 3 => {
            // LZ4 / LZ4HC
            lz4_flex::block::decompress(input, uncompressed_size)
                .map_err(|e| format!("LZ4 decompress failed: {e}"))
        }
        other => Err(format!(
            "unsupported or encrypted compression type ({other}); skipped"
        )),
    }
}

/// Parses an unencrypted UnityFS bundle file into its inner virtual files.
pub fn parse_unityfs(data: &[u8]) -> Result<UnityBundle, String> {
    if !is_unityfs(data) {
        return Err("not a UnityFS archive (missing UnityFS signature)".into());
    }

    // UnityFS headers are Big-Endian.
    let mut r = BinaryReader::new(data, true);
    let _sig = r.read_c_string()?;
    let version = r.read_u32()?;
    let unity_version = r.read_c_string()?;
    let unity_revision = r.read_c_string()?;
    let total_size = r.read_u64()?;
    let compressed_blocks_info_size = r.read_u32()? as usize;
    let uncompressed_blocks_info_size = r.read_u32()? as usize;
    let flags = r.read_u32()?;

    if uncompressed_blocks_info_size > 256 * 1024 * 1024 {
        return Err("blocksInfo size exceeds safety limit (possible encrypted/corrupt bundle)".into());
    }

    // Unity 2019.4+ / version >= 7 aligns header to 16 bytes
    if version >= 7 {
        let rem = r.pos() % 16;
        if rem != 0 {
            r.skip(16 - rem)?;
        }
    }

    let blocks_info_bytes = if (flags & BLOCKS_INFO_AT_END) != 0 {
        let end_pos = (total_size as usize).min(data.len());
        let start = end_pos
            .checked_sub(compressed_blocks_info_size)
            .ok_or_else(|| "invalid blocksInfo end offset".to_string())?;
        &data[start..end_pos]
    } else {
        r.read_bytes(compressed_blocks_info_size)?
    };

    let info_comp = flags & COMP_TYPE_MASK;
    let blocks_info_raw =
        decompress_block(info_comp, blocks_info_bytes, uncompressed_blocks_info_size)?;

    if (flags & BLOCK_INFO_NEED_PADDING_AT_START) != 0 && (flags & BLOCKS_INFO_AT_END) == 0 {
        let rem = r.pos() % 16;
        if rem != 0 {
            r.skip(16 - rem)?;
        }
    }

    // Read blocksInfo directory
    let mut br = BinaryReader::new(&blocks_info_raw, true);
    let _uncompressed_data_hash = br.read_bytes(16)?;
    let block_count = br.read_u32()? as usize;
    if block_count > 1_000_000 {
        return Err(format!("unreasonable block count: {block_count}"));
    }

    struct StorageBlock {
        uncompressed_size: usize,
        compressed_size: usize,
        flags: u16,
    }

    let mut blocks = Vec::with_capacity(block_count.min(4096));
    let mut total_uncompressed: usize = 0;
    for _ in 0..block_count {
        let u_size = br.read_u32()? as usize;
        let c_size = br.read_u32()? as usize;
        let b_flags = br.read_u16()?;
        total_uncompressed = total_uncompressed
            .checked_add(u_size)
            .ok_or_else(|| "bundle uncompressed size overflow".to_string())?;
        blocks.push(StorageBlock {
            uncompressed_size: u_size,
            compressed_size: c_size,
            flags: b_flags,
        });
    }

    // Safety cap to avoid OOM on corrupted headers (2 GB max in-memory bundle)
    if total_uncompressed > 2 * 1024 * 1024 * 1024 {
        return Err(format!(
            "bundle uncompressed size ({total_uncompressed} bytes) exceeds 2 GB safety limit"
        ));
    }

    let node_count = br.read_u32()? as usize;
    if node_count > 100_000 {
        return Err(format!("unreasonable node count: {node_count}"));
    }

    struct RawNode {
        offset: usize,
        size: usize,
        flags: u32,
        path: String,
    }

    let mut raw_nodes = Vec::with_capacity(node_count.min(256));
    for _ in 0..node_count {
        let offset = br.read_u64()? as usize;
        let size = br.read_u64()? as usize;
        let n_flags = br.read_u32()?;
        let path = br.read_c_string()?;
        raw_nodes.push(RawNode {
            offset,
            size,
            flags: n_flags,
            path,
        });
    }

    if (flags & BLOCKS_COMBINED_INFO) == 0 && (flags & BLOCKS_INFO_AT_END) == 0 {
        // Already positioned after blocksInfo; nothing extra needed
    }

    let data_start = r.pos();
    let mut data_cursor = data_start;
    let mut stream = Vec::with_capacity(total_uncompressed.min(64 * 1024 * 1024));

    for block in &blocks {
        let end = data_cursor
            .checked_add(block.compressed_size)
            .ok_or_else(|| "block read overflow".to_string())?;
        if end > data.len() {
            return Err("bundle truncated inside storage blocks".into());
        }
        let slice = &data[data_cursor..end];
        data_cursor = end;
        let comp_type = (block.flags & 0x3F) as u32;
        let decoded = decompress_block(comp_type, slice, block.uncompressed_size)?;
        stream.extend_from_slice(&decoded);
    }

    let mut nodes = Vec::with_capacity(raw_nodes.len());
    for rn in raw_nodes {
        let end = rn
            .offset
            .checked_add(rn.size)
            .ok_or_else(|| "node offset overflow".to_string())?;
        if end > stream.len() {
            continue;
        }
        nodes.push(BundleNode {
            path: rn.path,
            flags: rn.flags,
            data: stream[rn.offset..end].to_vec(),
        });
    }

    Ok(UnityBundle {
        version,
        unity_version,
        unity_revision,
        nodes,
    })
}
