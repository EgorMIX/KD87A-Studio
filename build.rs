use std::{env, path::PathBuf, process::Command};
fn main() {
    println!("cargo:rerun-if-changed=assets/icons.xml");
    println!("cargo:rerun-if-changed=assets/io.darkproject.KD87AStudio.svg");
    let target = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("icons.gresource");
    let result = Command::new("glib-compile-resources")
        .args(["--sourcedir=assets", "assets/icons.xml", "--target"])
        .arg(target)
        .status()
        .expect("glib-compile-resources is required");
    assert!(result.success(), "Could not compile the application icon");
}
