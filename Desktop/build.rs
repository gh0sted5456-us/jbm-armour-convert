use std::{env, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=crest.svg");
    println!("cargo:rerun-if-changed=Build-Icon.ps1");
    println!("cargo:rerun-if-env-changed=JAC_BUILD_PWSH");
    // Only embed the Windows ICO resource when building for Windows targets.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let out = env::var("OUT_DIR").unwrap();
    let status = Command::new(env::var("JAC_BUILD_PWSH").unwrap_or_else(|_| "pwsh.exe".into()))
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-File",
            "Build-Icon.ps1",
            &out,
        ])
        .status()
        .expect("Run Build-Desktop.ps1 with PowerShell 7");
    assert!(status.success(), "Icon build failed");
    println!("cargo:rustc-link-arg={out}/crest.res");
}
