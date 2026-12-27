use std::{env, path::Path, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target = env::var("TARGET").expect("Cargo target");
    if !target.ends_with("-windows-gnullvm") {
        return;
    }
    let output = Command::new(env::var_os("RUSTC").expect("Cargo rustc"))
        .args(["--print", "sysroot"])
        .output()
        .expect("query rustc sysroot");
    assert!(output.status.success(), "rustc --print sysroot failed");
    let root = String::from_utf8(output.stdout).expect("UTF-8 rustc sysroot");
    let libs = Path::new(root.trim()).join("lib/rustlib");
    // Keep gnullvm's CRT ahead of GNU's. The latter supplies additional
    // Windows import libraries (shell32, gdi32, advapi32, comctl32, dwmapi, ole32, uxtheme).
    let gnu = target.replace("-windows-gnullvm", "-windows-gnu");
    for triple in [target, gnu] {
        let path = libs.join(triple).join("lib/self-contained");
        if path.is_dir() {
            println!("cargo:rustc-link-search=native={}", path.display());
        }
    }
}
