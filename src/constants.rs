/// Default I/O chunk size for file operations (32 KiB).
pub(crate) const CHUNK_SIZE: usize = 32768;

/// UTF-8 Byte Order Mark (BOM): EF BB BF.
pub(crate) const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

/// Windows FILE_ATTRIBUTE_DIRECTORY constant (0x10).
pub(crate) const FILE_ATTRIBUTE_DIRECTORY: i32 = 0x10;
