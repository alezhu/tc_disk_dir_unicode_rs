//! Logic for packing a directory into a text archive (PackFiles / PackFilesW).

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::sync::Mutex;

use crate::dos_time::local_systemtime_from_filetime;
use crate::encoding::{ansi_representable, string_to_ansi, wide};
use crate::ffi::{
    ProcessDataProc, ProcessDataProcW, E_EABORTED, E_ECREATE, E_EWRITE, E_NOT_SUPPORTED,
    UTF8_BOM,
};
use crate::{log_debug, log_err, log_warn};

/// Escape TAB in filename for diskdir format.
/// TAB -> \t (TAB is the field separator)
fn escape_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 2);
    for ch in name.chars() {
        if ch == '\t' {
            out.push_str("\\t");
        } else {
            out.push(ch);
        }
    }
    out
}

/// Packer progress callbacks: TC passes them with handle -1.
static PACKER_PROCESS_DATA: Mutex<Option<ProcessDataProc>> = Mutex::new(None);
static PACKER_PROCESS_DATA_W: Mutex<Option<ProcessDataProcW>> = Mutex::new(None);

pub(crate) fn set_process_data(proc_: Option<ProcessDataProc>) {
    if let Ok(mut guard) = PACKER_PROCESS_DATA.lock() {
        *guard = proc_;
    }
}

pub(crate) fn set_process_data_w(proc_: Option<ProcessDataProcW>) {
    if let Ok(mut guard) = PACKER_PROCESS_DATA_W.lock() {
        *guard = proc_;
    }
}

/// Packer progress: Unicode callback first, then ANSI. false = abort.
fn progress(name: &str, size: u64) -> bool {
    let sz = size.min(i32::MAX as u64) as i32;
    let w = PACKER_PROCESS_DATA_W.lock().ok().map(|g| *g).unwrap_or(None);
    if let Some(cb) = w {
        let mut n = wide(name);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    let a = PACKER_PROCESS_DATA.lock().ok().map(|g| *g).unwrap_or(None);
    if let Some(cb) = a {
        let mut n = string_to_ansi(name);
        n.push(0);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    true
}

/// Write item list to text archive. Returns WCX error code.
pub(crate) fn pack_files(packed: &str, src: &str, items: &[String]) -> i32 {
    log_debug!("pack_files: packed={}, src={}, items_count={}", packed, src, items.len());
    if Path::new(packed).exists() {
        log_warn!("pack_files: archive already exists: {}", packed);
        return E_NOT_SUPPORTED;
    }
    let file = match File::create(packed) {
        Ok(f) => f,
        Err(e) => {
            log_err!("pack_files: failed to create archive {}: {}", packed, e);
            return E_ECREATE;
        }
    };

    let mut lines: Vec<String> = Vec::new();
    if !src.is_empty() {
        lines.push(src.to_owned());
    }

    let mut run_ok = true;
    for item in items {
        if !run_ok {
            break;
        }
        let mut rel = item.clone();
        if rel.ends_with('\\') {
            rel.pop();
        }
        let full = format!("{src}{rel}");

        let md = match fs::metadata(&full) {
            Ok(md) => md,
            Err(e) => {
                log_warn!("pack_files: failed to get metadata for {}: {}", full, e);
                continue;
            }
        };

        let is_dir = md.is_dir();
        let size = if is_dir { 0 } else { md.len() };
        if is_dir {
            rel.push('\\');
        } else if !src.is_empty() {
            // save only filename
            if let Some(i) = rel.rfind('\\') {
                rel = rel[i + 1..].to_owned();
            }
        }

        // Escape TAB and backslash in filename for diskdir format
        let rel_escaped = escape_filename(&rel);

        // время модификации -> локальное
        let st = local_systemtime_from_filetime(md.last_write_time());

        lines.push(format!(
            "{}\t{}\t{}.{}.{}\t{}:{}.{}",
            rel_escaped, size, st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        ));

        if !progress(&rel, size) {
            run_ok = false;
            log_debug!("pack_files: user cancelled via progress callback");
        }
    }
    log_debug!("pack_files: collected {} lines, run_ok={}", lines.len(), run_ok);

    // Write: ANSI, but if non-ANSI chars exist — UTF-8 with BOM
    let utf8 = lines.iter().any(|l| !ansi_representable(l));
    log_debug!("pack_files: encoding={}", if utf8 { "UTF-8" } else { "ANSI" });
    let mut w = BufWriter::new(file);
    let res: io::Result<()> = (|| {
        if utf8 {
            w.write_all(&UTF8_BOM)?;
        }
        for l in &lines {
            if utf8 {
                w.write_all(l.as_bytes())?;
            } else {
                w.write_all(&string_to_ansi(l))?;
            }
            w.write_all(b"\r\n")?;
        }
        w.flush()
    })();

    // On error or user abort, delete the created archive file
    if res.is_err() || !run_ok {
        if let Err(e) = fs::remove_file(packed) {
            log_warn!("pack_files: failed to delete archive on error/abort: {}", e);
        }
        if let Err(e) = &res {
            log_err!("pack_files: write error: {}", e);
            E_EWRITE
        } else {
            log_debug!("pack_files: aborted by user");
            E_EABORTED
        }
    } else {
        log_debug!("pack_files: success");
        0
    }
}
