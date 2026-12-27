"""Check the exact owner token decisions under one atomic modification order."""
from pathlib import Path
import os
import re
import runpy
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
IO = ROOT / "crates/ritsu/src/io"
helpers = runpy.run_path(str(ROOT / "scripts/future-cuts.py"))
compact, body = helpers["compact"], helpers["body"]
verus = os.getenv("VERUS", ".tools/verus-x86-linux/verus")


def stop_edges(driver, backend):
    if driver.count("stopping:AtomicBool::new(false)") != 1:
        raise ValueError("review initial stop flag")
    if body(driver, "fn stop(") != compact("""
        self.enable_interrupt()?;
        super::readiness::publish_stop(&self.stopping);
        self.interrupt();
        Ok(())
    """):
        raise ValueError("review stop publication")
    if body(driver, "fn stopping(") != "super::readiness::stop_requested(&self.stopping)":
        raise ValueError("review stop observation")
    if body(driver, "fn shutdown_idle_reactor(") != compact("""
        let running = {
            let mut shared = REACTOR.lock().unwrap();
            let Some(current) = shared.as_ref() else {return Ok(false);};
            let reactor = &current.reactor;
            if !may_stop(Arc::strong_count(reactor),
                current.worker.thread().id() == std::thread::current().id(),
                reactor.failure.get().is_some(),) {
                return Ok(false);
            }
            reactor.stop()?;
            shared.take().unwrap()
        };
        running.worker.join().map_err(|_| io::Error::other("BACKEND worker panicked"))?;
        Ok(true)
    """.replace("BACKEND", backend)):
        raise ValueError("review shutdown admission or join")


def check_stop_edges():
    for name, backend in (("linux", "epoll"), ("kqueue", "kqueue")):
        driver = compact((IO / (name + ".rs")).read_text())
        stop_edges(driver, backend)
        for before, after in (
            ("stopping:AtomicBool::new(false)", "stopping:AtomicBool::new(true)"),
            ("self.enable_interrupt()?;", ""),
            ("super::readiness::publish_stop(&self.stopping);self.interrupt();",
             "self.interrupt();super::readiness::publish_stop(&self.stopping);"),
            ("super::readiness::stop_requested(&self.stopping)", "true"),
            ("reactor.stop()?;", "let_=reactor.stop();"),
            ("Arc::strong_count(reactor)", "2"),
        ):
            if before not in driver:
                raise ValueError(f"missing {name} mutation {before}")
            try:
                stop_edges(driver.replace(before, after), backend)
            except ValueError:
                continue
            raise ValueError(f"accepted broken {name} shutdown {before}")
    print("Rejected twelve native shutdown mutations")


def root_edges(executor, runtime):
    """No task poll follows a look after the root poll without a new check.

    Every other callback of a mutex worker runs before Queue::wait, which picks
    the root first. Closing wakes the root, and its poll checks for closure.
    """
    root = compact("""
        Dispatch::Root => {
            loop {
                if let Poll::Ready(value) = crate::coop::scoped(|| future.as_mut().poll(&mut cx)) {
                    return value;
                }
                if !(look() && stopped()) { break; }
            }
            self.step(|| { look(); });
        }
    """)
    if root not in body(executor, "fn run_until_stopped<"):
        raise ValueError("review the step after a root poll")
    drive = body(runtime, "fn drive(")
    if not drive.endswith("executor.run_until_stopped(admit,0,||owner.0.lock().unwrap().closed);"):
        raise ValueError("review when a worker counts as stopped")


def check_root_edges():
    executor = compact((ROOT / "crates/ritsu/src/executor.rs").read_text())
    runtime = compact((ROOT / "crates/ritsu/src/runtime.rs").read_text())
    root_edges(executor, runtime)
    for case in (
        (executor.replace("if!(look()&&stopped()){break;}", "look();break;"), runtime),
        (executor, runtime.replace("||owner.0.lock().unwrap().closed);", "||false);")),
    ):
        if case == (executor, runtime):
            raise ValueError("missing root step mutation")
        try:
            root_edges(*case)
        except ValueError:
            continue
        raise ValueError("accepted a poll after shutdown")
    print("Rejected two root step mutations")


