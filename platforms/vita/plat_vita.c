/*
 * The PS Vita's parts of the platform layer. See plat_vita.h.
 *
 * The guest window is a fixed range of addresses that nothing else uses.
 * It is backed in units of 1 MB. Each unit is an ordinary memory block
 * placed at its address with kuKernelAllocMemBlock, allocated when its
 * first page is committed and freed when its last page is decommitted.
 *
 * kubridge can also reserve a range and commit pages inside it
 * (kuKernelMemReserve). That is not used: on firmware 3.60, freeing such a
 * range after any commit hangs the console.
 *
 * The game expects zeroed pages, and a unit can hold old data, so pages are
 * cleared when they are committed. gwin.c commits whole ranges that may
 * hold committed pages, so the pages committed are tracked here.
 */
#include <pthread.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <psp2/kernel/cpu.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>

#include <kubridge.h>

#include "plat_vita.h"

#define PAGE 0x1000u
#define MB (1024u * 1024u)
#define KB 1024u
#define UNIT (g_unit)
#define UNIT_PAGES (g_unit / PAGE)
#define UNIT_MIN (64u * KB)
#define UNIT_DEFAULT (256u * KB)
#define HEADROOM (8u * MB) /* main memory commit leaves free */
#define MAX_WINDOW (0x20000000u + MB) /* 512 MB and gwin's guard */
#define MAX_UNITS (MAX_WINDOW / UNIT_MIN)
#define MAX_PAGES (MAX_WINDOW / PAGE)
#define HAS_VBASE 0x1u /* SceKernelAllocMemBlockKernelOpt.attr */

/*
 * Where the window may go. The system places its own blocks from
 * 0x81000000 up and the console has 365 MB to place, so these stay free.
 */
static const uintptr_t g_bases[] = { 0xA0000000u, 0x98000000u };

/*
 * The window is backed one unit at a time, and a unit goes back to the
 * system when its last page is decommitted. A unit with one page in use
 * holds all of its memory, so a small unit wastes less.
 * FFXI_VITA_UNIT_KB sets it: a power of two from 64 to 1024.
 */
static uint32_t g_unit = UNIT_DEFAULT;

static unsigned char *g_base;
static uint32_t g_pages;
static uint8_t g_committed[MAX_PAGES / 8];
static uint16_t g_unit_pages[MAX_UNITS]; /* committed pages in each unit */
static SceUID g_unit_block[MAX_UNITS];
static pthread_mutex_t g_mem_lock = PTHREAD_MUTEX_INITIALIZER;

static int is_committed(uint32_t p)
{
	return g_committed[p >> 3] & (1u << (p & 7));
}

static SceUID unit_alloc(uintptr_t addr)
{
	SceKernelAllocMemBlockKernelOpt opt;

	memset(&opt, 0, sizeof(opt));
	opt.size = sizeof(opt);
	opt.attr = HAS_VBASE;
	opt.field_C = (SceUInt32)addr;
	return kuKernelAllocMemBlock(
		"xi guest", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, UNIT, &opt);
}

/* Whether a window of `units` at `base` can be placed at both ends. */
static int base_works(uintptr_t base, uint32_t units)
{
	SceUID lo = unit_alloc(base);
	SceUID hi = unit_alloc(base + (uintptr_t)(units - 1) * UNIT);

	if (lo >= 0)
		sceKernelFreeMemBlock(lo);
	if (hi >= 0)
		sceKernelFreeMemBlock(hi);
	return lo >= 0 && hi >= 0;
}

static void unit_from_env(void)
{
	const char *e = getenv("FFXI_VITA_UNIT_KB");
	uint32_t kb = e ? (uint32_t)strtoul(e, NULL, 10) : 0;

	if (kb >= UNIT_MIN / KB && kb <= MB / KB && !(kb & (kb - 1)))
		g_unit = kb * KB;
}

unsigned int vita_unit_kb(void)
{
	return g_unit / KB;
}

void *vita_reserve(size_t size)
{
	size_t whole;
	uint32_t units;

	if (g_base || !size || size > MAX_WINDOW)
		return NULL;
	unit_from_env();
	whole = (size + UNIT - 1) & ~(size_t)(UNIT - 1);
	units = (uint32_t)(whole / UNIT);
	for (size_t i = 0; i < sizeof(g_bases) / sizeof(g_bases[0]); ++i) {
		if (!base_works(g_bases[i], units))
			continue;
		g_base = (unsigned char *)g_bases[i];
		g_pages = units * UNIT_PAGES;
		return g_base;
	}
	return NULL;
}

