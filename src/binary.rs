/// Bounds-checked binary cursor supporting both Little-Endian and Big-Endian.
pub struct BinaryReader<'a> {
    data: &'a [u8],
    pos: usize,
    big_endian: bool,
}

impl<'a> BinaryReader<'a> {
    pub fn new(data: &'a [u8], big_endian: bool) -> Self {
        Self {
            data,
            pos: 0,
            big_endian,
        }
    }

    pub fn len(&self) -> usize {
        self.data.len()
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn set_big_endian(&mut self, big_endian: bool) {
        self.big_endian = big_endian;
    }

    pub fn is_big_endian(&self) -> bool {
        self.big_endian
    }

    pub fn seek(&mut self, pos: usize) -> Result<(), String> {
        if pos > self.data.len() {
            return Err(format!("seek out of bounds: {pos} > {}", self.data.len()));
        }
        self.pos = pos;
        Ok(())
    }

    pub fn skip(&mut self, count: usize) -> Result<(), String> {
        let next = self
            .pos
            .checked_add(count)
            .ok_or_else(|| "skip overflow".to_string())?;
        self.seek(next)
    }

    pub fn align4(&mut self) -> Result<(), String> {
        let rem = self.pos % 4;
        if rem != 0 {
            self.skip(4 - rem)?;
        }
        Ok(())
    }

    pub fn read_bytes(&mut self, count: usize) -> Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(count)
            .ok_or_else(|| "read_bytes overflow".to_string())?;
        if end > self.data.len() {
            return Err(format!(
                "unexpected EOF: need {count} bytes at {}, len {}",
                self.pos,
                self.data.len()
            ));
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    pub fn read_u8(&mut self) -> Result<u8, String> {
        Ok(self.read_bytes(1)?[0])
    }

    pub fn read_bool(&mut self) -> Result<bool, String> {
        Ok(self.read_u8()? != 0)
    }

    pub fn read_i16(&mut self) -> Result<i16, String> {
        let b: [u8; 2] = self.read_bytes(2)?.try_into().unwrap();
        Ok(if self.big_endian {
            i16::from_be_bytes(b)
        } else {
            i16::from_le_bytes(b)
        })
    }

    pub fn read_u16(&mut self) -> Result<u16, String> {
        let b: [u8; 2] = self.read_bytes(2)?.try_into().unwrap();
        Ok(if self.big_endian {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    pub fn read_i32(&mut self) -> Result<i32, String> {
        let b: [u8; 4] = self.read_bytes(4)?.try_into().unwrap();
        Ok(if self.big_endian {
            i32::from_be_bytes(b)
        } else {
            i32::from_le_bytes(b)
        })
    }

    pub fn read_u32(&mut self) -> Result<u32, String> {
        let b: [u8; 4] = self.read_bytes(4)?.try_into().unwrap();
        Ok(if self.big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    pub fn read_i64(&mut self) -> Result<i64, String> {
        let b: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(if self.big_endian {
            i64::from_be_bytes(b)
        } else {
            i64::from_le_bytes(b)
        })
    }

    pub fn read_u64(&mut self) -> Result<u64, String> {
        let b: [u8; 8] = self.read_bytes(8)?.try_into().unwrap();
        Ok(if self.big_endian {
            u64::from_be_bytes(b)
        } else {
            u64::from_le_bytes(b)
        })
    }

    pub fn read_f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    pub fn read_f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_bits(self.read_u64()?))
    }

    pub fn read_c_string(&mut self) -> Result<String, String> {
        let start = self.pos;
        let max_scan = self.data.len().min(start.saturating_add(4096));
        let mut idx = start;
        while idx < max_scan && self.data[idx] != 0 {
            idx += 1;
        }
        if idx >= self.data.len() || self.data[idx] != 0 {
            return Err(format!("unterminated C string at offset {start}"));
        }
        let s = String::from_utf8_lossy(&self.data[start..idx]).into_owned();
        self.pos = idx + 1;
        Ok(s)
    }

    /// Unity length-prefixed aligned string (`int32 len`, bytes, align4).
    pub fn read_aligned_string(&mut self) -> Result<String, String> {
        let len = self.read_i32()?;
        if len < 0 || (len as usize) > self.remaining() {
            return Err(format!("invalid Unity string length: {len}"));
        }
        let bytes = self.read_bytes(len as usize)?;
        self.align4()?;
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Convert IEEE-754 binary16 (half float) to f32 without external deps.
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) & 0x1) as u32;
    let exp = ((bits >> 10) & 0x1F) as i32;
    let frac = (bits & 0x3FF) as u32;

    if exp == 0 {
        if frac == 0 {
            f32::from_bits(sign << 31)
        } else {
            let mut f = frac;
            let mut e = -14i32;
            while (f & 0x400) == 0 {
                f <<= 1;
                e -= 1;
            }
            f &= 0x3FF;
            let f_exp = ((e + 127) as u32) << 23;
            f32::from_bits((sign << 31) | f_exp | (f << 13))
        }
    } else if exp == 31 {
        if frac == 0 {
            f32::from_bits((sign << 31) | 0x7F80_0000)
        } else {
            f32::from_bits((sign << 31) | 0x7FC0_0000 | (frac << 13))
        }
    } else {
        let f_exp = ((exp - 15 + 127) as u32) << 23;
        f32::from_bits((sign << 31) | f_exp | (frac << 13))
    }
}

pub fn read_u16_le(data: &[u8], offset: usize) -> Option<u16> {
    let b = data.get(offset..offset + 2)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

pub fn read_u32_le(data: &[u8], offset: usize) -> Option<u32> {
    let b = data.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn read_i16_le(data: &[u8], offset: usize) -> Option<i16> {
    let b = data.get(offset..offset + 2)?;
    Some(i16::from_le_bytes([b[0], b[1]]))
}

pub fn read_f32_le(data: &[u8], offset: usize) -> Option<f32> {
    Some(f32::from_bits(read_u32_le(data, offset)?))
}
