//! Programs that misuse the rights to a task must not compile, and each has a twin that
//! does. The file with the rights is compiled as it is, inside a small crate.
#![cfg(not(miri))]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

const CRATE: &str = r#"
#![allow(dead_code, unused)]
mod sys {
    pub mod sync { pub use std::sync::*; }
    pub mod cell {
        pub struct UnsafeCell<T>(std::cell::UnsafeCell<T>);
        impl<T> UnsafeCell<T> {
            pub const fn new(value: T) -> Self { Self(std::cell::UnsafeCell::new(value)) }
            pub fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R { f(self.0.get()) }
        }
    }
}
#[path = "STATE"]
mod state;
mod moving_core { pub(crate) use crate::*; }
pub fn main() { task::main() }
mod task {
    fn broken() -> ! { std::process::exit(42) }
    #[path = "DIRECTORY/cell.rs"]
    mod cell;
    #[path = "DIRECTORY/word.rs"]
    mod word;
    #[path = "DIRECTORY/rights.rs"]
    mod rights;
    use {cell::Owned, rights::*};
    type Text = Cells<String, u8>;
    fn new() -> Text { Text::new(String::new(), 0).0 }
    PROGRAM
}
"#;

fn compile(name: &str, program: &str) -> Result<(), String> {
    let program = format!("{program}\npub fn main() {{}}");
    build(name, &program, &["--crate-type=lib", "--emit=metadata"]).map(drop)
}

fn build(name: &str, program: &str, kind: &[&str]) -> Result<PathBuf, String> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ritsu/src/core");
    let text = CRATE
        .replace("STATE", source.join("state.rs").to_str().unwrap())
        .replace("DIRECTORY", source.join("task").to_str().unwrap())
        .replace("PROGRAM", program);
    let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rights-{name}"));
    fs::create_dir_all(&directory).unwrap();
    let file = directory.join("program.rs");
    fs::write(&file, text).unwrap();
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut command = Command::new(rustc);
    command
        .args(["--edition=2021", "--error-format=short", "--out-dir"])
        .arg(&directory)
        .args(kind)
        .arg(&file);
    let output = command.output().unwrap();
    if output.status.success() {
        Ok(directory)
    } else {
        Err(String::from_utf8(output.stderr).unwrap())
    }
}

/// The wrong program fails with this error and no other. The right one compiles.
fn refused(name: &str, code: &str, wrong: &str, right: &str) {
    compile(&format!("{name}-twin"), right).unwrap_or_else(|text| panic!("{name}, twin: {text}"));
    let text = compile(name, wrong).expect_err(name);
    let errors: Vec<_> = text
        .lines()
        .filter(|line| line.contains("error["))
        .collect();
    assert!(
        !errors.is_empty() && errors.iter().all(|line| line.contains(code)),
        "{name}: expected only {code}\n{text}"
    );
}

#[test]
fn a_paused_task_cannot_be_used() {
    refused(
        "after-pause",
        "E0382",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); r.pause(); r.with(|s| s.clear()); }",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); r.with(|s| s.clear()); r.pause(); }",
    );
    refused(
        "after-finish",
        "E0382",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); let end = r.finish(); r.with(|s| s.clear()); }",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); r.with(|s| s.clear()); let end = r.finish(); }",
    );
    refused(
        "after-detach",
        "E0382",
        "fn f(t: &Text, side: Side<u8>) { t.detach(side); let _ = t.reclaim(side); }",
        "fn f(t: &Text, side: Side<u8>) { t.detach(side); }",
    );
}

/// A list of tasks asks for this value before it forgets one. So it must come from the end of a task,
/// and one end must not pay for two.
#[test]
fn only_an_end_retires_a_task_and_only_once() {
    refused(
        "make-retired",
        "E0423",
        "fn f() -> Retired { Retired(()) }",
        "fn f(r: Retired) -> Retired { r }",
    );
    refused(
        "retired-twice",
        "E0382",
        "fn leave(_: Retired) {} fn f(r: Retired) { leave(r); leave(r); }",
        "fn leave(_: Retired) {} fn f(r: Retired) { leave(r); }",
    );
}