def owner_edges(worker):
    attend = body(worker, "fn attend(")
    serve = body(worker, "fn serve(")
    announcement = "poller.driver.parker.attended.store(true,Ordering::SeqCst);poller.driver.awake();"
    resumed = "ifsleep{self.driver.parker.token.resume();self.driver.awake();}"
    if "ifletSome(poller)=poller{" + announcement + "}" not in attend:
        raise ValueError("review owner attendance ordering")
    # Only the owner adds timers. No user code runs between its look at the
    # next deadline and the sleep, so the sleep ends at the earliest one.
    wait = ("letresult=ifqueue.failed(){Ok(())}elseifsleep{letdue=queue.deadlines.next();"
            "queue.sleep(&mutself.events,due,&mutself.driver.alarm)}elseifqueue.vacant(){Ok(())}"
            "else{queue.wait(&mutself.events,Some(Duration::ZERO))};self.seen=Instant::now();")
    dispatch = ("matchresult{Ok(())=>{queue.dispatch(&mutself.events);}Err(error)=>queue.fail(error),}"
                "queue.deadlines.expire(self.seen);")
    if not serve.endswith(wait + resumed + "else{self.driver.look();}" + dispatch):
        raise ValueError("review owner resume before dispatch and expiration")
    if "return" in serve or "?" in serve:
        raise ValueError("review owner early exit")


def check_owner_edges(worker):
    owner_edges(worker)
    for before, after in (
        ("attended.store(true,Ordering::SeqCst)", "attended.store(true,Ordering::Relaxed)"),
        ("poller.driver.awake();", ""),
        ("self.driver.parker.token.resume();self.driver.awake();",
         "self.driver.awake();self.driver.parker.token.resume();"),
        ("queue.wait(&mutself.events,Some(Duration::ZERO))", "queue.wait(&mutself.events,Some(Duration::ZERO))?"),
        ("letdue=queue.deadlines.next();", "letdue=None;"),
        ("queue.deadlines.expire(self.seen);", ""),
    ):
        if worker.count(before) != 1:
            raise ValueError(f"missing owner edge {before}")
        try:
            owner_edges(worker.replace(before, after))
        except ValueError:
            continue
        raise ValueError(f"accepted broken owner edge {before}")
    print("Rejected six owner attendance, resume and deadline mutations")


def cadence(worker, template):
    # A sample is the monotonic age at the turn boundary in whole us.
    if ("constTURNS:u8=255;" not in worker or
            "constPATIENCE:Duration=Duration::from_micros(50);" not in worker or
            "left:TURNS,seen:Instant::now()," not in worker or
            not body(worker, "fn serve(").startswith("self.left=TURNS;") or
            worker.count("self.left=") != 2):
        raise ValueError("review poller initialization, reset or limits")
    turn = body(worker, "fn turn(")
    due = body(worker, "fn due(")
    if due != "self.seen.elapsed()>=PATIENCE":
        raise ValueError("review poller clock sampling")
    skip = "ifself.driver.queue.idle(){returnfalse;}"
    if body(worker, "fn idle(") != "self.vacant()&&self.deadlines.vacant()":
        raise ValueError("review what an owner may skip")
    if not turn.startswith(skip):
        raise ValueError("review the skipped look")
    turn = "if vacant {return (false,left);}" + turn[len(skip):]
    condition = due.replace("self.seen.elapsed()", "elapsed_us").replace("PATIENCE", "50")
    turn = (turn.replace("self.left", "left").replace("self.due()", condition)
            .replace("self.serve(false);", "left=TURNS;")
            .replace("ifleft", "if left").replace("returntrue;", "return (true,left);"))
    if not turn.endswith("}false") or "self." in turn:
        raise ValueError("review worker turn")
    return template.replace("// TURN", turn[:-5] + "(false,left)")