static int page_range(void *ptr, size_t size, uint32_t *lo, uint32_t *hi)
{
	size_t off = (size_t)((unsigned char *)ptr - g_base);

	if (!g_base || (unsigned char *)ptr < g_base)
		return 0;
	*lo = (uint32_t)(off / PAGE);
	*hi = (uint32_t)((off + size + PAGE - 1) / PAGE);
	return *hi <= g_pages;
}

/* Commits that may use the headroom, while above zero. */
static int g_use_headroom;

void vita_commit_headroom(int use)
{
	__atomic_add_fetch(&g_use_headroom, use ? 1 : -1, __ATOMIC_SEQ_CST);
}

void vita_window_use(unsigned int *units_mb, unsigned int *pages_mb)
{
	uint32_t units = 0, pages = 0;

	pthread_mutex_lock(&g_mem_lock);
	for (uint32_t u = 0; u < g_pages / UNIT_PAGES; ++u) {
		units += g_unit_pages[u] != 0;
		pages += g_unit_pages[u];
	}
	pthread_mutex_unlock(&g_mem_lock);
	*units_mb = (unsigned int)((uint64_t)units * UNIT / MB);
	*pages_mb = pages / (MB / PAGE);
}

unsigned int vita_free_mb(void)
{
	SceKernelFreeMemorySizeInfo info;

	memset(&info, 0, sizeof(info));
	info.size = sizeof(info);
	if (sceKernelGetFreeMemorySize(&info) < 0 || info.size_user < 0)
		return 0;
	return (unsigned int)((size_t)info.size_user / MB);
}

/*
 * Whether main memory can back the units the pages [lo, hi) need. The
 * headroom is what the C heap and new thread stacks can still take, so a
 * thread's stack may use it (vita_commit_headroom).
 */
static int have_room(uint32_t lo, uint32_t hi)
{
	SceKernelFreeMemorySizeInfo info;
	size_t need = 0;

	for (uint32_t u = lo / UNIT_PAGES; u <= (hi - 1) / UNIT_PAGES; ++u)
		if (!g_unit_pages[u])
			need += UNIT;
	if (!need)
		return 1;
	memset(&info, 0, sizeof(info));
	info.size = sizeof(info);
	return sceKernelGetFreeMemorySize(&info) >= 0 && info.size_user > 0 &&
	       (size_t)info.size_user >=
		       need + (__atomic_load_n(&g_use_headroom,
					       __ATOMIC_SEQ_CST) ?
				       0 :
				       HEADROOM);
}

static int commit_locked(uint32_t lo, uint32_t hi)
{
	if (lo >= hi)
		return 1;
	if (!have_room(lo, hi))
		return 0;
	for (uint32_t p = lo; p < hi; ++p) {
		uint32_t u = p / UNIT_PAGES;

		if (is_committed(p))
			continue;
		if (!g_unit_pages[u]) {
			SceUID id = unit_alloc((uintptr_t)g_base +
					       (uintptr_t)u * UNIT);

			if (id < 0)
				return 0;
			g_unit_block[u] = id;
		}
		memset(g_base + (size_t)p * PAGE, 0, PAGE);
		g_committed[p >> 3] |= (uint8_t)(1u << (p & 7));
		g_unit_pages[u]++;
	}
	return 1;
}

static void decommit_locked(uint32_t lo, uint32_t hi)
{
	for (uint32_t p = lo; p < hi; ++p) {
		uint32_t u = p / UNIT_PAGES;

		if (!is_committed(p))
			continue;
		g_committed[p >> 3] &= (uint8_t)~(1u << (p & 7));
		if (!--g_unit_pages[u])
			sceKernelFreeMemBlock(g_unit_block[u]);
	}
}

int vita_commit(void *ptr, size_t size)
{
	uint32_t lo, hi;
	int ok;

	if (!page_range(ptr, size, &lo, &hi))
		return 0;
	pthread_mutex_lock(&g_mem_lock);
	ok = commit_locked(lo, hi);
	pthread_mutex_unlock(&g_mem_lock);
	return ok;
}

void vita_decommit(void *ptr, size_t size)
{
	uint32_t lo, hi;

	if (!page_range(ptr, size, &lo, &hi))
		return;
	pthread_mutex_lock(&g_mem_lock);
	decommit_locked(lo, hi);
	pthread_mutex_unlock(&g_mem_lock);
}

