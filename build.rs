// Для 32-битной сборки (TC32) stdcall-функции экспортируются как _Name@N.
// Total Commander ищет их по "голому" имени, поэтому подключаем .def-файл.
fn main() {
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if arch == "x86" && env == "msvc" {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-cdylib-link-arg=/DEF:{dir}/diskdir.def");
    }
    println!("cargo:rerun-if-changed=diskdir.def");
}