def occupancy_edges(name, driver, text, worker):
    """Only the owner registers in its queue, and it never reads a stale zero.

    Each change stores the table length under the table lock, so the stores
    follow the order of the changes. Both callers of insert take the queue of
    the current thread or the shared queue, which is never asked.
    """
    store = "self.occupancy.set(table.live.len());"
    insert = body(driver, "fn insert(" if name == "linux" else "fn insert_with(")
    lock = "letmuttable=self.table.lock().unwrap();"
    publication = "publish(&muttable.live,token,Arc::downgrade(interest));" + store
    if not insert.startswith(lock) or publication not in insert:
        raise ValueError(f"review {name} registration count")
    remove = body(driver, "fn remove(")
    dropped = "detach(&muttable.live,token);" + store + "drop(table);" if name == "linux" else "});" + store
    if not remove.startswith(lock) or dropped not in remove or driver.count("occupancy.set(") != 2:
        raise ValueError(f"review {name} removal count")
    if body(driver, "fn vacant(") != "self.occupancy.vacant()":
        raise ValueError(f"review {name} occupancy query")
    if (body(text, "fn set(") != "self.0.store(registered,Ordering::Relaxed);" or
            body(text, "fn vacant(") != "self.0.load(Ordering::Relaxed)==0"):
        raise ValueError("review occupancy accesses")
    nearest = body(worker, "fn nearest(")
    if (not nearest.startswith("let(queue,place)=matchcurrent(){Some(queue)=>{") or
            "None=>(Reactor::get()?,SHARED)," not in nearest or
            worker.count(".insert(fd,interest)") != 2 or
            "lethere=current();" not in body(worker, "fn relocate(") or
            worker.count("CURRENT.replace(") != 1):
        raise ValueError("review who registers in a private queue")


def check_occupancy(text, worker):
    if text.count("occupancy_access!(native_count);") != 1:
        raise ValueError("review occupancy implementation")
    text += compact((IO / "occupancy_access.rs").read_text())
    count = 0
    for name in ("linux", "kqueue"):
        driver = compact((IO / (name + ".rs")).read_text())
        occupancy_edges(name, driver, text, worker)
        store = "self.occupancy.set(table.live.len());"
        for broken in (
            (driver.replace("Arc::downgrade(interest));" + store, "Arc::downgrade(interest));"), text, worker),
            (driver.replace(store + "drop(table);", "drop(table);" + store)
             if name == "linux" else driver.replace("});" + store, "});"), text, worker),
            (driver, text.replace("load(Ordering::Relaxed)==0", "load(Ordering::Relaxed)==1"), worker),
            (driver, text, worker.replace("lethere=current();", "lethere=self.any();")),
        ):
            if broken == (driver, text, worker):
                raise ValueError("missing occupancy mutation")
            try:
                occupancy_edges(name, *broken)
            except ValueError:
                count += 1
                continue
            raise ValueError(f"accepted broken {name} occupancy")
    print(f"Rejected {count} occupancy mutations")


