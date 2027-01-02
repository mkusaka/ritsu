// Sample the pilot executable only, on runners without PMU overflow interrupts.
#define _GNU_SOURCE
#include <assert.h>
#include <link.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/time.h>
#include <unistd.h>

static unsigned short *bins;
static size_t count;
static uintptr_t start;

static int text(struct dl_phdr_info *info, size_t size, void *unused) {
    (void)size;
    (void)unused;
    if (*info->dlpi_name) return 0;
    for (int i = 0; i < info->dlpi_phnum; ++i) {
        const ElfW(Phdr) *p = &info->dlpi_phdr[i];
        if (p->p_type != PT_LOAD || !(p->p_flags & PF_X)) continue;
        start = p->p_vaddr;
        count = (p->p_memsz + 1) / 2;
        bins = calloc(count, sizeof(*bins));
        assert(bins && profil(bins, 2 * count, info->dlpi_addr + start, 65536) == 0);
        return 1;
    }
    return 0;
}

__attribute__((constructor)) static void begin(void) {
    assert(dl_iterate_phdr(text, NULL) == 1);
}

__attribute__((destructor)) static void finish(void) {
    const struct itimerval off = {0};
    assert(setitimer(ITIMER_PROF, &off, NULL) == 0);
    for (size_t i = 0; i < count; ++i)
        if (bins[i]) printf("0x%lx %u\n", (unsigned long)(start + 2 * i), bins[i]);
}
