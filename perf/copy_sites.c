// Link this object only into a diagnostic executable with --wrap=memcpy and --wrap=memmove.
#include <inttypes.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>

#define SITES 16384

enum operation { COPY, MOVE };
static const char *const names[] = {"memcpy", "memmove"};
static struct site {
    uintptr_t pc;
    enum operation op;
    bool main_thread;
    uint64_t calls, bytes;
} sites[SITES];
static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
static atomic_bool enabled;
static _Thread_local bool main_thread;
static FILE *out;

static void record(uintptr_t pc, enum operation op, size_t n) {
    if (!atomic_load_explicit(&enabled, memory_order_relaxed)) return;
    if (pthread_mutex_lock(&lock)) abort();
    if (atomic_load_explicit(&enabled, memory_order_relaxed)) {
        size_t index = (pc ^ (pc >> 7) ^ (pc >> 16)) % SITES;
        unsigned scanned;
        for (scanned = 0; scanned < SITES; ++scanned, index = (index + 1) % SITES) {
            struct site *s = &sites[index];
            if (!s->pc) {
                s->pc = pc;
                s->op = op;
                s->main_thread = main_thread;
            }
            if (s->pc == pc && s->op == op && s->main_thread == main_thread) {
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
    fputs("copy-sites-v1\n", out);
    for (size_t i = 0; i < SITES; ++i) {
        struct site *s = &sites[i];
        if (s->pc) fprintf(out, "%s,%s,0x%" PRIxPTR ",%" PRIu64 ",%" PRIu64 "\n",
                           names[s->op], s->main_thread ? "main" : "other", s->pc,
                           s->calls, s->bytes);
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
#define WRAP(name, op)                                                           \
    void *__real_##name(void *, const void *, size_t);                            \
    __attribute__((noinline))                                                    \
    void *__wrap_##name(void *dst, const void *src, size_t n) {                    \
        record((uintptr_t)__builtin_extract_return_addr(                          \
                   __builtin_return_address(0)), op, n);                         \
        return __real_##name(dst, src, n);                                       \
    }

WRAP(memcpy, COPY)
WRAP(memmove, MOVE)