def timer_edges(time, store, worker):
    """The same argument for timers. The owner is the only one that adds."""
    here = compact("""
        CURRENT.try_with(|slot| {
            let slot = slot.borrow();
            let queue = slot.as_ref().filter(|queue| !queue.failed());
            queue.map(|queue| queue.deadlines.clone())
        }).ok().flatten()
    """)
    if body(worker, "fn deadlines(") != here:
        raise ValueError("review the timers of the current owner")
    if (time.count("lethere=worker::deadlines();") != 1 or time.count("store.enroll(") != 1 or
            "matchhere{Some(store)=>store.enroll(key,due,waker)," not in time.replace("&", "")):
        raise ValueError("review who adds timers to an owner")
    # Both stores have independent key spaces. A moved timer must
    # allocate in the new store before cancelling in the old one.
    if body(time, "fn enroll(slot:") != compact("""
    let here = worker::deadlines();
    let stays = slot
        .as_ref()
        .is_some_and(|old| old.owner.as_ref().map(Arc::as_ptr) == here.as_ref().map(Arc::as_ptr));
    let key = slot.as_ref().filter(|_| stays).map(|old| old.key);
    let key = match &here {
        Some(store) => store.enroll(key, due, waker),
        None => clock().enroll(key, due, waker),
    };
    let next = key.map(|key| Registration { owner: here, key });
    let old = std::mem::replace(slot, next);
    if let Some(old) = old.filter(|_| !stays) {
        crate::primitives::retire_observer(withdraw(old));
    }
    """):
        raise ValueError("review deadline migration and replacement order")
    if body(time, "fn withdraw(old:") != compact("""
        match old.owner {
            Some(store) => store.withdraw(old.key),
            None => clock().withdraw(old.key),
        }
    """):
        raise ValueError("review deadline withdrawal route")
    count = "self.count.set(pending.queue.len());"
    enroll = body(store, "fn enroll(")
    if "pending.place(key,next);" + count + "drop(pending);" not in enroll:
        raise ValueError("review the timer count after registration")
    if "pending.withdraw(key);" + count not in body(store, "fn withdraw("):
        raise ValueError("review the timer count after cancellation")
    if body(store, "fn vacant(") != "self.count.vacant()" or store.count("count.set(") != 4:
        raise ValueError("review the timer count")
    if body(store, "fn next(") != "ifself.vacant(){returnNone;}self.pending.lock().unwrap().next()":
        raise ValueError("review the next deadline")
    if body(store, "fn expire(") != compact("""
        while !self.vacant() {
            let wake = {
                let mut pending = self.pending.lock().unwrap();
                let wake = pending.check(now).1;
                self.count.set(pending.queue.len());
                wake
            };
            let Some(wake) = wake else { return; };
            let _ = isolated(|| wake.wake());
        }
    """):
        raise ValueError("review expiration")
    leave = body(worker, "impl Drop for Attending")
    if ("CURRENT.try_with(|slot|slot.replace(" not in leave.split("queue.evict();")[0] or
            not body(worker, "fn evict(").endswith("self.deadlines.evict();")):
        raise ValueError("review timers of an owner that leaves")


def check_timers(worker):
    time = compact((IO / "time.rs").read_text())
    store = compact((IO / "deadlines.rs").read_text())
    timer_edges(time, store, worker)
    count = "self.count.set(pending.queue.len());"
    broken = [
        (time.replace("lethere=worker::deadlines();", "lethere=slot.as_ref().and_then(|s|s.owner.clone());"),
         store, worker),
        (time.replace("filter(|_|stays)", "filter(|_|true)"), store, worker),
        (time.replace("old.filter(|_|!stays)", "old"), store, worker),
        (time.replace("std::mem::replace(slot,next)", "slot.take()"), store, worker),
        (time.replace("Some(store)=>store.withdraw(old.key)", "Some(_)=>clock().withdraw(old.key)"),
         store, worker),
        (time, store.replace("next);" + count, "next);"), worker),
        (time, store.replace("isolated(||wake.wake())", "wake.wake()"), worker),
        (time, store, worker.replace("self.deadlines.evict();", "")),
        (time, store, worker.replace("filter(|queue|!queue.failed());queue.map(|queue|queue.deadlines",
                                     "filter(|_|true);queue.map(|queue|queue.deadlines")),
    ]
    for case in broken:
        if case == (time, store, worker):
            raise ValueError("missing timer mutation")
        try:
            timer_edges(*case)
        except ValueError:
            continue
        raise ValueError("accepted a broken timer edge")
    print(f"Rejected {len(broken)} owner timer mutations")


