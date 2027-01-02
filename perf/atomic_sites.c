// Linked only to the counted server. No allocation, locks or Rust calls on the probe path.
#include <stdint.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>

#define SLOTS 65536
static struct {
    _Atomic uintptr_t key;
    _Atomic unsigned long count;
} sites[SLOTS];
static atomic_int enabled, active;
static _Thread_local int control;
static void dump(void);

__attribute__((noinline)) void atomic_site(unsigned op) {
    if (op == 100 || op == 102) {
        control = op == 100;
        atomic_store(&enabled, 1);
        return;
    }
    if (op == 101) {
        atomic_store(&enabled, 0);
        while (atomic_load(&active)) {}
        dump();
        return;
    }
    if (control || !atomic_load(&enabled)) return;
    atomic_fetch_add(&active, 1);
    if (!atomic_load(&enabled)) {
        atomic_fetch_sub(&active, 1);
        return;
    }
    uintptr_t pc = (uintptr_t)__builtin_return_address(0) - 4;
    uintptr_t key = pc * 32 + op;
    unsigned at = (pc / 4) % SLOTS;
    for (unsigned i = 0; i < SLOTS; i++, at = (at + 1) % SLOTS) {
        uintptr_t old = atomic_load_explicit(&sites[at].key, memory_order_relaxed);
        if (!old) atomic_compare_exchange_strong(&sites[at].key, &old, key);
        if (!old || old == key) {
            atomic_fetch_add_explicit(&sites[at].count, 1, memory_order_relaxed);
            atomic_fetch_sub(&active, 1);
            return;
        }
    }
    abort();
}

static void dump(void) {
    FILE *out = fopen(getenv("ATOMIC_SITES"), "w");
    if (!out) abort();
    for (int i = 0; i < SLOTS; i++) {
        uintptr_t key = atomic_load(&sites[i].key);
        if (key) fprintf(out, "%#lx %lu %lu\n", (unsigned long)(key / 32),
                         (unsigned long)(key % 32), atomic_load(&sites[i].count));
    }
    if (fclose(out)) abort();
}
