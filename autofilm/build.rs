use std::env;

use vergen_gix::{Build, Cargo, Emitter, Gix, Rustc};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let build = Build::all_build();
    let cargo = Cargo::all_cargo();
    let git = Gix::all_git();
    let rustc = Rustc::all_rustc();

    Emitter::default()
        .add_instructions(&build)?
        .add_instructions(&cargo)?
        .add_instructions(&git)?
        .add_instructions(&rustc)?
        .emit()?;

    let profile = env::var("PROFILE").unwrap_or_else(|_| "unknown".to_string());
    println!("cargo:rustc-env=VERGEN_CARGO_PROFILE={profile}");

    Ok(())
}