def alarm_projection(template):
    """The timerfd of a Linux owner goes off no later than its next deadline."""
    source = compact((IO / "linux.rs").read_text())
    if body(source, "fn sleep(") != compact("""
        let mut limit = None;
        if let Some(due) = due {
            let now = Instant::now();
            if due <= now {
                limit = Some(Duration::ZERO);
            } else {
                alarm.set(due, now)?;
            }
        }
        self.wait(events, limit)
    """):
        raise ValueError("review the sleep of an owner")
    code = body(source, "fn set(")
    system = compact("""
        let left = due - now;
        let value = Itimerspec {
            it_interval: Timespec::default(),
            it_value: Timespec {
                tv_sec: left.as_secs() as _,
                tv_nsec: left.subsec_nanos() as _,
            },
        };
        timerfd_settime(&self.timer, TimerfdTimerFlags::empty(), &value)?;
    """)
    if code.count(system) != 1 or source.count("self.set=") != 2 or "Ok(Self{timer,set:None})" not in source:
        raise ValueError("review how the alarm is set")
    code = code.replace(system, "let left=due-now;assert(left>0);*kernel=Some(now+left);")
    for limit in ("now", "due"):
        code = code.replace(f"ifself.set.is_some_and(|at|at<={limit})",
                            f"if (match *set {{Some(at)=>at<={limit},None=>false}})")
    code = code.replace("returnOk(());", "return;").replace("self.set=", "*set=").removesuffix("Ok(())")
    if "self." in code or "is_some_and" in code:
        raise ValueError("review the alarm")
    return template.replace("// ALARM", code)


def marks_projection(template):
    source = compact((ROOT / "crates/ritsu/src/marks.rs").read_text())
    if "constWIDTH:usize=u64::BITSasusize;" not in source:
        raise ValueError("review mark width")
    if body(source, "fn new(") != compact("""
        let words = queues.div_ceil(WIDTH);
        Self((0..words).map(|_| AtomicU64::new(0)).collect())
    """):
        raise ValueError("review mark capacity and zero initialization")
    memory = ROOT / "crates/verus-memory/src"
    orders = compact((memory / "queue_orders.rs").read_text())
    tickets = compact((memory / "tickets.rs").read_text())
    if ("$emit!(Acquire,AcqRel,Acquire);" not in body(orders, "macro_rules! ticket_orderings") or
            "constSNAPSHOT:Ordering=Ordering::$load;" not in body(orders, "macro_rules! rust_ticket_orderings") or
            "ticket_orderings!(rust_ticket_orderings);" not in tickets or
            body(tickets, "fn is_empty(") != "self.0.load(SNAPSHOT).to_le_bytes()[7]&7==0"):
        raise ValueError("review queue occupancy observation")
    lane = "self.0[queue/WIDTH]"
    mask = "1<<(queue%WIDTH)"
    if body(source, "fn set(") != lane + ".fetch_or(" + mask + ",Ordering::Release);":
        raise ValueError("review marked publication")
    publication = body(source, "fn set(").replace(lane + ".fetch_or(", "word | ")
    publication = publication.replace(mask + ",Ordering::Release);", "mask")
    template = template.replace("// POST_MARK", publication)
    offset = mask.split("<<", 1)[1].replace("WIDTH", "64")
    template = template.replace("// QUEUE_MASK", f"let offset={offset} as u64; let mask=1u64<<offset;")
    clear = lane + ".fetch_and(!(" + mask + "),Ordering::AcqRel);"
    retire = body(source, "fn retire(")
    if retire != clear + "ifempty(){returnfalse;}self.set(queue);true":
        raise ValueError("review clear, recheck and repair")
    step = (retire.replace(clear, "let cleared=word & !mask;")
            .replace("ifempty()", "if empty ")
            .replace("returnfalse;", "return (false,cleared | concurrent);")
            .replace("self.set(queue);true", "(true,(cleared | concurrent) | mask)"))
    if body(source, "fn any(") != "self.0.iter().any(|w|w.load(Ordering::Acquire)!=0)":
        raise ValueError("review aggregate mark observation")
    scan = body(source, "fn next(")
    prefix = compact("""
        let (first, low) = (from / WIDTH, (1 << (from % WIDTH)) - 1);
        let words = self.0.len();
        (0..=words).find_map(|step| {
            let index = (first + step) % words;
            let mut bits = self.0[index].load(Ordering::Acquire);
    """)
    suffix = "(bits!=0).then(||index*WIDTH+bits.trailing_zeros()asusize)})"
    if not scan.startswith(prefix) or not scan.endswith(suffix):
        raise ValueError("review cyclic mark lookup")
    cut = scan[len(prefix):-len(suffix)]
    if cut != "ifstep==0{bits&=!low;}elseifstep==words{bits&=low;}":
        raise ValueError("review mark scan masks")
    cut = (cut.replace("ifstep", "if step").replace("elseif", "else if")
           .replace("bits&=", "bits=bits & "))
    origin = scan.split("=(from", 1)[1].split(",", 1)[0].replace("WIDTH", "64")
    start = "let first=from" + origin + "; let start=(from%64) as u64;"
    index = scan.split("letindex=", 1)[1].split(";", 1)[0]
    low = scan.split("from/WIDTH,", 1)[1].split(");letwords", 1)[0]
    low = low.replace("1<<(from%WIDTH)", "1u64<<start")
    pick = scan[-len(suffix):].split("then(||", 1)[1].removesuffix(")})")
    pick = pick.replace("WIDTH", "64").replace("bits.trailing_zeros()asusize", "offset as usize")
    pool = compact((ROOT / "crates/ritsu/src/runtime/atomic_pool.rs").read_text())
    if body(pool, "fn pop(") != compact("""
        for _ in 0..self.lanes.len() {
            let lane = self.work.next(*next)?;
            *next = advance(lane, self.lanes.len());
            let ready = &self.lanes[lane].ready;
            if let Some(id) = ready.try_pop() {
                return Some(self.take(restore(lane, id)));
            }
            if self.work.retire(lane, || ready.is_empty()) { reveal(); }
        }
        None
    """):
        raise ValueError("review owner scan and cursor update")
    route = compact((ROOT / "crates/ritsu/src/ticket_route.rs").read_text())
    advance = body(route, "fn advance(").replace("ifshard", "if shard")
    return (template.replace("// RETIRE_MARK", step).replace("// FILTER_MARK", cut)
            .replace("// MARK_START", start)
            .replace("// MARK_INDEX", f"let index={index};")
            .replace("// LOW_MASK", f"let low={low};")
            .replace("// SELECT_MARK", f"Some({pick})").replace("// ADVANCE_MARK", advance))


