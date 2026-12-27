//! Select the model named by the package.
fn main() {
    println!("cargo:rerun-if-changed=../build.rs");
    // Cargo knows the sources by their absolute path, because they lie outside of this
    // package. Two worktrees with one target directory would then share a stale build.
    println!("cargo:rerun-if-changed=../../../ritsu/src");
    let package = std::env::var("CARGO_PKG_NAME").unwrap();
    let model = package.strip_prefix("ritsu-").unwrap();
    println!("cargo:rustc-cfg=ritsu_model");
    println!("cargo:rustc-cfg=ritsu_model=\"{model}\"");
}
