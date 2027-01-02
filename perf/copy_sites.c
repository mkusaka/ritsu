// Link this object only into a diagnostic executable, with copy wrappers or Arc hooks.
#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define SITES 16384

enum operation { COPY, MOVE, CLONE, DROP, PAIR };
static const char *const names[] = {"memcpy", "memmove", "arc-clone", "arc-drop", "arc-pair"};
static struct site {
    uintptr_t pc, clone_pc;
    enum operation op;
    bool main_thread;
    uint64_t calls, bytes;
} sites[SITES];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static atomic_bool enabled;
static _Thread_local bool main_thread;
static FILE *out;

#ifdef RITSU_COPY_GUARD
static _Thread_local struct window {
    bool active;
    size_t bytes, increments;
} window;

int ritsu_copy_guard_begin(void) {
    if (window.active) return 0;
    window = (struct window){.active = true};
    return 1;
}

void ritsu_copy_guard_end(size_t *bytes, size_t *increments) {
    if (!window.active) abort();
    window.active = false;
    *bytes = window.bytes;
    *increments = window.increments;
}
#endif

static void record(uintptr_t pc, enum operation op, uintptr_t clone_pc, size_t n) {
#ifdef RITSU_COPY_GUARD
    if (window.active) {
        if (op == COPY || op == MOVE) {
            if (SIZE_MAX - window.bytes < n) abort();
            window.bytes += n;
        } else if (op == CLONE) {
            if (window.increments == SIZE_MAX) abort();
            ++window.increments;
        }
    }
#endif
    if (!atomic_load_explicit(&enabled, memory_order_relaxed)) return;
    if (pthread_mutex_lock(&lock)) abort();
    if (atomic_load_explicit(&enabled, memory_order_relaxed)) {
        size_t index = (pc ^ (pc >> 7) ^ (pc >> 16) ^ clone_pc) % SITES;
        unsigned scanned;
        for (scanned = 0; scanned < SITES; ++scanned, index = (index + 1) % SITES) {
            struct site *s = &sites[index];
            if (!s->pc) {
                s->pc = pc;
                s->clone_pc = clone_pc;
                s->op = op;
                s->main_thread = main_thread;
            }
            if (s->pc == pc && s->op == op && s->clone_pc == clone_pc
                && s->main_thread == main_thread) {
                if (s->calls == UINT64_MAX || UINT64_MAX - s->bytes < n) abort();
                ++s->calls;
                s->bytes += n;
                break;
            }
        }
        if (scanned == SITES) abort();
    }
    if (pthread_mutex_unlock(&lock)) abort();
}

static void finish(void) {
    if (pthread_mutex_lock(&lock)) abort();
    atomic_store_explicit(&enabled, false, memory_order_relaxed);
    if (pthread_mutex_unlock(&lock)) abort();
    fputs("hot-sites-v1\n", out);
    for (size_t i = 0; i < SITES; ++i) {
        struct site *s = &sites[i];
        if (s->pc) fprintf(out, "%s,%s,0x%" PRIxPTR ",0x%" PRIxPTR ",%" PRIu64 ",%" PRIu64 "\n",
                           names[s->op], s->main_thread ? "main" : "other", s->pc,
                           s->clone_pc, s->calls, s->bytes);
    }
    if (fputs("complete\n", out) < 0 || ferror(out) || fclose(out)) abort();
}

__attribute__((constructor)) static void start(void) {
    const char *output = getenv("RITSU_COPY_SITES");
    if (!output) return;
    out = fopen(output, "w");
    if (!out) abort();
    main_thread = true;
    if (atexit(finish)) abort();
    atomic_store_explicit(&enabled, true, memory_order_relaxed);
}

// The return PC identifies the caller only for an ordinary call, not a tail call.
#define RETURN_PC ((uintptr_t)__builtin_extract_return_addr(__builtin_return_address(0)))
#ifdef RITSU_ARC_SITES
static _Thread_local struct previous {
    uintptr_t identity, pc;
    size_t strong;
} clone;

__attribute__((noinline)) void ritsu_arc_site(unsigned increment, const void *identity, size_t old) {
    if (!atomic_load_explicit(&enabled, memory_order_relaxed)) {
#ifdef RITSU_COPY_GUARD
        if (increment && window.active) {
            record(RETURN_PC, CLONE, 0, 0);
        }
#endif
        return;
    }
    uintptr_t pc = RETURN_PC, ptr = (uintptr_t)identity;
    if (increment) {
        record(pc, CLONE, 0, 0);
        clone.identity = ptr;
        clone.pc = pc;
        clone.strong = old;
    } else {
        record(pc, DROP, 0, 0);
        // Candidate only: equal counts do not identify which owned handle was dropped.
        if (clone.identity == ptr && old > 1 && old - 1 == clone.strong) {
            record(pc, PAIR, clone.pc, 0);
        }
        clone.identity = 0;
    }
}
#endif
#if defined(RITSU_COPY_GUARD) && defined(__APPLE__)
// The macOS control calls the wrapper explicitly; it does not test linker interception.
#include <string.h>
void *__real_memcpy(void *dst, const void *src, size_t n) { return memcpy(dst, src, n); }
void *__real_memmove(void *dst, const void *src, size_t n) { return memmove(dst, src, n); }
#endif
#if !defined(RITSU_ARC_SITES) || defined(RITSU_COPY_GUARD)
#define WRAP(name, op)                                                           \
    void *__real_##name(void *, const void *, size_t);                            \
    __attribute__((noinline))                                                    \
    void *__wrap_##name(void *dst, const void *src, size_t n) {                    \
        record(RETURN_PC, op, 0, n);                                             \
        return __real_##name(dst, src, n);                                       \
    }

WRAP(memcpy, COPY)
WRAP(memmove, MOVE)
#endif
