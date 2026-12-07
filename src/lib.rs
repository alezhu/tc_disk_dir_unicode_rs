//! Rust port of "diskdir" WCX plugin (Christian Ghisler) for Total Commander.
//! Has ANSI exports (like original) and Unicode exports (*W, interface 2.20+).
//!
//! Archive format — text file (CRLF):
//!   [optional first line without TAB: source directory, e.g. "C:\"]
//!   name<TAB>size<TAB>year.month.day<TAB>hours:minutes.seconds
//! Directory names end with '\'.
//! Encoding: ANSI (system code page). If file starts with UTF-8 BOM,
//! reads as UTF-8; PackFiles(W) writes UTF-8+BOM only if names contain
//! characters not representable in ANSI.
//!
//! Structure:
//! - `wcxhead`  — ABI declarations (structs, constants, callbacks);
//! - `constants` — implementation constants that are not part of the ABI;
//! - `exports`  — extern function implementations, pointer marshaling only;
//! - `archive`  — archive reading, headers, file extraction;
//! - `pack`     — packing directory into archive;
//! - `dos_time` — DOS time <-> SYSTEMTIME/FILETIME;
//! - `encoding` — ANSI/UTF-16/UTF-8 and C-strings;
//! - `fs`       — filesystem operations abstraction;
//! - `logging`  — optional diagnostic logging (controlled by `DISKDIR_LOG`);
//! - `temp_file` — unique temporary files next to their final destination.

#![allow(non_snake_case, clippy::missing_safety_doc)]

// This plugin is Windows-only (Total Commander WCX interface). Fail early with
// a clear message if someone tries to build for a non-Windows target.
#[cfg(not(target_os = "windows"))]
compile_error!("tc_disk_dir_unicode is a Windows-only WCX plugin for Total Commander. It requires target_os = \"windows\".");

mod archive;
mod constants;
mod dos_time;
mod encoding;
mod exports;
mod fs;
mod logging;
mod pack;
mod temp_file;
#[allow(dead_code)]
mod wcxhead;

#[cfg(test)]
mod integration_tests {
    use crate::archive::{close, open_real};
    use crate::fs::{Fs, RealFs};
    use crate::logging::{init, reset_for_test};
    use crate::pack::pack_files;
    use serial_test::serial;
    use std::fs;
    use std::io::Read;
    use tempfile::TempDir;

    /// Create a temporary test archive with valid diskdir format.
    fn create_test_archive(dir: &TempDir) -> std::path::PathBuf {
        let archive_path = dir.path().join("test.txt");
        let content = "test.txt\t123\t2024.01.15\t12:30:45\r\ndir1\\\t0\t2024.01.15\t12:31:00\r\n";
        fs::write(&archive_path, content).unwrap();
        archive_path
    }

    /// Create a temporary source directory with test files for packing.
    fn create_test_source_dir(dir: &TempDir) -> std::path::PathBuf {
        let src_dir = dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        // Create file1.txt
        let file1 = src_dir.join("file1.txt");
        fs::write(&file1, "content of file1").unwrap();

        // Create dir1/
        let dir1 = src_dir.join("dir1");
        fs::create_dir_all(&dir1).unwrap();

        // Create file2.txt
        let file2 = src_dir.join("file2.txt");
        fs::write(&file2, "content of file2").unwrap();

        src_dir
    }

    /// Get the log file path.
    fn log_path() -> std::path::PathBuf {
        std::path::PathBuf::from(std::env::var("TEMP").unwrap_or_else(|_| ".".to_string()))
            .join("diskdir.log")
    }

    /// Read log file content, return empty string if not exists.
    fn read_log() -> String {
        fs::read_to_string(log_path()).unwrap_or_default()
    }

    /// Clear log file if exists.
    fn clear_log() {
        let _ = fs::remove_file(log_path());
    }

    #[test]
    #[serial]
    fn test_open_with_logging() {
        // Reset logger for clean test state
        reset_for_test();
        // Enable logging
        std::env::set_var("DISKDIR_LOG", "1");
        clear_log();

        let temp_dir = TempDir::new().unwrap();
        let test_file = create_test_archive(&temp_dir);

        // Initialize logger
        init();

        println!("Testing open() with logging enabled...");
        println!("Test file: {}", test_file.display());

        let mut open_result = 0;
        let handle = open_real(test_file.to_string_lossy().to_string(), &mut open_result);

        assert_ne!(
            handle, 0,
            "Failed to open archive, open_result={}",
            open_result
        );
        println!(
            "SUCCESS: Archive opened, handle={}, open_result={}",
            handle, open_result
        );

        // Close the archive
        close(handle);
        println!("Archive closed.");

        // Check log file
        let log_path = log_path();
        println!("\nLog file: {}", log_path.display());
        assert!(log_path.exists(), "Log file not found!");

        let content = read_log();
        println!("Log content:\n{}", content);

        // Verify log contains expected entries
        assert!(
            content.contains("session started"),
            "Log missing session start"
        );
        assert!(content.contains("open:"), "Log missing open entries");
    }

