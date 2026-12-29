//! Puts the icon into airsub.exe. For other systems, there is nothing to do.

use std::env;

use embed_resource::{CompilationResult, ParamsIncludeDirs};

fn main() {
    // Without any such line, every change in the repository would build airsub again.
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=assets/airsub.rc");
    println!("cargo::rerun-if-changed=assets/airsub.ico");

    // The target, not the system that this runs on.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let include = ParamsIncludeDirs(["assets"]);
    match embed_resource::compile_for("assets/airsub.rc", ["airsub"], include) {
        CompilationResult::NotWindows | CompilationResult::Ok => {}
        // `cargo check` for Windows works on any system, but a release must not lack its icon unnoticed.
        missing @ CompilationResult::NotAttempted(_)
            if env::var("PROFILE").as_deref() == Ok("debug") =>
        {
            println!("cargo::warning=airsub.exe gets no icon: {missing}");
        }
        failed => panic!("cannot put the icon into airsub.exe: {failed}"),
    }
}
