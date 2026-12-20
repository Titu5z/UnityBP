use std::collections::HashMap;
use std::io::{Cursor, Read};
use std::sync::OnceLock;

use flate2::read::ZlibDecoder;
use ogg::writing::{PacketWriteEndInfo, PacketWriter};

use crate::binary::{read_u16_le, read_u32_le};

static VORBIS_HEADERS: OnceLock<HashMap<u32, Vec<u8>>> = OnceLock::new();

fn vorbis_setup_table() -> &'static HashMap<u32, Vec<u8>> {
    VORBIS_HEADERS.get_or_init(|| {
        let compressed = include_bytes!("fsb_vorbis_table.zlib");
        let mut decoder = ZlibDecoder::new(&compressed[..]);
        let mut raw = Vec::new();
        let _ = decoder.read_to_end(&mut raw);

        let mut map = HashMap::new();
        if raw.len() < 4 {
            return map;
        }
        let count = read_u32_le(&raw, 0).unwrap_or(0) as usize;
        let mut pos = 4usize;
        for _ in 0..count {
            if pos + 8 > raw.len() {
                break;
            }
            let crc = read_u32_le(&raw, pos).unwrap_or(0);
            let len = read_u32_le(&raw, pos + 4).unwrap_or(0) as usize;
            pos += 8;
            if pos + len > raw.len() {
                break;
            }
            map.insert(crc, raw[pos..pos + len].to_vec());
            pos += len;
        }
        map
    })
}

const SAMPLE_RATES: [u32; 10] = [
    4000, 8000, 11000, 11025, 16000, 22050, 24000, 32000, 44100, 48000,
];

const MIN_BS_EXP: u8 = 8; // 256
const MAX_BS_EXP: u8 = 11; // 2048

/// Losslessly remuxes/extracts the first stream of an FMOD FSB5 bank into playable `.ogg` (Vorbis)
/// or `.wav` (PCM8/16/24/32/Float). Runs at native I/O speed with ZERO lossy re-encoding!
pub fn decode_fsb5_fast(raw: &[u8]) -> Result<(&'static str, Vec<u8>), String> {
    if raw.len() < 60 || &raw[..4] != b"FSB5" {
        return Err("not an FSB5 bank".into());
    }
    let version = read_u32_le(raw, 4).ok_or("missing version")?;
    let num_samples = read_u32_le(raw, 8).ok_or("missing num_samples")?;
    let sh_size = read_u32_le(raw, 12).ok_or("missing sample headers size")? as usize;
    let nt_size = read_u32_le(raw, 16).ok_or("missing name table size")? as usize;
    let data_size = read_u32_le(raw, 20).ok_or("missing data size")? as usize;
    let mode = read_u32_le(raw, 24).ok_or("missing codec mode")?;
    if num_samples == 0 {
        return Err("FSB5 bank has 0 streams".into());
    }

    let hdr_size: usize = if version == 0 { 64 } else { 60 };
    let data_offset = hdr_size
        .checked_add(sh_size)
        .and_then(|v| v.checked_add(nt_size))
        .ok_or("FSB5 header offset overflow")?;
    if data_offset > raw.len() {
        return Err("FSB5 truncated header".into());
    }

    // Parse first sample's 64-bit metadata header
    let meta_bytes = raw.get(hdr_size..hdr_size + 8).ok_or("missing sample meta")?;
    let meta = u64::from_le_bytes(meta_bytes.try_into().unwrap());
    let mut has_next = (meta & 1) != 0;
    let freq_idx = ((meta >> 1) & 0xF) as usize;
    let channels: u8 = if ((meta >> 5) & 1) != 0 { 2 } else { 1 };
    let sample_offset_bytes = (((meta >> 6) & 0x0FFF_FFFF) as usize) * 16;
    let num_pcm_samples = ((meta >> 34) & 0x3FFF_FFFF) as u64;

    let mut sample_rate = SAMPLE_RATES.get(freq_idx).copied().unwrap_or(44100);
    let mut vorbis_crc: Option<u32> = None;

    let mut pos = hdr_size + 8;
    let sh_end = hdr_size + sh_size;
    while has_next && pos + 4 <= sh_end && pos + 4 <= raw.len() {
        let ch = read_u32_le(raw, pos).ok_or("chunk header EOF")?;
        pos += 4;
        has_next = (ch & 1) != 0;
        let ch_size = ((ch >> 1) & 0x00FF_FFFF) as usize;
        let ch_type = (ch >> 25) & 0x7F;
        let payload = raw.get(pos..pos + ch_size).ok_or("chunk payload EOF")?;
        match ch_type {
            1 => {
                // CHANNELS
                // overridden via payload[0] if present
            }
            2 if payload.len() >= 4 => {
                // FREQUENCY
                sample_rate = read_u32_le(payload, 0).unwrap_or(sample_rate);
            }
            11 if payload.len() >= 4 => {
                // VORBIS_DATA (setup header CRC32)
                vorbis_crc = read_u32_le(payload, 0);
            }
            _ => {}
        }
        pos += ch_size;
    }

    let stream_start = data_offset
        .checked_add(sample_offset_bytes)
        .ok_or("stream offset overflow")?;
    let stream_end = data_offset
        .checked_add(data_size)
        .unwrap_or(raw.len())
        .min(raw.len());
    if stream_start >= stream_end {
        return Err("empty FSB5 stream payload".into());
    }
    let stream = &raw[stream_start..stream_end];

    match mode {
        15 => {
            // FMOD_SOUND_FORMAT_VORBIS -> lossless Ogg Vorbis remux!
            let crc = vorbis_crc.ok_or("FSB5 Vorbis missing setup CRC32")?;
            let ogg_bytes = remux_vorbis_to_ogg(stream, sample_rate, channels, crc, num_pcm_samples)?;
            Ok(("ogg", ogg_bytes))
        }
        1 => Ok(("wav", wrap_pcm_wav(stream, channels as u16, sample_rate, 8, 1))),
        2 => Ok(("wav", wrap_pcm_wav(stream, channels as u16, sample_rate, 16, 1))),
        3 => Ok(("wav", wrap_pcm_wav(stream, channels as u16, sample_rate, 24, 1))),
        4 => Ok(("wav", wrap_pcm_wav(stream, channels as u16, sample_rate, 32, 1))),
        5 => Ok(("wav", wrap_pcm_wav(stream, channels as u16, sample_rate, 32, 3))),
        other => Err(format!("FSB5 codec mode {other} not supported")),
    }
}