/* Frees every unit. The system also does this when the process ends. */
void vita_release(void)
{
	pthread_mutex_lock(&g_mem_lock);
	if (g_base) {
		decommit_locked(0, g_pages);
		g_base = NULL;
		g_pages = 0;
	}
	pthread_mutex_unlock(&g_mem_lock);
}

/*
 * No futex. Each bucket of addresses has a mutex and a condition variable. A
 * waiter checks the value and sleeps under the mutex, and a waker takes the
 * mutex before it broadcasts, so no wake is lost. Other addresses in a
 * bucket wake too.
 */
#define WAIT_BUCKETS 64u
static pthread_mutex_t g_wait_lock[WAIT_BUCKETS];
static pthread_cond_t g_wait_cond[WAIT_BUCKETS];
static pthread_once_t g_wait_once = PTHREAD_ONCE_INIT;

static void wait_init(void)
{
	for (uint32_t i = 0; i < WAIT_BUCKETS; ++i) {
		pthread_mutex_init(&g_wait_lock[i], NULL);
		pthread_cond_init(&g_wait_cond[i], NULL);
	}
}

static uint32_t wait_bucket(uintptr_t a)
{
	pthread_once(&g_wait_once, wait_init);
	return (uint32_t)((a >> 2) ^ (a >> 9)) & (WAIT_BUCKETS - 1u);
}

/* Waits that ended on the recheck with the value changed and no wake seen. */
volatile uint32_t vita_wait_missed;

/*
 * A wait with no limit still rechecks the value every 100 ms, so a wake
 * that never arrives delays a thread and does not hang it.
 */
#define WAIT_RECHECK_MS 100u

void vita_wait32(volatile uint32_t *addr, uint32_t expected, uint32_t ms)
{
	uint32_t b = wait_bucket((uintptr_t)addr);
	uint32_t slice = ms < WAIT_RECHECK_MS ? ms : WAIT_RECHECK_MS;

	pthread_mutex_lock(&g_wait_lock[b]);
	while (__atomic_load_n(addr, __ATOMIC_SEQ_CST) == expected) {
		struct timespec t;
		int r;

		clock_gettime(CLOCK_REALTIME, &t);
		t.tv_sec += (time_t)(slice / 1000);
		t.tv_nsec += (long)(slice % 1000) * 1000000L;
		if (t.tv_nsec >= 1000000000L) {
			t.tv_nsec -= 1000000000L;
			++t.tv_sec;
		}
		r = pthread_cond_timedwait(&g_wait_cond[b], &g_wait_lock[b],
					   &t);
		if (!r || ms != ~0u)
			break;
		if (__atomic_load_n(addr, __ATOMIC_SEQ_CST) != expected)
			__atomic_add_fetch(&vita_wait_missed, 1,
					   __ATOMIC_RELAXED);
	}
	pthread_mutex_unlock(&g_wait_lock[b]);
}

void vita_wake_all32(volatile uint32_t *addr)
{
	uint32_t b = wait_bucket((uintptr_t)addr);

	pthread_mutex_lock(&g_wait_lock[b]);
	pthread_cond_broadcast(&g_wait_cond[b]);
	pthread_mutex_unlock(&g_wait_lock[b]);
}

/*
 * The fourth core. The system keeps it for itself unless a plugin such as
 * CapUnlocker lets applications use it. Each thread then asks for all four,
 * since a new thread starts with the three user cores.
 */
static int g_cores_mask;

void vita_cores_init(void)
{
	const char *e = getenv("FFXI_VITA_CORE4");
	int all = SCE_KERNEL_CPU_MASK_USER_ALL | SCE_KERNEL_CPU_MASK_SYSTEM;
	int r;

	if (e && e[0] == '0') {
		fprintf(stderr,
			"[vita] fourth core: off (FFXI_VITA_CORE4=0)\n");
		return;
	}
	r = sceKernelChangeThreadCpuAffinityMask(sceKernelGetThreadId(), all);
	if (r < 0) {
		fprintf(stderr,
			"[vita] fourth core: not available (%08x), three cores in use\n",
			(unsigned int)r);
		return;
	}
	g_cores_mask = all;
	fprintf(stderr,
		"[vita] fourth core: available, threads may use all four\n");
}

void vita_thread_cores(void)
{
	if (g_cores_mask)
		sceKernelChangeThreadCpuAffinityMask(sceKernelGetThreadId(),
						     g_cores_mask);
}
