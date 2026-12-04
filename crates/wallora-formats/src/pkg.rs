//! `.pkg` archives (`PKGV00xx`): a table of contents followed by the concatenated files.
//!
//! Layout: version (len-prefixed string), file count (u32), then per file: path (len-prefixed),
//! offset (u32, relative to the end of the table) and size (u32). Same layout for all versions seen
//! (0006, 0013, 0021, 0022, 0023, 0024).

use crate::reader::{parse_tag, Reader};
use crate::{Error, Result};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone)]
pub struct Entry {
    pub path: String,
    pub offset: usize,
    pub size: usize,
}

/// A loaded archive. File data are borrowed from the archive bytes.
#[derive(Debug)]
pub struct Package {
    pub version: u32,
    data: Vec<u8>,
    data_start: usize,
    entries: Vec<Entry>,
    index: HashMap<String, usize>,
}

impl Package {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::from_bytes(std::fs::read(path)?)
    }

    pub fn from_bytes(data: Vec<u8>) -> Result<Self> {
        let mut r = Reader::new(&data);
        let tag = r.len_str()?;
        let version = parse_tag(tag, "PKGV")
            .ok_or_else(|| Error::BadTag { at: 0, expected: "PKGV".into(), found: tag.into() })?;
        let count = r.u32()? as usize;
        let mut entries = Vec::with_capacity(count.min(100_000));
        for _ in 0..count {
            let path = r.len_str()?.to_string();
            let offset = r.u32()? as usize;
            let size = r.u32()? as usize;
            entries.push(Entry { path, offset, size });
        }
        let data_start = r.pos();
        let data_len = data.len() - data_start;
        for e in &entries {
            if e.offset.checked_add(e.size).is_none_or(|end| end > data_len) {
                return Err(Error::Invalid(format!("entry `{}` points outside the archive", e.path)));
            }
        }
        let index = entries.iter().enumerate().map(|(i, e)| (e.path.clone(), i)).collect();
        Ok(Self { version, data, data_start, entries, index })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Contents of a file inside the archive, by its relative path (`materials/a.json`).
    pub fn get(&self, path: &str) -> Option<&[u8]> {
        let e = &self.entries[*self.index.get(path)?];
        let start = self.data_start + e.offset;
        Some(&self.data[start..start + e.size])
    }

    /// True when the entries cover the data area exactly, without gaps or overlaps.
    pub fn is_tightly_packed(&self) -> bool {
        let mut spans: Vec<_> = self.entries.iter().map(|e| (e.offset, e.offset + e.size)).collect();
        spans.sort_unstable();
        let mut pos = 0;
        for (a, z) in spans {
            if a != pos {
                return false;
            }
            pos = z;
        }
        pos == self.data.len() - self.data_start
    }
}
