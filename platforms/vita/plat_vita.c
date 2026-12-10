/*
 * The PS Vita's parts of the platform layer. See plat_vita.h.
 *
 * The guest window is one range reserved through kubridge
 * (kuKernelMemReserve). Commit backs pages with main memory and decommit
 * gives them back. kubridge hands out pages that still hold old data, and
 * the game expects zeroed ones, so commit clears them. gwin.c commits whole
 * ranges that may hold committed pages, so the pages committed are tracked
 * here and only the others are touched.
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
#define MB (1024u * 1024u)
#define HEADROOM (8u * MB) /* main memory commit leaves free */
#define MAX_PAGES (0x20000000u / PAGE + 256u) /* 512 MB and gwin's guard */

static unsigned char *g_base;
static SceUID g_block = -1;
static uint32_t g_pages;
static uint8_t g_committed[MAX_PAGES / 8];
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

/*
 * Runs fn over each run of pages in [lo, hi) whose committed state is
 * `state`. Stops at the first failure and returns 0.
 */
static int each_run(uint32_t lo, uint32_t hi, int state,
		    int (*fn)(uint32_t lo, uint32_t hi))
{
	uint32_t p = lo;

	while (p < hi) {
		uint32_t end;

		if (!!is_committed(p) != state) {
			++p;
			continue;
		}
		for (end = p + 1; end < hi && !!is_committed(end) == state;
		     ++end) {
		}
		if (!fn(p, end))
			return 0;
		p = end;
	}
	return 1;
}

static int commit_run(uint32_t lo, uint32_t hi)
{
	unsigned char *at = g_base + (size_t)lo * PAGE;
	size_t size = (size_t)(hi - lo) * PAGE;
	SceKernelFreeMemorySizeInfo info;

	/*
	 * Never let kubridge run out of memory part way through a commit.
	 * After one that did, freeing the window hung the console, at exit
	 * too. The headroom is also what the C heap and new thread stacks
	 * can still take.
	 */
	memset(&info, 0, sizeof info);
	info.size = sizeof info;
	if (sceKernelGetFreeMemorySize(&info) < 0 ||
	    info.size_user < 0 ||
	    (size_t)info.size_user < size + HEADROOM)
		return 0;
	if (kuKernelMemCommit(at, size,
			      KU_KERNEL_PROT_READ | KU_KERNEL_PROT_WRITE,
			      NULL) < 0)
		return 0;
	memset(at, 0, size);
	for (uint32_t p = lo; p < hi; ++p)
		g_committed[p >> 3] |= (uint8_t)(1u << (p & 7));
	return 1;
}

static int decommit_run(uint32_t lo, uint32_t hi)
{
	kuKernelMemDecommit(g_base + (size_t)lo * PAGE,
			    (size_t)(hi - lo) * PAGE);
	for (uint32_t p = lo; p < hi; ++p)
		g_committed[p >> 3] &= (uint8_t)~(1u << (p & 7));
	return 1;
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

int vita_commit(void *ptr, size_t size)
{
	uint32_t lo, hi;
	int ok;

	if (!page_range(ptr, size, &lo, &hi))
		return 0;
	pthread_mutex_lock(&g_mem_lock);
	ok = each_run(lo, hi, 0, commit_run);
	pthread_mutex_unlock(&g_mem_lock);
	return ok;
}

void vita_decommit(void *ptr, size_t size)
{
	uint32_t lo, hi;

	if (!page_range(ptr, size, &lo, &hi))
		return;
	pthread_mutex_lock(&g_mem_lock);
	each_run(lo, hi, 1, decommit_run);
	pthread_mutex_unlock(&g_mem_lock);
}

/*
 * Gives the window back. A process that ended with it reserved hung the
 * console, so this runs at exit().
 */
void vita_release(void)
{
	pthread_mutex_lock(&g_mem_lock);
	if (g_base) {
		each_run(0, g_pages, 1, decommit_run);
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
