//! HyperWM workspace tasks, run as `cargo xtask <task>`.
//!
//! - `license-check`: every package in the dependency graph must have a
//!   permissive license and must not be on the forbidden crate list.
//! - `shaders [--check] [PATH...]`: compiles the GLSL shaders of the
//!   workspace (or those below the given paths) to the committed SPIR-V
//!   files (naga), or checks that they are current.
//! - `luameta [--check]`: writes the LuaLS annotations of hyperwm.lua's
//!   options and lists (crates/lua/meta/hyperwm-options.lua) and the key
//!   reference of docs/CONFIG.md from hyperwm-config, or checks that they are
//!   current.
//! - `no-lua-check`: the crates that must stay free of Lua (the root helper
//!   hyperde-zram) have no mlua and no Lua settings crate in `cargo tree`.
//! - `dist --name NAME --version VERSION --tree DIR [--tree DIR ...] --output DIR`:
//!   packs git working trees into a reproducible source tarball for a package
//!   template.

mod dist;
mod license;
mod luameta;
mod nolua;
mod shaders;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("license-check") => {
            if let Some(extra) = args.next() {
                eprintln!("license-check takes no arguments, got `{extra}`");
                return ExitCode::from(2);
            }
            license::run()
        }
        Some("shaders") => shaders::run(args.collect()),
        Some("luameta") => luameta::run(args.collect()),
        Some("no-lua-check") => {
            if let Some(extra) = args.next() {
                eprintln!("no-lua-check takes no arguments, got `{extra}`");
                return ExitCode::from(2);
            }
            nolua::run()
        }
        Some("dist") => dist::run(args.collect()),
        Some(other) => {
            eprintln!("unknown task `{other}`\n");
            usage();
            ExitCode::from(2)
        }
        None => {
            usage();
            ExitCode::from(2)
        }
    }
}

fn usage() {
    eprintln!(
        "usage: cargo xtask <task>\n\ntasks:\n  license-check       check the license of every dependency\n  shaders [--check] [PATH...]\n                      compile GLSL shaders to SPIR-V (or check the committed SPIR-V)\n  luameta [--check]   write the LuaLS annotations and docs/CONFIG.md's key reference (or check them)\n  no-lua-check        check that hyperde-zram links no Lua (mlua, hypertk-luaconf)\n  dist --name NAME --version VERSION --tree DIR [--tree DIR ...] --output DIR\n                      pack git working trees into a reproducible source tarball"
    );
}
