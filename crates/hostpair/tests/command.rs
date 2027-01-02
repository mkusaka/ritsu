use std::{
    fmt::Write as _,
    io::Write as _,
    process::{Command, Output, Stdio},
};

fn run(level: &str, samples: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hostpair"))
        .args(["5", "5", "lower", "2", level])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(samples.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn lint_level_changes_the_diagnostic_not_the_verdict() {
    let mut rows = String::new();
    for host in 1..=5 {
        for round in 1..=5 {
            for (arm, build, cost) in [("a", "old", 100), ("repeat", "old", 100), ("b", "new", 103)]
            {
                writeln!(rows, "{host}\t{round}\t{arm}\t{build}\t{cost}").unwrap();
            }
        }
    }
    for (level, exit) in [("allow", 0), ("warn", 0), ("deny", 1)] {
        let result = run(level, &rows);
        assert_eq!(result.status.code(), Some(exit));
        assert!(result.stdout.starts_with(b"loss clean=0 losses=5"));
        assert_eq!(!result.stderr.is_empty(), level == "warn");
    }
    assert_eq!(run("deny", "").status.code(), Some(2));
    let bad = run("allow", "1\t1\ta\told\tNaN\n");
    assert_eq!(bad.status.code(), Some(3));
    assert_eq!(bad.stdout, b"invalid\n");
}