// The access is in a private field, so nobody can hold it back when the task is paused.
#[test]
fn the_access_cannot_be_kept_or_exchanged() {
    refused(
        "keep-access",
        "E0616",
        "fn f(t: &Text) { let (r, _) = t.begin(); let kept = r.stage; }",
        "fn f(t: &Text) { let (r, _) = t.begin(); let kept = r; }",
    );
    refused(
        "swap-access",
        "E0616",
        "fn f(a: &Text, b: &Text) {
            let ((mut a, _), (mut b, _)) = (a.begin(), b.begin());
            std::mem::swap(&mut a.stage, &mut b.stage);
            a.pause();
        }",
        // The whole rights may change places. Each still pauses its own task.
        "fn f(a: &Text, b: &Text) {
            let ((mut a, _), (mut b, _)) = (a.begin(), b.begin());
            std::mem::swap(&mut a, &mut b);
            a.pause();
        }",
    );
    let text = compile(
        "leave-closure",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); let kept: &mut String = r.with(|s| s); r.pause(); }",
    );
    assert!(text
        .unwrap_err()
        .contains("lifetime may not live long enough"));
}

#[test]
fn there_is_one_right_at_a_time() {
    refused(
        "clone",
        "E0599",
        "fn f(t: &Text) { let (r, _) = t.begin(); let two = r.clone(); }",
        "fn f(t: &Text) { let (r, _) = t.begin(); let one = r; }",
    );
    refused(
        "nested",
        "E0499",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); r.with(|a| r.with(|b| a.push_str(b))); }",
        "fn f(t: &Text) { let (mut r, _) = t.begin(); r.with(|a| a.len()); r.with(|a| a.len()); }",
    );
    refused(
        "side-clone",
        "E0599",
        "fn f(side: Side<u8>) { let two = side.clone(); }",
        "fn f(side: Side<u8>) { let one = side; }",
    );
}

#[test]
fn a_right_cannot_be_made_outside() {
    refused(
        "make-running",
        "E0451",
        "fn f<'a>(c: &'a Text, o: Owned<'a, String>) { let r = Running { cells: c, stage: o }; }",
        "fn f<'a>(c: &'a Text) -> Running<'a, String, u8> { c.begin().0 }",
    );
    refused(
        "copy-side",
        "E0507",
        "fn f(side: &Side<u8>) -> Side<u8> { *side }",
        "fn f(side: Side<u8>) -> Side<u8> { side }",
    );
}

// `pause` and the others take no task, so a right cannot name another one. It also cannot
// outlive its own.
#[test]
fn a_right_belongs_to_its_task() {
    refused(
        "other-task",
        "E0061",
        "fn f(a: &Text, b: &Text) { let (r, _) = a.begin(); r.pause(b); }",
        "fn f(a: &Text, b: &Text) { let (r, _) = a.begin(); r.pause(); }",
    );
    refused(
        "outlive",
        "E0515",
        "fn f() -> Running<'static, String, u8> { let t = new(); t.begin().0 }",
        "fn f() { let t = new(); let r = t.begin().0; }",
    );
}

#[test]
fn a_right_to_a_value_of_this_thread_stays_here() {
    let program = |value: &str| {
        format!(
            "fn f(t: &'static Cells<{value}, u8>) {{
                let (r, _) = t.begin();
                std::thread::spawn(move || {{ r.pause(); }});
            }}"
        )
    };
    let (wrong, right) = (program("std::rc::Rc<u8>"), program("String"));
    refused("send", "E0277", &wrong, &right);
}

/// What the types cannot rule out ends the process.
fn stopped(name: &str, program: &str) {
    let program = format!("pub fn main() {{ {program} }}");
    let directory =
        build(name, &program, &["--crate-type=bin"]).unwrap_or_else(|text| panic!("{text}"));
    let status = Command::new(directory.join("program")).status().unwrap();
    assert_eq!(status.code(), Some(42), "{name}");
}

#[test]
fn a_wrong_state_or_a_wrong_task_ends_the_process() {
    for (name, program) in [
        (
            "begin-twice",
            "let t = new(); let one = t.begin(); let two = t.begin();",
        ),
        (
            "begin-woken",
            "let t = new(); let one = t.begin(); t.wake(); let two = t.begin();",
        ),
        (
            "begin-ended",
            "let t = new(); t.begin().0.finish(); t.wake(); let two = t.begin();",
        ),
        (
            "begin-idle",
            "let t = new(); t.begin().0.pause(); let two = t.begin();",
        ),
        (
            "side-of-another",
            "let ((a, token), b) = (Text::new(String::new(), 0), new());
             let side = a.side(token);
             let _ = b.reclaim(side);",
        ),
    ] {
        stopped(name, program);
    }
}

