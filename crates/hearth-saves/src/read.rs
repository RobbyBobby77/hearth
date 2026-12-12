//! Bounds-checked little-endian reader. Every method fails instead of panicking
//! when the buffer ends early or a length is absurd.

use crate::SaveError;

const MAX_BLOCK: usize = 16 * 1024 * 1024;
const MAX_STRING: usize = 64 * 1024;

pub struct R<'a> {
    data: &'a [u8],
    pub pos: usize,
}

impl<'a> R<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    pub fn u8(&mut self) -> Result<u8, SaveError> {
        Ok(self.take(1)?[0])
    }

    pub fn u16(&mut self) -> Result<u16, SaveError> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    pub fn u32(&mut self) -> Result<u32, SaveError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    pub fn u64(&mut self) -> Result<u64, SaveError> {
        let b = self.take(8)?;
        let mut bytes = [0u8; 8];
        bytes.copy_from_slice(b);
        Ok(u64::from_le_bytes(bytes))
    }

    pub fn f32(&mut self) -> Result<f32, SaveError> {
        Ok(f32::from_le_bytes(self.u32()?.to_le_bytes()))
    }

    /// `u16` byte length, then that many bytes, decoded as UTF-8.
    ///
    /// UESP calls these `wstring`s. Wrye Bash `unpack_str16` and MO2
    /// `FileWrapper::read<QString>` for `TYPE_WSTRING` both treat the length as
    /// a byte count and the payload as UTF-8, not UTF-16.
    pub fn wstr(&mut self) -> Result<String, SaveError> {
        let len = self.u16()? as usize;
        self.str_bytes(len)
    }

    /// `u8` length, then that many bytes. Oblivion bzstrings include a trailing NUL.
    pub fn str8(&mut self) -> Result<String, SaveError> {
        let len = self.u8()? as usize;
        self.str_bytes(len)
    }

    /// Fallout 3 / New Vegas: `u32` then a `|` byte.
    pub fn delim_u32(&mut self) -> Result<u32, SaveError> {
        let value = self.u32()?;
        self.pipe()?;
        Ok(value)
    }

    /// Fallout 3 / New Vegas: one byte then a `|` byte.
    pub fn delim_u8(&mut self) -> Result<u8, SaveError> {
        let value = self.u8()?;
        self.pipe()?;
        Ok(value)
    }

    /// Fallout 3 / New Vegas: `u16` length, `|`, bytes, `|`.
    pub fn delim_wstr(&mut self) -> Result<String, SaveError> {
        let len = self.u16()? as usize;
        self.pipe()?;
        let text = self.str_bytes(len)?;
        self.pipe()?;
        Ok(text)
    }

    pub fn expect(&mut self, magic: &[u8]) -> Result<(), SaveError> {
        let got = self.take(magic.len())?;
        if got == magic { Ok(()) } else { Err(SaveError::Magic) }
    }

    pub fn take(&mut self, n: usize) -> Result<&'a [u8], SaveError> {
        if n > MAX_BLOCK {
            return Err(SaveError::Bad("block is larger than a save header can be".into()));
        }
        let end = self.pos.checked_add(n).ok_or(SaveError::Truncated)?;
        if end > self.data.len() {
            return Err(SaveError::Truncated);
        }
        let slice = &self.data[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// Up to `n` bytes, fewer when the buffer ends first. For a compressed
    /// payload that is only partly read from disk and only partly decoded.
    pub fn take_up_to(&mut self, n: usize) -> &'a [u8] {
        let end = self.pos.saturating_add(n).min(self.data.len());
        let slice = &self.data[self.pos.min(end)..end];
        self.pos = self.pos.max(end);
        slice
    }

    fn str_bytes(&mut self, len: usize) -> Result<String, SaveError> {
        if len > MAX_STRING {
            return Err(SaveError::Bad("string is larger than a save header can be".into()));
        }
        let bytes = self.take(len)?;
        let end = bytes.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        let text = String::from_utf8_lossy(&bytes[..end]).replace(['\n', '\r'], " ");
        Ok(text.trim().to_string())
    }

    fn pipe(&mut self) -> Result<(), SaveError> {
        let byte = self.u8()?;
        if byte == b'|' {
            Ok(())
        } else {
            Err(SaveError::Bad("missing '|' between Fallout 3 save fields".into()))
        }
    }
}
