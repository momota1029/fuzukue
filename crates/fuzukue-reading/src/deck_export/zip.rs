//! Store-only ZIP32 with deterministic dates. Paths are generated internally.
use super::crc32;
use anyhow::{ensure, Result};

#[derive(Default)]
pub(super) struct Zip {
    files: Vec<u8>,
    directory: Vec<u8>,
    count: u16,
}

impl Zip {
    pub fn add(&mut self, path: &str, body: &[u8]) -> Result<()> {
        let offset = u32::try_from(self.files.len())?;
        let size = u32::try_from(body.len())?;
        let len = u16::try_from(path.len())?;
        self.count = self
            .count
            .checked_add(1)
            .ok_or_else(|| anyhow::anyhow!("ZIP32 file limit"))?;
        let crc = crc32(body);
        self.files.extend(b"PK\x03\x04");
        self.directory.extend(b"PK\x01\x02\x14\x00");
        for buf in [&mut self.files, &mut self.directory] {
            // Version needed, flags, method, time, 1980-01-01.
            buf.extend([20, 0, 0, 0, 0, 0, 0, 0, 33, 0]);
            for v in [crc, size, size] {
                buf.extend(v.to_le_bytes());
            }
            buf.extend(len.to_le_bytes());
            buf.extend([0; 2]);
        }
        self.files.extend(path.as_bytes());
        self.files.extend(body);
        self.directory.extend([0; 10]);
        self.directory.extend(offset.to_le_bytes());
        self.directory.extend(path.as_bytes());
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        ensure!(
            self.files.len() + self.directory.len() < u32::MAX as usize && self.count < u16::MAX,
            "ZIP32 limit"
        );
        let offset = self.files.len() as u32;
        self.files.extend(&self.directory);
        self.files.extend(b"PK\x05\x06");
        self.files.extend([0; 4]);
        self.files.extend(self.count.to_le_bytes());
        self.files.extend(self.count.to_le_bytes());
        self.files
            .extend((self.directory.len() as u32).to_le_bytes());
        self.files.extend(offset.to_le_bytes());
        self.files.extend([0; 2]);
        Ok(self.files)
    }
}
