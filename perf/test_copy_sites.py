"""Controls for compiled copy hooks and their site/operation accounting."""
import os
from pathlib import Path
import platform
import runpy
import subprocess
import tempfile
import unittest

PROBE = runpy.run_path(str(Path(__file__).with_name("copy-sites.py")))
CONTROL = r"""
#include <assert.h>
#include <pthread.h>
#include <stddef.h>
#include <string.h>

#ifdef PORTABLE_CONTROL
void *__real_memcpy(void *dst, const void *src, size_t n) { return memcpy(dst, src, n); }
void *__real_memmove(void *dst, const void *src, size_t n) { return memmove(dst, src, n); }
void *__wrap_memcpy(void *, const void *, size_t);
void *__wrap_memmove(void *, const void *, size_t);
#undef memcpy
#undef memmove
#define memcpy __wrap_memcpy
#define memmove __wrap_memmove
#endif

static unsigned char source[96], dest[96];
// The control needs a relocation, even if the runner enables fortified headers.
static void *(*volatile copy_call)(void *, const void *, size_t) = memcpy;
static void *(*volatile move_call)(void *, const void *, size_t) = memmove;

static void *worker(void *arg) {
    copy_call(dest, arg, 24);
    return NULL;
}

int main(void) {
    source[0] = 42;
    // This store is not a copy call; neither is the comparison after the copy.
    copy_call(dest, source, 96);
    assert(dest[0] == 42);
    move_call(dest + 1, dest, 31);
    assert(dest[1] == 42);
    pthread_t thread;
    assert(!pthread_create(&thread, NULL, worker, source));
    assert(!pthread_join(thread, NULL));
    assert(dest[0] == 42);
}
"""


ARC_CONTROL = r"""
#include <stddef.h>
extern void ritsu_arc_site(unsigned, const void *, size_t);
static char a, b;
int main(void) {
    ritsu_arc_site(1, &a, 1);
    ritsu_arc_site(0, &a, 2);
    ritsu_arc_site(1, &a, 1);
    ritsu_arc_site(0, &b, 2);
    ritsu_arc_site(1, &b, 1);
    ritsu_arc_site(0, &b, 3);
}
"""


