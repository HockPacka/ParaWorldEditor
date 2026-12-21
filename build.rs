//! Puts the program icon into the EXE. The `.res` file is made from
//! `ParaWorldEditor.png`; the MSVC linker takes it as it is.
fn main() {
    println!("cargo:rerun-if-changed=assets/ParaWorldEditor.res");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let folder = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins={folder}\\assets\\ParaWorldEditor.res");
    }
}