/// The memory of a task can go in the hand of a worker, so no waker may still lie in there. In each
/// program the task ends at another step of its handle, and the cells are there until the last line.
#[test]
fn no_waker_stays_behind_after_the_end() {
    for (name, program) in [
        // The task ends after the handle took its waker back, and before it waits again.
        (
            "ends-before-arm",
            "let side = wait(&t, side, Ok(mark.clone()));
             let mut run = Some(t.begin().0);
             let end = || { drop(run.take().unwrap().end(1, |_| ())); Ok::<_, ()>(mark.clone()) };
             let Waited::Ready(..) = t.wait(&mut Some(side), |_| false, end) else { panic!() };",
        ),
        // The same, and the present waker will do.
        (
            "ends-with-the-same",
            "let side = wait(&t, side, Ok(mark.clone()));
             let mut run = Some(t.begin().0);
             let end = |_: &Mark| { drop(run.take().unwrap().end(1, |_| ())); true };
             let Waited::Ready(..) = t.wait(&mut Some(side), end, || Ok::<_, ()>(mark.clone())) else { panic!() };",
        ),
        // The new waker cannot be made. The old one stays, but the end does not know of it.
        (
            "ends-after-a-failure",
            "let side = wait(&t, side, Ok(mark.clone()));
             let side = wait(&t, side, Err(()));
             drop(t.begin().0.end(1, |_| ()));
             let Waited::Ready(..) = t.wait(&mut Some(side), |_| false, || Ok::<_, ()>(mark.clone())) else { panic!() };",
        ),
        (
            "ends-after-a-failure-and-forget",
            "let side = wait(&t, side, Ok(mark.clone()));
             let side = wait(&t, side, Err(()));
             drop(t.begin().0.end(1, |_| ()));
             assert!(t.forget(&mut Some(side)).is_err());",
        ),
        // The end takes it.
        (
            "ends-while-it-waits",
            "let side = wait(&t, side, Ok(mark.clone()));
             assert!(t.begin().0.end(1, |_| ()).0.is_some());
             let Waited::Ready(..) = t.wait(&mut Some(side), |_| false, || Ok::<_, ()>(mark.clone())) else { panic!() };",
        ),
    ] {
        let program = format!(
            "type Mark = std::rc::Rc<()>;
             type Cell = Cells<u8, Option<Mark>>;
             fn wait(t: &Cell, side: Side<Option<Mark>>, new: Result<Mark, ()>) -> Side<Option<Mark>> {{
                 let mut slot = Some(side);
                 match t.wait(&mut slot, |_| false, || new) {{
                     Waited::Pending(_) | Waited::Failed(_) => slot.unwrap(),
                     Waited::Ready(..) => panic!(),
                 }}
             }}
             pub fn main() {{
                 let mark = Mark::new(());
                 let (t, token) = Cell::new(0, None);
                 let side = t.side(token);
                 {program}
                 assert_eq!(Mark::strong_count(&mark), 1, \"a waker is still in the cell\");
             }}"
        );
        let directory =
            build(name, &program, &["--crate-type=bin"]).unwrap_or_else(|text| panic!("{text}"));
        let status = Command::new(directory.join("program")).status().unwrap();
        assert!(status.success(), "{name}");
    }
}

/// Code beside the rights could make the value at the wrong moment, and any code that has a roll could
/// take a task off it without one. Each has a single place in its file, which the proof or the type covers.
#[test]
fn one_place_retires_a_task_and_one_takes_it_off_a_roll() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../ritsu/src/core");
    let count = |file: &str, text: &str| {
        let all = fs::read_to_string(source.join(file)).unwrap();
        all.matches(text).count()
    };
    // The declaration and its only use.
    assert_eq!(count("task/rights.rs", "Retired(())"), 2);
    assert_eq!(count("runtime.rs", "roll.leave("), 1);
    assert_eq!(
        count(
            "runtime.rs",
            "|Left(place, _retired)| self.roll.leave(place)"
        ),
        1
    );
}

/// Any code of the crate could call `Owned::new`, because the file with the access is beside
/// the one with the rights. Only the latter does.
#[test]
fn only_the_rights_make_an_access() {
    fn search(directory: &Path, found: &mut Vec<String>) {
        for entry in fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                search(&path, found);
            } else if fs::read_to_string(&path).unwrap().contains("Owned::new(") {
                found.push(path.file_name().unwrap().to_str().unwrap().into());
            }
        }
    }
    let mut found = Vec::new();
    search(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../ritsu/src/core"),
        &mut found,
    );
    assert_eq!(found, ["rights.rs"]);
}
