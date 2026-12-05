// For 32-bit builds (TC32), stdcall functions are exported as _Name@N.
// Total Commander expects them by their bare name, so we link a .def file.
fn main() {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if arch == "x86" && env == "msvc" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        let path = std::path::Path::new(&dir).join("diskdir.def");
        // CARGO_MANIFEST_DIR is already absolute. rustc passes each link-arg as
        // a single command-line argument, so paths with spaces work as-is;
        // adding quotes here would reach link.exe literally and break /DEF.
        let path_str = path.to_string_lossy().replace('\\', "/");
        println!("cargo:rustc-link-arg-cdylib=/DEF:{path_str}");
    }
}
