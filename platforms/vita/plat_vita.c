/*
 * The PS Vita's parts of the platform layer. See plat_vita.h.
 *
 * The guest window is one range reserved through kubridge
 * (kuKernelMemReserve). Commit backs pages with main memory and decommit
 * gives them back.
 *
 * kubridge backs each commit with power-of-two blocks of memory and cannot
 * give back part of a block. So the window is backed in units of 64 KB, each
 * its own commit, and a unit is given back when its last page is
 * decommitted. kubridge hands out memory that still holds old data, and the
 * game expects zeroed pages, so pages are cleared when they are committed.
 * gwin.c commits whole ranges that may hold committed pages, so the pages
 * committed are tracked here.
 */
#include <pthread.h>
#include <sched.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

#include <psp2/kernel/sysmem.h>

#include <kubridge.h>

#include "plat_vita.h"

#define PAGE 0x1000u
#define UNIT 0x10000u
#define UNIT_PAGES (UNIT / PAGE)
#define MB (1024u * 1024u)
#define HEADROOM (8u * MB) /* main memory commit leaves free */
#define MAX_UNITS (0x20000000u / UNIT + 16u) /* 512 MB and gwin's guard */
#define MAX_PAGES (MAX_UNITS * UNIT_PAGES)

static unsigned char *g_base;
static SceUID g_block = -1;
static uint32_t g_pages;
static uint8_t g_committed[MAX_PAGES / 8];
static uint8_t g_unit_pages[MAX_UNITS]; /* committed pages in each unit */
static pthread_mutex_t g_mem_lock = PTHREAD_MUTEX_INITIALIZER;

static int is_committed(uint32_t p)
{
	return g_committed[p >> 3] & (1u << (p & 7));
}

void *vita_reserve(size_t size)
{
	void *addr = NULL;
	size_t whole = (size + MB - 1) & ~(size_t)(MB - 1);

	if (g_base || whole / PAGE > MAX_PAGES)
		return NULL;
	g_block = kuKernelMemReserve(&addr, whole,
				     SCE_KERNEL_MEMBLOCK_TYPE_USER_RW);
	if (g_block < 0)
		return NULL;
	g_base = (unsigned char *)addr;
	g_pages = (uint32_t)(whole / PAGE);
	atexit(vita_release);
	return addr;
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

/*
 * Whether main memory can back the units [lo, hi) of pages needs. kubridge
 * must never run out part way through a commit, and the headroom is what
 * the C heap and new thread stacks can still take.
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
	memset(&info, 0, sizeof info);
	info.size = sizeof info;
	return sceKernelGetFreeMemorySize(&info) >= 0 && info.size_user > 0 &&
	       (size_t)info.size_user >= need + HEADROOM;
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
		if (!g_unit_pages[u] &&
		    kuKernelMemCommit(g_base + (size_t)u * UNIT, UNIT,
				      KU_KERNEL_PROT_READ |
					      KU_KERNEL_PROT_WRITE,
				      NULL) < 0)
			return 0;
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
			kuKernelMemDecommit(g_base + (size_t)u * UNIT, UNIT);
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

/* Gives the window back. Runs at exit(). */
void vita_release(void)
{
	pthread_mutex_lock(&g_mem_lock);
	if (g_base) {
		decommit_locked(0, g_pages);
		sceKernelFreeMemBlock(g_block);
		g_base = NULL;
		g_pages = 0;
		g_block = -1;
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

void vita_wait32(volatile uint32_t *addr, uint32_t expected, uint32_t ms)
{
	uint32_t b = wait_bucket((uintptr_t)addr);

	pthread_mutex_lock(&g_wait_lock[b]);
	if (__atomic_load_n(addr, __ATOMIC_SEQ_CST) == expected) {
		if (ms == ~0u) {
			pthread_cond_wait(&g_wait_cond[b], &g_wait_lock[b]);
		} else {
			struct timespec t;

			clock_gettime(CLOCK_REALTIME, &t);
			t.tv_sec += (time_t)(ms / 1000);
			t.tv_nsec += (long)(ms % 1000) * 1000000L;
			if (t.tv_nsec >= 1000000000L) {
				t.tv_nsec -= 1000000000L;
				++t.tv_sec;
			}
			pthread_cond_timedwait(&g_wait_cond[b],
					       &g_wait_lock[b], &t);
		}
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