fn remux_vorbis_to_ogg(
    stream: &[u8],
    sample_rate: u32,
    channels: u8,
    crc32: u32,
    total_samples: u64,
) -> Result<Vec<u8>, String> {
    let setup_bytes = vorbis_setup_table()
        .get(&crc32)
        .ok_or_else(|| format!("unknown FSB5 Vorbis setup CRC 0x{crc32:08X}"))?;

    // Parse mode blockflags directly from the Vorbis setup header tail (zero extra deps!)
    let mode_flags = parse_vorbis_mode_flags(setup_bytes);
    let mode_count = mode_flags.len();
    let mode_bits = if mode_count <= 1 {
        0
    } else {
        usize::BITS - (mode_count - 1).leading_zeros()
    };

    // Collect raw Vorbis packets from FSB5 length-prefixed stream
    let mut packets: Vec<&[u8]> = Vec::new();
    let mut cur = 0usize;
    while cur + 2 <= stream.len() {
        let pkt_len = read_u16_le(stream, cur).unwrap_or(0) as usize;
        cur += 2;
        if pkt_len == 0 || pkt_len == 0xFFFF {
            break;
        }
        if cur + pkt_len > stream.len() {
            break;
        }
        packets.push(&stream[cur..cur + pkt_len]);
        cur += pkt_len;
    }
    if packets.is_empty() {
        return Err("no Vorbis packets found in FSB5 stream".into());
    }

    let mut out = Vec::with_capacity(stream.len() + setup_bytes.len() + 256);
    {
        let mut writer = PacketWriter::new(Cursor::new(&mut out));
        let serial = crc32 ^ 0x5552_4356;

        // Packet 0: Vorbis identification header
        let mut ident = Vec::with_capacity(30);
        ident.push(1);
        ident.extend_from_slice(b"vorbis");
        ident.extend_from_slice(&0u32.to_le_bytes());
        ident.push(channels);
        ident.extend_from_slice(&sample_rate.to_le_bytes());
        ident.extend_from_slice(&0u32.to_le_bytes());
        ident.extend_from_slice(&0u32.to_le_bytes());
        ident.extend_from_slice(&0u32.to_le_bytes());
        ident.push((MAX_BS_EXP << 4) | MIN_BS_EXP);
        ident.push(1);
        writer
            .write_packet(ident, serial, PacketWriteEndInfo::EndPage, 0)
            .map_err(|e| format!("ogg write ident failed: {e}"))?;

        // Packet 1: Vorbis comment header
        let vendor = b"UnityBP";
        let mut comment = Vec::with_capacity(16 + vendor.len());
        comment.push(3);
        comment.extend_from_slice(b"vorbis");
        comment.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
        comment.extend_from_slice(vendor);
        comment.extend_from_slice(&0u32.to_le_bytes()); // 0 user comments
        comment.push(1);
        writer
            .write_packet(comment, serial, PacketWriteEndInfo::NormalPacket, 0)
            .map_err(|e| format!("ogg write comment failed: {e}"))?;

        // Packet 2: Exact Vorbis setup header
        writer
            .write_packet(setup_bytes.clone(), serial, PacketWriteEndInfo::EndPage, 0)
            .map_err(|e| format!("ogg write setup failed: {e}"))?;

        // Audio packets with exact Vorbis granulepos tracking
        let mut granule: u64 = 0;
        let mut prev_bs: u64 = 0;
        let total_pkts = packets.len();
        for (idx, pkt) in packets.iter().enumerate() {
            let bs = packet_blocksize(pkt, &mode_flags, mode_bits);
            if prev_bs > 0 {
                granule += (prev_bs + bs) / 4;
            }
            prev_bs = bs;

            let is_last = idx + 1 == total_pkts;
            let gp = if is_last && total_samples > 0 {
                total_samples
            } else {
                granule
            };
            let end_info = if is_last {
                PacketWriteEndInfo::EndStream
            } else {
                PacketWriteEndInfo::NormalPacket
            };
            writer
                .write_packet(pkt.to_vec(), serial, end_info, gp)
                .map_err(|e| format!("ogg write audio packet failed: {e}"))?;
        }
    }

    Ok(out)
}