class CopySites(unittest.TestCase):
    def test_trial_changes_only_the_intended_file_in_an_archive(self):
        with tempfile.TemporaryDirectory() as directory:
            for trial, file in (("h1-collect", "server.rs"), ("h2-collect", "h2/api.rs")):
                work = Path(directory) / trial
                work.mkdir()
                source = PROBE["trial_source"](work, trial)
                inner = Path("crates/ritsu-http/src") / file
                original = (PROBE["ROOT"] / inner).read_text()
                instrument = (source / inner).read_text()
                self.assertNotIn("body.resize(start + 4096, 0);", original)
                self.assertIn("body.resize(start + 4096, 0);", instrument)
                with (PROBE["ROOT"] / "perf/copy-trials" / f"{trial}.patch").open() as patch:
                    self.assertEqual([line for line in patch if line.startswith("diff --git ")],
                                     [f"diff --git a/{inner} b/{inner}\n"])

    def test_borrowed_waker_trial_overlays_the_proto_and_lock(self):
        with tempfile.TemporaryDirectory() as directory:
            subject = PROBE["trial_source"](Path(directory), "proto-borrow-waker")
            task = subject / "crates/ritsu-core-proto/src/task.rs"
            lock = subject / "perf/connmem/Cargo.lock"
            self.assertIn("let waker = futures_task::waker_ref(&self);", task.read_text())
            entry = lock.read_text().partition('name = "ritsu-core-proto"')[2].split("[[package]]", 1)[0]
            self.assertIn(' "futures-task",', entry)

    def test_compiled_controls(self):
        system = platform.system()
        if system not in ("Linux", "Darwin"):
            self.skipTest("requires Linux or macOS C compiler")
        options = (["-Wl,--wrap=memcpy", "-Wl,--wrap=memmove"] if system == "Linux"
                   else ["-DPORTABLE_CONTROL"])
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            source, program, trace = (work / name for name in ("control.c", "control", "calls"))
            source.write_text(CONTROL)
            subprocess.run(["cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread",
                            "-fno-builtin-memcpy", "-fno-builtin-memmove", *options, source,
                            PROBE["ROOT"] / "perf/copy_sites.c", "-o", program], check=True)
            env = {k: v for k, v in os.environ.items() if k != "RITSU_COPY_SITES"}
            subprocess.run([program], check=True, env=env)
            self.assertFalse(trace.exists())
            subprocess.run([program], check=True, env=env | {"RITSU_COPY_SITES": str(trace)})
            with trace.open() as stream:
                rows = PROBE["rows"](stream)
        self.assertEqual(len(rows), 3, rows)
        self.assertEqual({key[:2]: value for key, value in rows.items()}, {
            ("memcpy", "main"): (1, 96), ("memcpy", "other"): (1, 24),
            ("memmove", "main"): (1, 31),
        })

    def test_adjacent_matching_arc_events_keep_both_sites(self):
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            source, program, trace = (work / name for name in ("control.c", "control", "calls"))
            source.write_text(ARC_CONTROL)
            subprocess.run(["cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread",
                            "-DRITSU_ARC_SITES", source, PROBE["ROOT"] / "perf/copy_sites.c", "-o", program], check=True)
            subprocess.run([program], check=True, env=os.environ | {"RITSU_COPY_SITES": str(trace)})
            with trace.open() as stream:
                rows = PROBE["rows"](stream)
        up = {key[2] for key in rows if key[0] == "arc-clone"}
        down = {key[2] for key in rows if key[0] == "arc-drop"}
        self.assertEqual(len(up), 3)
        self.assertEqual(len(down), 3)
        [(op, thread, addr, from_addr)] = [key for key in rows if key[0] == "arc-pair"]
        self.assertEqual(rows[op, thread, addr, from_addr], (1, 0))
        self.assertIn(from_addr, up)
        self.assertIn(addr, down)

    def test_unwinding_retains_two_frames_and_both_pair_sides(self):
        source_text = ARC_CONTROL.replace("int main(void) {", """
__attribute__((noinline)) void level1(unsigned up, const void *ptr, size_t old) {
    ritsu_arc_site(up, ptr, old);
}
__attribute__((noinline)) void level2(unsigned up, const void *ptr, size_t old) {
    level1(up, ptr, old);
}
int main(void) {
""").replace("    ritsu_arc_site(1,", "    level2(1,").replace("    ritsu_arc_site(0,", "    level2(0,")
        with tempfile.TemporaryDirectory() as directory:
            work = Path(directory)
            source, program, trace = (work / name for name in ("control.c", "control", "calls"))
            source.write_text(source_text)
            subprocess.run(["cc", "-O2", "-std=c11", "-Wall", "-Wextra", "-Werror", "-pthread",
                            "-funwind-tables", "-fno-optimize-sibling-calls", "-DRITSU_ARC_SITES", "-DRITSU_ARC_STACKS",
                            source, PROBE["ROOT"] / "perf/copy_sites.c", "-o", program], check=True)
            subprocess.run([program], check=True, env=os.environ | {"RITSU_COPY_SITES": str(trace)})
            with trace.open() as stream:
                rows = PROBE["rows"](stream)
        [pair] = [key for key in rows if key[0] == "arc-pair"]
        self.assertTrue(all(pair[2:]), pair)
        self.assertEqual(pair[2], pair[3])  # Both used the same call instruction in level1.
        self.assertEqual(pair[4], pair[6])  # Likewise level2.
        self.assertNotEqual(pair[5], pair[7])  # Distinct source calls in main.
        self.assertEqual(rows[pair], (1, 0))

    def test_arc_patch_refuses_different_sources(self):
        patch = PROBE["patch_arc"]
        source = PROBE["ARC_UP"] + "\n" + PROBE["ARC_DOWN"]
        self.assertIn("ritsu_note_arc(0, identity, old_size)", patch(source))
        self.assertIn("ritsu_note_arc(1, self.ptr.as_ptr().cast(), old_size)", patch(source))
        with self.assertRaisesRegex(ValueError, "hook anchors changed"):
            patch(source + "\n" + source)

    def test_signed_slopes_reject_incomplete_data(self):
        parse = PROBE["rows"]
        first = parse(["hot-sites-v1", "memmove,main,0x10,0x0,2,80", "complete"])
        second = parse(["hot-sites-v1", "memcpy,other,0x20,0x0,6,900", "complete"])
        self.assertEqual(list(PROBE["slopes"](first, second, 2)), [
            (("memcpy", "other", 32, 0), 3, 450), (("memmove", "main", 16, 0), -1, -40),
        ])
        with self.assertRaisesRegex(ValueError, "missing complete"):
            parse(["hot-sites-v1", "memmove,main,0x10,0x0,2,80"])
        with self.assertRaisesRegex(ValueError, "invalid site record"):
            parse(["hot-sites-v1", "memmove,main,0x10,0x0,2,80", "memmove,main,0x10,0x0,1,40", "complete"])

    def test_plain_slopes_keep_linked_and_library_rows(self):
        fields = list(PROBE["slopes"]({32: (25, 2)}, {32: (49, 5), "[libc.so.6] copy": (18, 0)}, 3))
        self.assertEqual(fields, [(32, 8, 1), ("[libc.so.6] copy", 6, 0)])

    def test_tail_jump_is_not_a_direct_caller(self):
        asm = """\
0000000000400000 <read_head>:
  400000: bl 400020 <__wrap_memcpy>
  400004: ret
0000000000400008 <shift_body>:
  400008: b 400030 <__wrap_memmove>
0000000000400020 <__wrap_memcpy>:
  400020: ret
"""
        code = PROBE["MAP"]["disassemble"](asm.splitlines())
        direct = PROBE["callers"](code)
        self.assertEqual(direct, {("memcpy", 0x400004): ("read_head", 0x400000)})
        self.assertEqual(PROBE["site"](direct, {0x400004: "read_head"}, "memmove", 0x400004),
                         ("[return frame] read_head", 0))


if __name__ == "__main__":
    unittest.main()
