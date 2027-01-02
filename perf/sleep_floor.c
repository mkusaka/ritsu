// Linux: one quiet, interruptible reactor wait per sleep. No runtime or second clock.
#define _GNU_SOURCE
#ifdef NDEBUG
#error This probe requires assertions
#endif
#include <assert.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/epoll.h>
#include <sys/eventfd.h>
#include <sys/resource.h>
#include <time.h>
#include <unistd.h>

static int64_t now(clockid_t clock) {
    struct timespec ts;
    assert(clock_gettime(clock, &ts) == 0);
    return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static int compare(const void *a, const void *b) {
    int64_t x = *(const int64_t *)a, y = *(const int64_t *)b;
    return (x > y) - (x < y);
}

int main(void) {
    enum { N = 3000, NS = 1000000 };
    int64_t late[N];
    struct rusage start, end;
    int queue = epoll_create1(EPOLL_CLOEXEC);
    int bell = eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC);
    struct epoll_event event = {.events = EPOLLIN | EPOLLET};
    assert(queue >= 0 && bell >= 0);
    assert(epoll_ctl(queue, EPOLL_CTL_ADD, bell, &event) == 0);
    int64_t cpu = 0;
    for (int i = -100; i < N; ++i) {
        if (i == 0) {
            assert(getrusage(RUSAGE_SELF, &start) == 0);
            cpu = now(CLOCK_PROCESS_CPUTIME_ID);
        }
        int64_t due = now(CLOCK_MONOTONIC) + NS;
        struct timespec timeout = {.tv_nsec = NS};
        assert(epoll_pwait2(queue, &event, 1, &timeout, NULL) == 0);
        int64_t excess = now(CLOCK_MONOTONIC) - due;
        assert(excess >= 0);
        if (i >= 0) late[i] = excess;
    }
    cpu = now(CLOCK_PROCESS_CPUTIME_ID) - cpu;
    assert(getrusage(RUSAGE_SELF, &end) == 0 && cpu > 0);
    qsort(late, N, sizeof(*late), compare);
    printf("%d %lld %lld %lld %ld %ld\n", N, (long long)cpu,
           (long long)late[N * 99 / 100 - 1], (long long)late[N - 1],
           end.ru_nvcsw - start.ru_nvcsw, end.ru_nivcsw - start.ru_nivcsw);
    close(bell);
    close(queue);
}
