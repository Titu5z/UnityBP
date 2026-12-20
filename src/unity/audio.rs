use crate::binary::BinaryReader;
use crate::unity::fsb5::decode_fsb5_fast;
use crate::unity::texture::ResourceResolver;

#[derive(Debug)]
#[allow(dead_code)]
pub struct ExportedAudio {
    pub name: String,
    pub extension: &'static str,
    pub bytes: Vec<u8>,
    pub channels: i32,
    pub frequency: i32,
    pub length_secs: f32,
}

/// Extracts Unity AudioClip (ClassID 83) inline or `.resource`-streamed data.
/// Automatically decodes FMOD FSB5 banks (Vorbis -> `.ogg`, PCM -> `.wav`).
pub fn extract_audio_clip(
    data: &[u8],
    big_endian: bool,
    resolver: ResourceResolver<'_>,
) -> Result<ExportedAudio, String> {
    let mut r = BinaryReader::new(data, big_endian);
    let name = r.read_aligned_string()?;
    let _load_type = r.read_i32()?;
    let channels = r.read_i32()?;
    let frequency = r.read_i32()?;
    let bits_per_sample = r.read_i32()?;
    let length_secs = r.read_f32()?;
    let _is_tracker_format = r.read_bool()?;
    let _ambisonic = r.read_bool()?;
    r.align4()?;
    let _subsound_index = r.read_i32()?;
    let _preload_audio_data = r.read_bool()?;
    let _load_in_background = r.read_bool()?;
    let _legacy_3d = r.read_bool()?;
    r.align4()?;

    // m_Resource (StreamedResource): source (string), offset (u64), size (u64)
    let source = r.read_aligned_string().unwrap_or_default();
    let offset = r.read_u64().unwrap_or(0);
    let size = r.read_u64().unwrap_or(0);

    let compression_format = r.read_i32().unwrap_or(-1);

    let raw = if size > 0 && !source.is_empty() {
        resolver(&source, offset, size).ok_or_else(|| {
            format!("AudioClip '{name}': missing streamed resource '{source}'")
        })?
    } else if r.remaining() > 0 {
        r.read_bytes(r.remaining())?.to_vec()
    } else {
        return Err(format!("AudioClip '{name}': no audio payload found"));
    };

    if raw.len() < 4 {
        return Err(format!("AudioClip '{name}': empty audio payload"));
    }

    // Detect container signature, decode FSB5 to OGG/WAV, or wrap uncompressed PCM as WAV.
    let (ext, payload) = if raw.starts_with(b"RIFF") {
        ("wav", raw)
    } else if raw.starts_with(b"OggS") {
        ("ogg", raw)
    } else if raw.starts_with(b"ID3") || (raw[0] == 0xFF && (raw[1] & 0xE0) == 0xE0) {
        ("mp3", raw)
    } else if raw.starts_with(b"FSB5") {
        match decode_fsb5_fast(&raw) {
            Ok((dext, dbytes)) => (dext, dbytes),
            Err(_) => ("fsb", raw),
        }
    } else if compression_format == 0 && channels > 0 && frequency > 0 && bits_per_sample > 0 {
        (
            "wav",
            wrap_pcm_as_wav(&raw, channels as u16, frequency as u32, bits_per_sample as u16),
        )
    } else {
        ("audio.bin", raw)
    };

    Ok(ExportedAudio {
        name,
        extension: ext,
        bytes: payload,
        channels,
        frequency,
        length_secs,
    })
}

fn wrap_pcm_as_wav(pcm: &[u8], channels: u16, sample_rate: u32, bits_per_sample: u16) -> Vec<u8> {
    let block_align = channels * (bits_per_sample / 8);
    let byte_rate = sample_rate * block_align as u32;
    let data_len = pcm.len() as u32;
    let mut out = Vec::with_capacity(44 + pcm.len());
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // PCM chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM format = 1
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    out.extend_from_slice(pcm);
    out
}
