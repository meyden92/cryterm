//! Compiles the Swift bridge and links it statically. The Xcode Command Line
//! Tools are enough.

use std::{env, path::PathBuf, process::Command};

const BRIDGE: &str = "macos/bridge.swift";

fn main() {
    println!("cargo::rerun-if-changed={BRIDGE}");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    for variable in ["DEVELOPER_DIR", "SDKROOT", "MACOSX_DEPLOYMENT_TARGET"] {
        println!("cargo::rerun-if-env-changed={variable}");
    }

    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let sdk = output(Command::new("xcrun").args(["--sdk", "macosx", "--show-sdk-path"]));
    // The same as for the Rust code, which defaults to 11.0 on arm64.
    let minimum = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "11.0".to_owned());
    output(
        Command::new("xcrun")
            .args(["--sdk", "macosx", "swiftc", "-emit-library", "-static"])
            .args(["-parse-as-library", "-O", "-swift-version", "5"])
            .args(["-module-name", "QuickUnlockBridge", "-sdk", &sdk])
            .args(["-target", &format!("arm64-apple-macos{minimum}")])
            .arg("-o")
            .arg(out.join("libquick_unlock_bridge.a"))
            .arg(BRIDGE),
    );

    println!("cargo::rustc-link-search=native={}", out.display());
    println!("cargo::rustc-link-lib=static=quick_unlock_bridge");
    // The object file names the Swift libraries it needs. These are their stubs
    // in the SDK; the libraries themselves are part of macOS.
    println!("cargo::rustc-link-search=native={sdk}/usr/lib/swift");
    // Static helper libraries for old versions of macOS, part of the compiler.
    let swiftc = PathBuf::from(output(Command::new("xcrun").args(["--find", "swiftc"])));
    let toolchain = swiftc.ancestors().nth(2).unwrap().join("lib/swift/macosx");
    println!("cargo::rustc-link-search=native={}", toolchain.display());
}

fn output(command: &mut Command) -> String {
    let result = command
        .output()
        .expect("xcrun is missing, run xcode-select --install");
    assert!(
        result.status.success(),
        "{command:?} failed:\n{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap().trim().to_owned()
}
