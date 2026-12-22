//! gives the program its manifest: windows only offers its modern dialogs to programs that ask for them
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("Atlas")).expect("the manifest could not be added");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