def plain_edges(plain, worker):
    """The owner says where it sleeps before it parks, and a waker that saw it
    parked goes there. Loom runs the condition variable itself."""
    for signature, code in (
        ("fn choose(", "self.chosen.store(here,Ordering::Relaxed);"),
        ("fn sleep(", """
            let mut held = self.lock.lock().unwrap();
            while token.parked() { held = self.woken.wait(held).unwrap(); }
        """),
        ("fn wake(", """
            if !self.chosen.load(Ordering::Relaxed) { return false; }
            drop(self.lock.lock().unwrap());
            self.woken.notify_one();
            true
        """),
    ):
        if body(plain, signature) != compact(code):
            raise ValueError(f"review the plain sleep in {signature}")
    if not body(worker, "fn park(").startswith(compact("""
        let parker = &self.driver.parker;
        let token = &parker.token;
        let plain = self.driver.queue.idle();
        parker.plain.choose(plain);
        if !token.prepare() { self.turn(); return; }
        if plain {
            parker.plain.sleep(token);
            token.resume();
            self.driver.awake();
            return;
        }
    """)):
        raise ValueError("review the choice of the sleep")


def check_plain(plain, worker):
    plain_edges(plain, worker)
    for case in (
        (plain, worker.replace("letplain=self.driver.queue.idle();", "letplain=self.driver.queue.vacant();")),
        (plain, worker.replace("parker.plain.choose(plain);if!token.prepare(){self.turn();return;}",
                               "if!token.prepare(){self.turn();return;}parker.plain.choose(plain);")),
        (plain.replace("drop(self.lock.lock().unwrap());", ""), worker),
    ):
        if case == (plain, worker):
            raise ValueError("missing plain sleep mutation")
        try:
            plain_edges(*case)
        except ValueError:
            continue
        raise ValueError("accepted a broken plain sleep")
    print("Rejected three plain sleep mutations")


