#[test]
fn public_listener_and_controls() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let output = root.join("target/h2-gate-smoke");
    assert!(std::process::Command::new("python3")
        .current_dir(root)
        .args(["-B", "perf/h2_gate.py", "run", "--smoke", "--smoke-binary"])
        .arg(env!("CARGO_BIN_EXE_h2gate"))
        .arg("--output")
        .arg(output)
        .status()
        .unwrap()
        .success());
}