    #[test]
    #[serial]
    fn test_pack_with_logging() {
        // Reset logger for clean test state
        reset_for_test();
        // Enable logging
        std::env::set_var("DISKDIR_LOG", "1");
        clear_log();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = create_test_source_dir(&temp_dir);
        let packed_file = temp_dir.path().join("packed_test.txt");

        println!("Testing pack_files() with logging enabled...");

        let items = vec![
            "file1.txt".to_string(),
            "dir1\\".to_string(),
            "file2.txt".to_string(),
        ];
        // Ensure src_dir ends with backslash for proper path concatenation in pack_files
        let mut src_dir_str = src_dir.to_string_lossy().to_string();
        if !src_dir_str.ends_with('\\') {
            src_dir_str.push('\\');
        }

        // Initialize logger
        init();

        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src_dir_str,
            &items,
        );
        assert_eq!(result, 0, "pack_files failed with code {}", result);
        println!("SUCCESS: Archive packed, result={}", result);

        // Verify archive was created and has correct content
        assert!(packed_file.exists(), "Packed archive not created");
        let content = fs::read_to_string(&packed_file).unwrap();
        println!("Archive content:\n{}", content);
        assert!(content.contains("file1.txt"));
        assert!(content.contains("dir1\\"));
        assert!(content.contains("file2.txt"));

        // Check log file
        let log_path = log_path();
        println!("\nLog file: {}", log_path.display());
        assert!(log_path.exists(), "Log file not found!");

        let content = read_log();
        println!("Log content:\n{}", content);

