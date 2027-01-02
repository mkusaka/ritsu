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

static void *worker(void *arg) {
    memcpy(dest, arg, 24);
    return NULL;
}

int main(void) {
    source[0] = 42;
    // This store is not a copy call; neither is the comparison after the copy.
    memcpy(dest, source, 96);
    assert(dest[0] == 42);
    memmove(dest + 1, dest, 31);
    assert(dest[1] == 42);
    pthread_t thread;
    assert(!pthread_create(&thread, NULL, worker, source));
    assert(!pthread_join(thread, NULL));
    assert(dest[0] == 42);
}
"""


class CopySites(unittest.TestCase):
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
        self.assertEqual(len(rows), 3)
        self.assertEqual({key[:2]: value for key, value in rows.items()}, {
            ("memcpy", "main"): (1, 96), ("memcpy", "other"): (1, 24),
            ("memmove", "main"): (1, 31),
        })

    def test_signed_slopes_reject_incomplete_data(self):
        parse = PROBE["rows"]
        first = parse(["copy-sites-v1", "memmove,main,0x10,2,80", "complete"])
        second = parse(["copy-sites-v1", "memcpy,other,0x20,6,900", "complete"])
        self.assertEqual(list(PROBE["slopes"](first, second, 2)), [
            (("memcpy", "other", 32), 3, 450), (("memmove", "main", 16), -1, -40),
        ])
        with self.assertRaisesRegex(ValueError, "missing complete"):
            parse(["copy-sites-v1", "memmove,main,0x10,2,80"])
        with self.assertRaisesRegex(ValueError, "invalid copy record"):
            parse(["copy-sites-v1", "memmove,main,0x10,2,80", "memmove,main,0x10,1,40", "complete"])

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
        self.assertEqual(PROBE["callers"](asm.splitlines()), {("memcpy", 0x400004): ("read_head", 0x400000)})


if __name__ == "__main__":
    unittest.main()
