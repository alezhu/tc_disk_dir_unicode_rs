//! Implementation constants that are not part of the WCX ABI.

/// Default I/O chunk size for file operations (32 KiB).
pub(crate) const CHUNK_SIZE: usize = 32768;

/// UTF-8 Byte Order Mark (BOM): EF BB BF.
pub(crate) const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