        // Verify log contains expected entries
        assert!(
            content.contains("pack_files:"),
            "Log missing pack_files entries"
        );
    }

    /// Regression test: switching the catalog from ANSI to UTF-8 must re-read
    /// the lines already written to the ANSI file as raw bytes and decode them
    /// through the system code page. Cyrillic names in cp1251 are not valid
    /// UTF-8, so reading them with `BufRead::lines()` used to fail and packing
    /// returned E_EWRITE; names whose bytes happened to be valid UTF-8 were
    /// stored undecoded.
    #[test]
    #[serial]
    fn test_pack_switch_to_utf8_keeps_ansi_and_non_ansi_names() {
        use crate::archive::with_archive;
        use crate::encoding::{ansi_representable, string_to_ansi};

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        // On a code page where the Cyrillic name is representable (cp1251),
        // the switch happens at the emoji. On a non-Cyrillic code page it
        // happens earlier, so add an ANSI-representable non-ASCII name first:
        // the ANSI file then already contains non-UTF-8 bytes on any system.
        let anchor = ["é.txt", "ä.txt", "ñ.txt", "Я.txt", "Ω.txt", "中.txt"]
            .into_iter()
            .find(|name| {
                ansi_representable(name) && string_to_ansi(name).iter().any(|&b| b >= 0x80)
            });
        let mut items = Vec::new();
        if let Some(anchor) = anchor {
            items.push(anchor.to_string());
        }
        items.push("Привет.txt".to_string());
        items.push("😀.txt".to_string());
        for item in &items {
            fs::write(src_dir.join(item), b"data").unwrap();
        }

        let src = format!("{}\\", src_dir.to_string_lossy());
        let packed_file = temp_dir.path().join("catalog.txt");
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );

        assert_eq!(result, 0, "pack_files failed with code {result}");
        let raw = fs::read(&packed_file).unwrap();
        assert!(
            raw.starts_with(&[0xEF, 0xBB, 0xBF]),
            "catalog with a non-ANSI name must be UTF-8 with BOM"
        );

        let mut open_result = 0;
        let handle = open_real(packed_file.to_string_lossy().into_owned(), &mut open_result);
        assert_ne!(handle, 0, "open failed with {open_result}");
        let names = with_archive(handle, |ar| {
            let mut names = Vec::new();
            while let Ok(entry) = ar.next_entry() {
                names.push(entry.file_name);
            }
            names
        })
        .unwrap();
        close(handle);

        assert!(
            names.iter().any(|n| n == "Привет.txt"),
            "Cyrillic name must be read back correctly, got {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "😀.txt"),
            "emoji name must be read back correctly, got {names:?}"
        );
    }

    #[test]
    #[serial]
    fn test_open_rejects_oversized_line() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let archive_path = temp_dir.path().join("huge.txt");
        // A single line larger than the parser's cap, with no newline.
        fs::write(&archive_path, vec![b'A'; 512 * 1024]).unwrap();

        let mut open_result = 0;
        let handle = open_real(archive_path.to_string_lossy().to_string(), &mut open_result);

        assert_eq!(handle, 0, "oversized archive must be rejected");
        assert_eq!(open_result, crate::wcxhead::E_UNKNOWN_FORMAT);
    }

    /// Records names passed to the pack progress callback.
    static PROGRESS_NAMES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    unsafe extern "system" fn record_progress(name: *mut u8, _size: i32) -> i32 {
        if !name.is_null() {
            PROGRESS_NAMES
                .lock()
                .unwrap()
                .push(crate::encoding::cstr(name));
        }
        1
    }

    #[test]
    #[serial]
    fn test_pack_progress_receives_full_relative_path() {
        use crate::pack::set_process_data;

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        let nested = src_dir.join("sub");
        fs::create_dir_all(&nested).unwrap();
        fs::write(nested.join("file.txt"), b"data").unwrap();

        let mut src_dir_str = src_dir.to_string_lossy().to_string();
        if !src_dir_str.ends_with('\\') {
            src_dir_str.push('\\');
        }
        let packed_file = temp_dir.path().join("packed.txt");
        let items = vec!["sub\\".to_string(), "sub\\file.txt".to_string()];

        PROGRESS_NAMES.lock().unwrap().clear();
        set_process_data(Some(record_progress));
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src_dir_str,
            &items,
        );
        set_process_data(None);

        assert_eq!(result, 0, "pack_files failed with code {}", result);
        let names = PROGRESS_NAMES.lock().unwrap().clone();
        assert!(
            names.iter().any(|n| n == "sub\\file.txt"),
            "progress callback must receive the full relative path, got {names:?}"
        );
        assert!(
            !names.iter().any(|n| n == "file.txt"),
            "progress callback must not receive a truncated basename, got {names:?}"
        );
    }

    #[test]
    #[serial]
    fn test_pack_empty_items_returns_no_files() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let packed_file = temp_dir.path().join("empty.txt");
        let src = format!("{}\\", temp_dir.path().join("src").to_string_lossy());

        let result = pack_files(&RealFs, packed_file.to_string_lossy().as_ref(), &src, &[]);

        assert_eq!(
            result,
            crate::wcxhead::E_NO_FILES,
            "empty item list must return E_NO_FILES"
        );
        assert!(
            !packed_file.exists(),
            "archive must not be created when there are no items"
        );
    }

    #[test]
    #[serial]
    fn test_pack_replaces_existing_catalog() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("file.txt"), b"data").unwrap();

        let src = format!("{}\\", src_dir.to_string_lossy());
        let packed_file = temp_dir.path().join("catalog.txt");
        // TC may pass an existing catalog that the user agreed to replace.
        fs::write(&packed_file, b"stale catalog\r\n").unwrap();

        let items = vec!["file.txt".to_string()];
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );

        assert_eq!(result, 0, "pack_files failed with code {}", result);
        let content = fs::read_to_string(&packed_file).unwrap();
        assert!(
            content.contains("file.txt\t4\t"),
            "existing catalog must be replaced, got {content:?}"
        );
        assert!(
            !content.contains("stale catalog"),
            "old catalog content must not survive, got {content:?}"
        );
    }

    /// The catalog is written to a temporary file next to the destination and
    /// then renamed, so a destination folder deeper than `MAX_PATH` exercises
    /// temporary file creation and the final rename on a long path.
    #[test]
    #[serial]
    fn test_pack_into_folder_beyond_max_path() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("file.txt"), b"data").unwrap();

        let mut target_dir = temp_dir.path().to_path_buf();
        while target_dir.as_os_str().len() <= 260 {
            target_dir.push("segment-longer-than-14");
        }
        RealFs.create_dir_all(&target_dir).unwrap();
        let packed_file = target_dir.join("catalog.txt");

        let src = format!("{}\\", src_dir.to_string_lossy());
        let items = vec!["file.txt".to_string()];
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );
        assert_eq!(result, 0, "pack_files failed with code {result}");

        // Read the catalog through RealFs: plain std::fs would fail here in a
        // process that is not long-path aware.
        let mut content = String::new();
        RealFs
            .open_read(&packed_file)
            .unwrap()
            .read_to_string(&mut content)
            .unwrap();
        assert!(
            content.contains("file.txt\t4\t"),
            "unexpected catalog content: {content:?}"
        );
    }

    #[test]
    #[serial]
    fn test_pack_all_items_unavailable_keeps_existing_catalog() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();

        let src = format!("{}\\", src_dir.to_string_lossy());
        let packed_file = temp_dir.path().join("catalog.txt");
        let previous = b"previous catalog\r\n";
        fs::write(&packed_file, previous).unwrap();

        // Every item disappeared before packing: no entry can be added.
        let items = vec!["missing.txt".to_string(), "also_missing.txt".to_string()];
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );

        assert_eq!(result, crate::wcxhead::E_NO_FILES);
        assert_eq!(
            fs::read(&packed_file).unwrap(),
            previous,
            "a catalog with no entries must not replace the existing one"
        );
        let leftovers: Vec<_> = fs::read_dir(temp_dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );
    }

    #[test]
    #[serial]
    fn test_pack_skips_unavailable_items_and_keeps_the_rest() {
        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("file.txt"), b"data").unwrap();

        let src = format!("{}\\", src_dir.to_string_lossy());
        let packed_file = temp_dir.path().join("catalog.txt");

        let items = vec!["missing.txt".to_string(), "file.txt".to_string()];
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );

        assert_eq!(result, 0, "pack_files failed with code {}", result);
        let content = fs::read_to_string(&packed_file).unwrap();
        assert!(
            content.contains("file.txt\t4\t"),
            "available items must still be packed, got {content:?}"
        );
        assert!(
            !content.contains("missing.txt"),
            "unavailable items must be skipped, got {content:?}"
        );
    }

    /// Always cancels packing, emulating the Cancel button in TC.
    unsafe extern "system" fn cancel_progress(_name: *mut u8, _size: i32) -> i32 {
        0
    }

    #[test]
    #[serial]
    fn test_pack_cancel_keeps_existing_catalog() {
        use crate::pack::set_process_data;

        std::env::remove_var("DISKDIR_LOG");
        reset_for_test();

        let temp_dir = TempDir::new().unwrap();
        let src_dir = temp_dir.path().join("src");
        fs::create_dir_all(&src_dir).unwrap();
        fs::write(src_dir.join("file.txt"), b"data").unwrap();

        let src = format!("{}\\", src_dir.to_string_lossy());
        let packed_file = temp_dir.path().join("catalog.txt");
        let previous = b"previous catalog\r\n";
        fs::write(&packed_file, previous).unwrap();

        let items = vec!["file.txt".to_string()];
        set_process_data(Some(cancel_progress));
        let result = pack_files(
            &RealFs,
            packed_file.to_string_lossy().as_ref(),
            &src,
            &items,
        );
        set_process_data(None);

        assert_eq!(result, crate::wcxhead::E_EABORTED);
        assert_eq!(
            fs::read(&packed_file).unwrap(),
            previous,
            "cancelled packing must leave the existing catalog untouched"
        );
        // No temporary archive may be left behind.
        let leftovers: Vec<_> = fs::read_dir(temp_dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temporary files left behind: {leftovers:?}"
        );
    }

    #[test]
    #[serial]
    fn test_no_logging_without_env_var() {
        // Ensure logging is disabled
        std::env::remove_var("DISKDIR_LOG");
        clear_log();

        let temp_dir = TempDir::new().unwrap();
        let test_file = create_test_archive(&temp_dir);

        // Initialize logger (should not create log file)
        init();

        println!("Testing open() WITHOUT logging enabled...");
        println!("Test file: {}", test_file.display());

        let mut open_result = 0;
        let handle = open_real(test_file.to_string_lossy().to_string(), &mut open_result);

        assert_ne!(
            handle, 0,
            "Failed to open archive, open_result={}",
            open_result
        );
        println!(
            "SUCCESS: Archive opened, handle={}, open_result={}",
            handle, open_result
        );

        // Close the archive
        close(handle);
        println!("Archive closed.");

        // Check log file - should NOT exist
        let log_path = log_path();
        println!("\nLog file: {}", log_path.display());
        assert!(
            !log_path.exists(),
            "Log file should not exist when DISKDIR_LOG is not set"
        );
        println!("Verified: no log file created when logging disabled");
    }

    /// Regression test: concurrent callers must not initialize the logger twice.
    /// A plain check-then-set on the `INIT_DONE` flag let several threads pass
    /// the check together and append the session marker once each.
    #[test]
    #[serial]
    fn test_concurrent_init_writes_session_marker_once() {
        use std::sync::{Arc, Barrier};
        use std::thread;

        reset_for_test();
        std::env::set_var("DISKDIR_LOG", "1");
        clear_log();

        let threads = 8;
        let barrier = Arc::new(Barrier::new(threads));
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    init();
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }

        let content = read_log();
        let markers = content
            .matches("=== Diskdir plugin session started at")
            .count();
        assert_eq!(
            markers, 1,
            "session marker written {markers} times, log:\n{content}"
        );
    }

    #[test]
    #[serial]
    fn test_error_logging() {
        // Reset logger for clean test state
        reset_for_test();
        // Enable logging
        std::env::set_var("DISKDIR_LOG", "1");
        clear_log();

        let temp_dir = TempDir::new().unwrap();
        let test_file = temp_dir.path().join("nonexistent.txt");

        // Initialize logger
        init();

        println!("Testing open() with non-existent file...");
        println!("Test file: {}", test_file.display());

        let mut open_result = 0;
        let handle = open_real(test_file.to_string_lossy().to_string(), &mut open_result);

        assert_eq!(handle, 0, "Expected failure for non-existent file");
        assert_eq!(
            open_result,
            crate::wcxhead::E_EOPEN,
            "Expected E_EOPEN error code"
        );
        println!("SUCCESS: Got expected error, open_result={}", open_result);

        // Check log file
        let log_path = log_path();
        println!("\nLog file: {}", log_path.display());
        assert!(log_path.exists(), "Log file not found!");

        let content = read_log();
        println!("Log content:\n{}", content);

        // Verify log contains error entry
        assert!(content.contains("ERROR"), "Log missing ERROR entry");
        assert!(
            content.contains("failed to open file"),
            "Log missing file open error"
        );
    }

    #[test]
    #[serial]
    fn test_encoding_logging() {
        // Reset logger for clean test state
        reset_for_test();
        // Enable logging
        std::env::set_var("DISKDIR_LOG", "1");
        clear_log();

        // Initialize logger
        init();

        // Test string_to_ansi with non-ANSI characters (emoji - definitely not in any Windows code page)
        let emoji = "😀.txt";
        println!("Testing string_to_ansi with non-ANSI: {}", emoji);
        let ansi_bytes = crate::encoding::string_to_ansi(emoji);
        println!("ANSI bytes: {:?}", ansi_bytes);

        // Test ansi_representable
        let representable = crate::encoding::ansi_representable(emoji);
        println!("ansi_representable: {}", representable);
        assert!(!representable, "Emoji should not be ANSI representable");

        // Test with ASCII
        let ascii = "test.txt";
        let representable = crate::encoding::ansi_representable(ascii);
        assert!(representable, "ASCII should be ANSI representable");

        // Check log file
        let log_path = log_path();
        println!("\nLog file: {}", log_path.display());
        assert!(log_path.exists(), "Log file not found!");

        let content = read_log();
        println!("Log content:\n{}", content);

        // Verify log contains encoding warnings
        assert!(content.contains("WARN"), "Log missing WARN entry");
        assert!(
            content.contains("could not be represented in ANSI")
                || content.contains("non-ANSI characters"),
            "Log missing ANSI representation warning"
        );
    }
}

#[cfg(test)]
mod escape_roundtrip_tests {
    use crate::archive::unescape_filename;
    use crate::pack::escape_filename;

    #[test]
    fn test_escape_unescape_roundtrip() {
        let test_cases = [
            "simple.txt",
            "name\twith\ttabs",
            "\tleading-tab.txt",      // TAB as the first character of the name
            r"name\with\backslashes", // path with backslashes - preserved
            "name\nwith\nnewlines",
            "name\rwith\rcarriage",
            "a\t\n\r\\b", // mixed special chars + backslash (regular string: \\b = \b)
            "",
            "no-special-chars",
            r"C:\Users\Name\Documents\file.txt", // normal Windows path
            r"\\server\share\dir\file.txt",      // UNC path
            r"\\?\C:\very\long\path\file.txt",   // extended-length path
            r"\\?\UNC\server\share\dir\file.txt", // extended-length UNC path
            "\\\\server\\share\\name\twith\ttabs", // UNC path with escaped TABs
        ];
        for input in test_cases {
            let escaped = escape_filename(input);
            let roundtrip = unescape_filename(&escaped);
            assert_eq!(
                roundtrip, input,
                "Roundtrip failed for: {:?} (escaped: {:?})",
                input, escaped
            );
        }
    }
}
