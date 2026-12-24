//! Puts the microphone effect for Windows into the program. `scripts/build-apo.sh` builds it
//! first, `KVAK_APO_DLL` says where it is. Without it kvak offers VB-CABLE.

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_effect)");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=KVAK_APO_DLL");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let Some(dll) = std::env::var_os("KVAK_APO_DLL").filter(|dll| windows && !dll.is_empty()) else { return };
    let dll = std::path::absolute(dll).expect("KVAK_APO_DLL is not a path");
    assert!(dll.is_file(), "KVAK_APO_DLL: no file {}", dll.display());
    println!("cargo::rerun-if-changed={}", dll.display());
    println!("cargo::rustc-env=KVAK_APO_DLL={}", dll.display());
    println!("cargo::rustc-cfg=has_effect");
}
