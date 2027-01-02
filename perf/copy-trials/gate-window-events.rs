// Included only in the disposable costgate diagnostic build.
unsafe extern "C" {
    fn ritsu_copy_guard_begin() -> std::ffi::c_int;
    fn ritsu_copy_guard_end(bytes: *mut usize, increments: *mut usize);
    fn __wrap_memcpy(dst: *mut u8, src: *const u8, n: usize) -> *mut u8;
}

fn gate_events(f: impl FnOnce(), out: &mut impl std::io::Write) {
    let copy_control = std::env::var_os("COPYGATE_CONTROL").is_some();
    let source = std::hint::black_box([42u8; 32]);
    let mut dest = [0u8; 32];
    // SAFETY: begin selects only the current thread and borrows no Rust data.
    assert_ne!(unsafe { ritsu_copy_guard_begin() }, 0);
    gate_window(f);
    if copy_control {
        // SAFETY: the arrays are distinct and both are valid for 32 bytes.
        unsafe { __wrap_memcpy(dest.as_mut_ptr(), source.as_ptr(), source.len()) };
    }
    let (mut bytes, mut increments) = (0, 0);
    // SAFETY: these distinct writable words remain live for the call. This thread armed the window.
    unsafe { ritsu_copy_guard_end(&mut bytes, &mut increments) };
    if copy_control {
        assert_eq!(std::hint::black_box(&dest), &source);
    }
    writeln!(out, "copygate,{bytes},{increments}").unwrap();
}
