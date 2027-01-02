fn main() {
    println!("cargo:rerun-if-changed=build/core_only.rs");
    println!("cargo:rustc-check-cfg=cfg(ritsu_http_core_only)");
    // Standalone proof roots include the same source files without Cargo.
    // In that case they must see the default (owned) bodies.
    if std::env::var_os("CARGO_FEATURE_ALLOC").is_none() {
        println!("cargo:rustc-cfg=ritsu_http_core_only");
    }
}
