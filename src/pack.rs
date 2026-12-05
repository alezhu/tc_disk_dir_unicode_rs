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
};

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
    *PACKER_PROCESS_DATA.lock().unwrap() = proc_;
}

pub(crate) fn set_process_data_w(proc_: Option<ProcessDataProcW>) {
    *PACKER_PROCESS_DATA_W.lock().unwrap() = proc_;
}

/// Packer progress: Unicode callback first, then ANSI. false = abort.
fn progress(name: &str, size: u64) -> bool {
    let sz = size.min(i32::MAX as u64) as i32;
    let w = *PACKER_PROCESS_DATA_W.lock().unwrap();
    if let Some(cb) = w {
        let mut n = wide(name);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    let a = *PACKER_PROCESS_DATA.lock().unwrap();
    if let Some(cb) = a {
        let mut n = string_to_ansi(name);
        n.push(0);
        return unsafe { cb(n.as_mut_ptr(), sz) } != 0;
    }
    true
}

/// Write item list to text archive. Returns WCX error code.
pub(crate) fn pack_files(packed: &str, src: &str, items: &[String]) -> i32 {
    if Path::new(packed).exists() {
        return E_NOT_SUPPORTED;
    }
    let Ok(file) = File::create(packed) else { return E_ECREATE };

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

        let Ok(md) = fs::metadata(&full) else { continue };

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
        }
    }

    // Write: ANSI, but if non-ANSI chars exist — UTF-8 with BOM
    let utf8 = lines.iter().any(|l| !ansi_representable(l));
    let mut w = BufWriter::new(file);
    let res: io::Result<()> = (|| {
        if utf8 {
            w.write_all(&[0xEF, 0xBB, 0xBF])?;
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
        let _ = fs::remove_file(packed);
        if res.is_err() { E_EWRITE } else { E_EABORTED }
    } else {
        0
    }
}
