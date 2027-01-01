//! Select the model named by the package.
fn main() {
    println!("cargo:rerun-if-changed=../build.rs");
    let package = std::env::var("CARGO_PKG_NAME").unwrap();
    let model = package.strip_prefix("ritsu-core-").unwrap();
    println!("cargo:rustc-cfg=ritsu_model");
    println!("cargo:rustc-cfg=ritsu_core_model");
    println!("cargo:rustc-cfg=ritsu_core_model=\"{model}\"");
    println!("cargo:rustc-cfg=ritsu_model=\"{model}\"");
}