def token_access(text):
    for signature, operation in [
        ("macro_rules! token_park", """
            ($cell:expr $(, $proof:expr)*) => {
                $cell.compare_exchange(EMPTY, PARKED, Ordering::AcqRel, Ordering::Acquire $(, $proof)*)
            };
        """),
        ("macro_rules! token_swap", """
            ($cell:expr, $next:expr $(, $proof:expr)*) => {
                $cell.swap($next, Ordering::AcqRel $(, $proof)*)
            };
        """),
        ("macro_rules! interrupt_due", "($previous:expr) => { $previous == PARKED };"),
    ]:
        if body(text, signature) != compact(operation):
            raise ValueError("review shared token operation at " + signature)


def project():
    token_access(compact((IO / "token_access.rs").read_text()))
    source = (IO / "parker.rs").read_text()
    text = compact(source)
    template = (ROOT / "crates/ritsu/proofs/support/driver_token.rs").read_text()
    fields = re.findall(r"^const (?:EMPTY|PARKED|NOTIFIED): u8 = \d+;", source, re.M)
    if fields != ["const EMPTY: u8 = 0;", "const PARKED: u8 = 1;", "const NOTIFIED: u8 = 2;"] or "Self(AtomicU8::new(EMPTY))" not in text:
        raise ValueError("review token initialization")
    template = template.replace("// CONSTANTS", "\n".join(fields))
    for name in ("prepare", "resume", "notify"):
        code = body(text, f"fn {name}(")
        code = code.replace("interrupt_due!(token_swap!(self.0,NOTIFIED))", "swap(cell,NOTIFIED)==PARKED")
        code = code.replace("token_swap!(self.0,EMPTY)", "swap(cell,EMPTY)")
        if name == "prepare":
            code = code.replace("letempty=", "let empty=")
            code = code.replace("token_park!(self.0).is_ok()",
                                "cas(cell,EMPTY,PARKED)")
            code = code.replace("if!empty{", "if !empty {if race {let extra=notify(cell);assert(!extra);}")
        if "self." in code or "Ordering" in code:
            raise ValueError(f"review atomic operation in {name}")
        template = template.replace("// " + name.upper(), code)
    worker = compact((IO / "worker.rs").read_text())
    check_owner_edges(worker)
    check_root_edges()
    check_occupancy(text, worker)
    check_timers(worker)
    template = alarm_projection(template)
    template = marks_projection(cadence(worker, template))
    check_plain(compact((IO / "plain.rs").read_text()), worker)
    expected = ("ifself.token.notify()&&!self.plain.wake(){"
                "ifletSome(queue)=self.queue.upgrade(){queue.interrupt();}}")
    if body(worker, "fn unpark(") != expected:
        raise ValueError("review notification to interrupt binding")
    return rest_projection(text, worker, template)

def rest_projection(text, worker, template):
    # Split at the quiet scan and load/exchange boundary. Preserve
    # short-circuit evaluation and require both SC fences in the source.
    if body(worker, "fn awake(") != "self.look();ifself.shared.watch.rest.disturb(){self.shared.interrupt();}":
        raise ValueError("review owner interrupt")
    if body(worker, "fn begin_rest(") != "self.rest.begin(||self.owners.lock().unwrap().iter().all(|(o,_)|o.quiet()))":
        raise ValueError("review owner scan")
    if body(worker, "fn quiet(") != "self.token.parked()||!self.attended.load(Ordering::SeqCst)":
        raise ValueError("review quiet predicate")
    quiet = body(worker, "fn quiet(").replace("self.token.parked()", "parked")
    quiet = quiet.replace("self.attended.load(Ordering::SeqCst)", "attended")
    template = template.replace("// QUIET_MARK", quiet + ";")
    begin = body(text, "fn begin(")
    announce, split, decide = begin.partition("letquiet=quiet();")
    if not split or announce != "self.0.store(true,Ordering::SeqCst);fence(Ordering::SeqCst);":
        raise ValueError("review rest announcement")
    if decide != "if!quiet{self.0.store(false,Ordering::SeqCst);}quiet":
        raise ValueError("review scan result")
    withdrawal = decide.removesuffix("quiet").replace("if!quiet", "if !quiet ")
    withdrawal = withdrawal.replace("self.0.store(false,Ordering::SeqCst);", "rest=false;")
    exchange = "token_swap!(self.0,false)"
    disturb = body(text, "fn disturb(")
    if disturb != "fence(Ordering::SeqCst);self.0.load(Ordering::SeqCst)&&" + exchange:
        raise ValueError("review owner fence and exchange")
    if body(text, "fn end(") != "!" + exchange:
        raise ValueError("review watchdog exchange")
    return (template.replace("// ANNOUNCE", "rest=true;")
            .replace("// DECIDE", withdrawal + " let sleep=quiet;")
            .replace("// CLAIM", "if observed {let was=*rest; *rest=false; was} else {false}")
            .replace("// FINISH_REST", "let was=*rest; *rest=false; !was"))



