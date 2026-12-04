//! Minimal little-endian byte reader with bounds checks.

use crate::{Error, Result};

pub(crate) struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    end: usize,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0, end: data.len() }
    }

    pub fn pos(&self) -> usize {
        self.pos
    }

    pub fn remaining(&self) -> usize {
        self.end - self.pos
    }

    pub fn is_empty(&self) -> bool {
        self.remaining() == 0
    }

    pub fn bytes(&mut self, len: usize) -> Result<&'a [u8]> {
        if len > self.remaining() {
            return Err(Error::Truncated { at: self.pos, wanted: len });
        }
        let slice = &self.data[self.pos..self.pos + len];
        self.pos += len;
        Ok(slice)
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    pub fn i32(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.bytes(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_le_bytes(self.bytes(2)?.try_into().unwrap()))
    }

    pub fn i16(&mut self) -> Result<i16> {
        Ok(i16::from_le_bytes(self.bytes(2)?.try_into().unwrap()))
    }

    pub fn f32s<const N: usize>(&mut self) -> Result<[f32; N]> {
        let mut out = [0.0; N];
        for v in &mut out {
            *v = self.f32()?;
        }
        Ok(out)
    }

    /// Bytes that must be zero (reserved).
    pub fn zeros(&mut self, len: usize) -> Result<()> {
        let at = self.pos;
        if self.bytes(len)?.iter().any(|&b| b != 0) {
            return Err(Error::Invalid(format!("non-zero reserved bytes at {at}")));
        }
        Ok(())
    }

    /// One-byte boolean (0 or 1).
    pub fn flag(&mut self) -> Result<bool> {
        let at = self.pos;
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            v => Err(Error::Invalid(format!("flag {v} at {at}"))),
        }
    }

    /// True if the next bytes are `tag` followed by NUL.
    pub fn next_is(&self, tag: &str) -> bool {
        let rest = &self.data[self.pos..self.end];
        rest.len() > tag.len() && rest.starts_with(tag.as_bytes()) && rest[tag.len()] == 0
    }

    /// Reads `TAG\0` + u32 absolute end offset, runs `f` limited to that range, checks it was fully read.
    pub fn section<T>(&mut self, tag: &str, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let at = self.pos;
        let name = self.cstr()?;
        if name != tag {
            return Err(Error::BadTag { at, expected: tag.into(), found: name.into() });
        }
        let end = self.u32()? as usize;
        if end < self.pos || end > self.end {
            return Err(Error::Invalid(format!("{tag}: bad end offset {end}")));
        }
        let outer = std::mem::replace(&mut self.end, end);
        let out = f(self)?;
        if self.pos != end {
            return Err(Error::Invalid(format!("{tag}: {} unread bytes", end - self.pos)));
        }
        self.end = outer;
        Ok(out)
    }

    pub fn f32(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.bytes(4)?.try_into().unwrap()))
    }

    /// NUL-terminated ASCII/UTF-8 string.
    pub fn cstr(&mut self) -> Result<&'a str> {
        let rest = &self.data[self.pos..self.end];
        let end = rest
            .iter()
            .position(|&b| b == 0)
            .ok_or(Error::Truncated { at: self.pos, wanted: rest.len() + 1 })?;
        let s = std::str::from_utf8(&rest[..end]).map_err(|_| Error::BadString { at: self.pos })?;
        self.pos += end + 1;
        Ok(s)
    }

    /// u32 length followed by that many UTF-8 bytes (no terminator).
    pub fn len_str(&mut self) -> Result<&'a str> {
        let at = self.pos;
        let len = self.u32()? as usize;
        std::str::from_utf8(self.bytes(len)?).map_err(|_| Error::BadString { at })
    }

    /// Reads a tag such as `TEXV0005` and returns its 4-digit version.
    pub fn tag(&mut self, prefix: &str) -> Result<u32> {
        let at = self.pos;
        let s = self.cstr()?;
        parse_tag(s, prefix).ok_or_else(|| Error::BadTag { at, expected: prefix.to_string(), found: s.to_string() })
    }
}

pub(crate) fn parse_tag(s: &str, prefix: &str) -> Option<u32> {
    let digits = s.strip_prefix(prefix)?;
    (digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().unwrap())
}
