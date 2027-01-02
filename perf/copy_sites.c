// Link this object only into a diagnostic executable, with copy wrappers or Arc hooks.
#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#ifdef RITSU_ARC_STACKS
#include <execinfo.h>
#endif

#define SITES 16384

enum operation { COPY, MOVE, CLONE, DROP, PAIR };
static const char *const names[] = {"memcpy", "memmove", "arc-clone", "arc-drop", "arc-pair"};
struct position { uintptr_t pc, outer, upstream; };
static struct site {
    struct position at, clone;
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

static bool same(struct position a, struct position b) {
    return a.pc == b.pc && a.outer == b.outer && a.upstream == b.upstream;
}

static void record(struct position at, enum operation op, struct position clone, size_t n) {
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
        size_t index = (at.pc ^ (at.pc >> 7) ^ (at.pc >> 16) ^ at.outer
                        ^ at.upstream ^ clone.pc ^ clone.outer ^ clone.upstream) % SITES;
        unsigned scanned;
        for (scanned = 0; scanned < SITES; ++scanned, index = (index + 1) % SITES) {
            struct site *s = &sites[index];
            if (!s->at.pc) {
                s->at = at;
                s->clone = clone;
                s->op = op;
                s->main_thread = main_thread;
            }
            if (s->op == op && s->main_thread == main_thread
                && same(s->at, at) && same(s->clone, clone)) {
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
#ifdef RITSU_ARC_STACKS
    fputs("hot-sites-v2\n", out);
#else
    fputs("hot-sites-v1\n", out);
#endif
    for (size_t i = 0; i < SITES; ++i) {
        struct site *s = &sites[i];
        if (!s->at.pc) continue;
        fprintf(out, "%s,%s,0x%" PRIxPTR ",0x%" PRIxPTR ",%" PRIu64 ",%" PRIu64,
                names[s->op], s->main_thread ? "main" : "other", s->at.pc,
                s->clone.pc, s->calls, s->bytes);
#ifdef RITSU_ARC_STACKS
        fprintf(out, ",0x%" PRIxPTR ",0x%" PRIxPTR ",0x%" PRIxPTR ",0x%" PRIxPTR,
                s->at.outer, s->at.upstream, s->clone.outer, s->clone.upstream);
#endif
        fputc('\n', out);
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
#ifdef RITSU_ARC_STACKS
    // Prime the unwinder before starting the measurement; libc may initialize it on first use.
    void *warm[1];
    if (!backtrace(warm, 1)) abort();
#endif
    atomic_store_explicit(&enabled, true, memory_order_relaxed);
}

// The return PC identifies the caller only for an ordinary call, not a tail call.
#define RETURN_PC ((uintptr_t)__builtin_extract_return_addr(__builtin_return_address(0)))
#ifdef RITSU_ARC_SITES
static _Thread_local struct previous {
    uintptr_t identity;
    struct position at;
    size_t strong;
} clone;

#ifdef RITSU_ARC_STACKS
static void callers(struct position *at) {
    void *frames[8];
    int n = backtrace(frames, 8);
    // Match the same return PC instead of assuming this helper was inlined.
    for (int i = 0; i < n; ++i) {
        if ((uintptr_t)frames[i] != at->pc) continue;
        if (i + 1 < n) at->outer = (uintptr_t)frames[i + 1];
        if (i + 2 < n) at->upstream = (uintptr_t)frames[i + 2];
        return;
    }
}
#endif

__attribute__((noinline)) void ritsu_arc_site(unsigned increment, const void *identity, size_t old) {
    if (!atomic_load_explicit(&enabled, memory_order_relaxed)) {
#ifdef RITSU_COPY_GUARD
        if (increment && window.active) {
            record((struct position){.pc = RETURN_PC}, CLONE, (struct position){0}, 0);
        }
#endif
        return;
    }
    uintptr_t ptr = (uintptr_t)identity;
    struct position at = {.pc = RETURN_PC};
#ifdef RITSU_ARC_STACKS
    callers(&at);
#endif
    if (increment) {
        record(at, CLONE, (struct position){0}, 0);
        clone.identity = ptr;
        clone.at = at;
        clone.strong = old;
    } else {
        record(at, DROP, (struct position){0}, 0);
        // Candidate only: equal counts do not identify which owned handle was dropped.
        if (clone.identity == ptr && old > 1 && old - 1 == clone.strong) {
            record(at, PAIR, clone.at, 0);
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
        record((struct position){.pc = RETURN_PC}, op, (struct position){0}, n); \
        return __real_##name(dst, src, n);                                       \
    }

WRAP(memcpy, COPY)
WRAP(memmove, MOVE)
#endif