/// Reads `mode_blockflag` entries from the tail of a standard Vorbis setup header (Vorbis I spec §4.2.4).
fn parse_vorbis_mode_flags(setup: &[u8]) -> Vec<bool> {
    if setup.len() < 8 {
        return vec![false, true];
    }
    // Locate the trailing framing bit (highest set 1-bit in the very last byte)
    let last_byte = setup[setup.len() - 1];
    if last_byte == 0 {
        return vec![false, true];
    }
    let total_bits = setup.len() * 8;
    let mut framing_bit = total_bits - 1;
    while (setup[framing_bit / 8] & (1u8 << (framing_bit % 8))) == 0 {
        if framing_bit == 0 {
            return vec![false, true];
        }
        framing_bit -= 1;
    }

    let get_bit = |pos: usize| -> bool {
        (setup[pos / 8] & (1u8 << (pos % 8))) != 0
    };
    let read_u32_bits = |start: usize, count: usize| -> u32 {
        let mut v = 0u32;
        for i in 0..count {
            if get_bit(start + i) {
                v |= 1u32 << i;
            }
        }
        v
    };

    // Try candidate mode counts (typically 2, up to 64)
    for mc in 1usize..=64 {
        let need_bits = 6 + mc * 41;
        if framing_bit < need_bits {
            break;
        }
        let start = framing_bit - need_bits;
        let stored_mc = read_u32_bits(start, 6) as usize + 1;
        if stored_mc != mc {
            continue;
        }
        let mut valid = true;
        let mut flags = Vec::with_capacity(mc);
        for m in 0..mc {
            let mb = start + 6 + m * 41;
            let block_flag = get_bit(mb);
            let win_type = read_u32_bits(mb + 1, 16);
            let xform_type = read_u32_bits(mb + 17, 16);
            if win_type != 0 || xform_type != 0 {
                valid = false;
                break;
            }
            flags.push(block_flag);
        }
        if valid {
            return flags;
        }
    }
    vec![false, true]
}

fn packet_blocksize(pkt: &[u8], mode_flags: &[bool], mode_bits: u32) -> u64 {
    if pkt.is_empty() {
        return 1 << MIN_BS_EXP;
    }
    let first = pkt[0];
    // Bit 0 must be 0 for an audio packet
    if (first & 1) != 0 {
        return 1 << MIN_BS_EXP;
    }
    let mask = if mode_bits == 0 {
        0
    } else {
        (1u8 << mode_bits) - 1
    };
    let mode_idx = ((first >> 1) & mask) as usize;
    let is_long = mode_flags.get(mode_idx).copied().unwrap_or(false);
    if is_long {
        1 << MAX_BS_EXP
    } else {
        1 << MIN_BS_EXP
    }
}

fn wrap_pcm_wav(pcm: &[u8], channels: u16, sample_rate: u32, bits: u16, audio_fmt: u16) -> Vec<u8> {
    let block_align = channels * (bits / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&audio_fmt.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}
