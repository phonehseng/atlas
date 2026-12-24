//! gives the program its manifest, without which windows keeps its modern dialogs from it, and its icon and version
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    if std::env::var_os("CARGO_CFG_WINDOWS").is_some() {
        embed_manifest(new_manifest("Atlas")).expect("the manifest could not be added");
        let mut about = winresource::WindowsResource::new();
        about
            .set_icon_with_id("assets/atlas.ico", "1")
            .set("ProductName", "Atlas")
            .set("FileDescription", "Atlas");
        // needs windres from mingw. a test build may do without an icon, a finished one may not
        if let Err(why) = about.compile() {
            assert!(
                std::env::var("PROFILE").is_ok_and(|profile| profile != "release"),
                "no icon: {why}"
            );
            println!("cargo:warning=built without an icon: {why}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/atlas.ico");
}