def verify():
    check_stop_edges()
    code = project()
    with tempfile.TemporaryDirectory(dir=ROOT / ".tools") as tmp:
        path = Path(tmp) / "driver_token.rs"
        path.write_text(code)
        subprocess.run([verus, path], check=True)
        for function, before, after in [
            ("filter_mark", "bits=bits & low;", "bits=bits & !low;"),
            ("first_mark", "Some(index*64+offset as usize)", "Some(index*64)"),
            ("post_mark", "    word | mask\n", "    word\n"),
            ("visit_mark", "else{shard+1}", "else{shard}"),
            ("mark_size", "1+(count-1)/64", "count/64"),
            ("mark_word", "let index=(first+step)%words;", "let index=first%words;"),
            ("retire_mark", "(true,(cleared | concurrent) | mask)", "(true,cleared | concurrent)"),
            ("retire_mark", "(false,cleared | concurrent)", "(false,cleared)"),
            ("alarm", "at<=due", "at>=due"),
            ("alarm", "at<=now", "false && at<=now"),
            ("turn", "if vacant {", "if !vacant {"),
            ("turn", "left==0||elapsed_us>=50", "left==0"),
            ("turn", "left==0||elapsed_us>=50", "elapsed_us>=50"),
            ("notify", "swap(cell,NOTIFIED)==PARKED", "swap(cell,NOTIFIED)==EMPTY"),
            ("prepare", "cas(cell,EMPTY,PARKED)", "cas(cell,EMPTY,NOTIFIED)"),
            ("claim", "*rest=false; was} else", "*rest=true; was} else"),
            ("finish_rest", "*rest=false; !was", "*rest=false; was"),
            ("active_owner", "let requested=peer || ours;", "let requested=peer;"),
            ("withdrawn", "result=result || request;", "result=result || late[i];"),
            ("watchdog", "if !quiet {rest=false;}", "if !quiet {rest=true;}"),
            ("watchdog", "let sleep=quiet;", "let sleep=true;"),
            ("run", "interrupt=interrupt || request;", "interrupt=request;"),
        ]:
            owners = re.findall(r"^fn (\w+)\(", code.partition(before)[0], re.M)
            if code.count(before) != 1 or owners[-1:] != [function]:
                raise ValueError(f"missing token control {before}")
            path.write_text(code.replace(before, after))
            # The unmodified projection above still checks the whole proof.
            # A mutation must fail in the function containing its source cut.
            run = subprocess.run([verus, path, "--verify-root", "--verify-function", function],
                                 text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            reasons = ("postcondition not satisfied", "invariant not satisfied")
            if before == "if !quiet {rest=false;}":
                reasons = ("precondition not satisfied",)
            if not run.returncode or "verification results::" not in run.stdout or not any(
                reason in run.stdout for reason in reasons
            ):
                raise RuntimeError(run.stdout)
            print("Rejected driver token mutation at", before)


if __name__ == "__main__":
    verify()
