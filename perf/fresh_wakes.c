// Linked only into the counted server, beside the pinned atomic_sites.c.
#include <execinfo.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/syscall.h>
#include <unistd.h>

// The connection wrapper saves this in the future across Pending, not on its worker.
static _Thread_local unsigned stage;
unsigned fresh_stage(unsigned next) {
    unsigned previous = stage;
    stage = next;
    return previous;
}

static struct wake {
    void *stack[32];
    unsigned op;
    long tid;
    int depth;
} wakes[16384];
static atomic_uint next_wake;

static void record_wake(unsigned op) {
    unsigned at = atomic_fetch_add(&next_wake, 1);
    if (at >= sizeof wakes / sizeof *wakes) abort();
    struct wake *w = &wakes[at];
    w->op = op;
    w->tid = syscall(SYS_gettid);
    w->depth = backtrace(w->stack, 32);
}

static void dump_wakes(void) {
    FILE *f = fopen(getenv("FRESH_WAKES"), "w");
    if (!f) abort();
    for (unsigned i = 0; i < atomic_load(&next_wake); ++i) {
        struct wake *w = &wakes[i];
        fprintf(f, "%ld %u", w->tid, w->op);
        for (int j = 0; j < w->depth; ++j)
            fprintf(f, " %#lx", (unsigned long)(uintptr_t)w->stack[j] - 4);
        fputc('\n', f);
    }
    if (fclose(f)) abort();
}
