Wrong use that must not compile. Included as documentation in lib.rs.

These are documentation tests and not trybuild, because trybuild compares the
text of each error, which changes with the compiler, and CI follows stable. A
`compile_fail` example passes for any error. So each one has a twin that differs
only in the point of the example and has to compile.

A task that can start on another worker must be `Send`:

```
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let value = std::sync::Arc::new(1);
let _ = runtime.spawn(async move { *value });
```
```compile_fail
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let value = std::rc::Rc::new(1);
let _ = runtime.spawn(async move { *value });
```

The same with a value that lives across an await only:

```
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let _ = runtime.spawn(async {
    let value = std::sync::Arc::new(1);
    ritsu::coop::yield_now().await;
    *value
});
```
```compile_fail
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let _ = runtime.spawn(async {
    let value = std::rc::Rc::new(1);
    ritsu::coop::yield_now().await;
    *value
});
```

A task cannot borrow from its creator:

```
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let text = String::from("a");
let _ = runtime.spawn(async move { text.len() });
```
```compile_fail
let runtime = ritsu::Runtime::new(1, 1).unwrap();
let text = String::from("a");
let _ = runtime.spawn(async { text.len() });
```

A guard cannot outlive its lock:

```
let lock = ritsu::sync::Mutex::new(1);
let guard = lock.try_lock();
drop(guard);
drop(lock);
```
```compile_fail
let lock = ritsu::sync::Mutex::new(1);
let guard = lock.try_lock();
drop(lock);
drop(guard);
```
