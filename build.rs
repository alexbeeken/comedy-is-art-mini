//! Rebuild when anything under `themes/` changes.
//!
//! Release builds embed every theme file (`core::theme`, rust-embed). rust-embed makes
//! cargo track the files it embedded, but not the folder, so a new theme or a new asset
//! would not be picked up until some other source changed. Watching the directory makes
//! cargo rerun this script, and rebuild the crate, whenever a file in it is added,
//! removed or edited.

fn main() {
    println!("cargo:rerun-if-changed=themes");
    println!("cargo:rerun-if-changed=build.rs");
}
