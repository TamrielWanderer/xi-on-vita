/*
 * A 1000 Hz sampling profiler for the calling thread on Linux and macOS:
 * FFXI_SAMPLE=<file>. Writes the same FXSAMPL1 format as sampler_win.c so
 * tools/debug/sample_report.py resolves RVAs against `nm` (--base 0 on
 * Linux PIE, --base 0x100000000 on macOS).
 *
 * Linux uses a per-thread POSIX timer (CLOCK_THREAD_CPUTIME_ID, or
 * CLOCK_MONOTONIC when FFXI_SAMPLE_WALL=1) targeted at the calling thread via
 * SIGEV_THREAD_ID. macOS and hosts without SIGEV_THREAD_ID fall back to
 * ITIMER_PROF filtered by thread identity.
 *
 * The SIGPROF handler walks frame pointers strictly inside the active stack
 * and pushes records into a lock-free SPSC ring buffer. A writer thread drains
 * the ring to disk so the signal handler makes no unsafe calls.
 *
 * File: "FXSAMPL1", then records { u32 count; u32 rva[count]; }.
 */
#ifndef _GNU_SOURCE
#define _GNU_SOURCE
#endif

#include <errno.h>
#include <pthread.h>
#include <signal.h>
#include <stdatomic.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/time.h>
#include <time.h>
#include <unistd.h>

#if defined(__APPLE__)
#include <mach-o/getsect.h>
#include <mach-o/ldsyms.h>
#include <sys/ucontext.h>
#else
#include <ucontext.h>
#endif

#if defined(__linux__)
#include <link.h>
#include <sys/syscall.h>
#endif

#include "sampler.h"

#define SAMPLE_DEPTH 24u
#define OUTSIDE 0xFFFFFFFFu
#define RING_WORDS (1u << 18) /* 1 MB: ~10 s of 1000 Hz samples */
#define RING_MASK (RING_WORDS - 1u)

#if defined(__aarch64__)
#define FP_ALIGN 16u
#else
#define FP_ALIGN 8u
#endif

#if (defined(__linux__) && (defined(__x86_64__) || defined(__aarch64__))) || \
	(defined(__APPLE__) && (defined(__x86_64__) || defined(__aarch64__)))
#define SAMPLER_SUPPORTED 1
#endif

static uintptr_t g_img_base;
static uintptr_t g_exec_lo;
static uintptr_t g_exec_hi;
static uintptr_t g_stack_hi;
#if defined(__linux__)
static pid_t g_target_tid;
#elif defined(__APPLE__)
static pthread_t g_target_thread;
#endif

static uint32_t g_ring[RING_WORDS];
static _Atomic uint32_t g_head;
static _Atomic uint32_t g_tail;
static _Atomic int g_stop;

static FILE *g_out;
static int g_write_err;
static pthread_t g_writer;
static int g_started;
static int g_use_itimer;
#if defined(__linux__) && \
	(defined(sigev_notify_thread_id) || defined(__GLIBC__))
#define HAVE_POSIX_THREAD_TIMER 1
static timer_t g_timer;
static int g_timer_armed;
#endif

static uintptr_t strip_pac(uintptr_t a)
{
#if defined(__aarch64__)
	register uintptr_t x30 __asm__("x30") = a;

	/* xpaclri: strips PAC bits on FEAT_PAuth CPUs; NOP on older ARMv8. */
	__asm__ volatile("hint #7" : "+r"(x30));
	return x30;
#else
	return a;
#endif
}

static uint32_t addr_rva(uintptr_t a)
{
	if (a >= g_exec_lo && a < g_exec_hi && a - g_img_base <= 0xFFFFFFFEu)
		return (uint32_t)(a - g_img_base);
	return OUTSIDE;
}

#if defined(__linux__)
static int find_exe_cb(struct dl_phdr_info *info, size_t size, void *data)
{
	(void)size;
	(void)data;
	if (info->dlpi_name && info->dlpi_name[0] != '\0')
		return 0;
	g_img_base = (uintptr_t)info->dlpi_addr;
	for (ElfW(Half) i = 0; i < info->dlpi_phnum; ++i) {
		uintptr_t lo, hi;

		if (info->dlpi_phdr[i].p_type != PT_LOAD ||
		    !(info->dlpi_phdr[i].p_flags & PF_X))
			continue;
		lo = g_img_base + (uintptr_t)info->dlpi_phdr[i].p_vaddr;
		hi = lo + (uintptr_t)info->dlpi_phdr[i].p_memsz;
		if (!g_exec_lo || lo < g_exec_lo)
			g_exec_lo = lo;
		if (hi > g_exec_hi)
			g_exec_hi = hi;
	}
	return 1;
}

static void find_image_bounds(void)
{
	dl_iterate_phdr(find_exe_cb, NULL);
}

static void find_stack_bounds(void)
{
	pthread_attr_t attr;
	void *addr = NULL;
	size_t size = 0;

	if (pthread_getattr_np(pthread_self(), &attr) == 0) {
		if (pthread_attr_getstack(&attr, &addr, &size) == 0 && size)
			g_stack_hi = (uintptr_t)addr + size;
		pthread_attr_destroy(&attr);
	}
}
#elif defined(__APPLE__)
static void find_image_bounds(void)
{
	const struct mach_header_64 *mh = &_mh_execute_header;
	unsigned long sz = 0;
	const uint8_t *seg;

	g_img_base = (uintptr_t)mh;
	seg = getsegmentdata(mh, "__TEXT", &sz);
	if (seg && sz) {
		g_exec_lo = (uintptr_t)seg;
		g_exec_hi = g_exec_lo + (uintptr_t)sz;
	}
}

static void find_stack_bounds(void)
{
	pthread_t self = pthread_self();
	void *top = pthread_get_stackaddr_np(self);
	size_t size = pthread_get_stacksize_np(self);

	if (top && size)
		g_stack_hi = (uintptr_t)top;
}
#else
static void find_image_bounds(void)
{
}

static void find_stack_bounds(void)
{
}
#endif

static int on_target_thread(void)
{
#if defined(__linux__)
	return (pid_t)syscall(SYS_gettid) == g_target_tid;
#elif defined(__APPLE__)
	return pthread_equal(pthread_self(), g_target_thread);
#else
	return 0;
#endif
}

static int extract_regs(const void *uc, uintptr_t *pc, uintptr_t *sp,
			uintptr_t *fp, uintptr_t *lr)
{
	const ucontext_t *u = (const ucontext_t *)uc;

	*lr = 0;
#if defined(__linux__) && defined(__x86_64__)
	*pc = (uintptr_t)u->uc_mcontext.gregs[REG_RIP];
	*sp = (uintptr_t)u->uc_mcontext.gregs[REG_RSP];
	*fp = (uintptr_t)u->uc_mcontext.gregs[REG_RBP];
	return 1;
#elif defined(__linux__) && defined(__aarch64__)
	*pc = (uintptr_t)u->uc_mcontext.pc;
	*sp = (uintptr_t)u->uc_mcontext.sp;
	*fp = (uintptr_t)u->uc_mcontext.regs[29];
	*lr = (uintptr_t)u->uc_mcontext.regs[30];
	return 1;
#elif defined(__APPLE__) && defined(__aarch64__)
	if (!u->uc_mcontext)
		return 0;
	*pc = (uintptr_t)u->uc_mcontext->__ss.__pc;
	*sp = (uintptr_t)u->uc_mcontext->__ss.__sp;
	*fp = (uintptr_t)u->uc_mcontext->__ss.__fp;
	*lr = (uintptr_t)u->uc_mcontext->__ss.__lr;
	return 1;
#elif defined(__APPLE__) && defined(__x86_64__)
	if (!u->uc_mcontext)
		return 0;
	*pc = (uintptr_t)u->uc_mcontext->__ss.__rip;
	*sp = (uintptr_t)u->uc_mcontext->__ss.__rsp;
	*fp = (uintptr_t)u->uc_mcontext->__ss.__rbp;
	return 1;
#else
	(void)u;
	*pc = *sp = *fp = 0;
	return 0;
#endif
}

static void sampler_sigprof(int sig, siginfo_t *si, void *uc)
{
	uintptr_t pc = 0, sp = 0, fp = 0, lr = 0;
	uint32_t frames[SAMPLE_DEPTH];
	uint32_t n = 0;

	(void)sig;
	(void)si;
	if (atomic_load_explicit(&g_stop, memory_order_relaxed))
		return;
	if (!on_target_thread())
		return;
	if (!uc || !extract_regs(uc, &pc, &sp, &fp, &lr))
		return;

	frames[n++] = addr_rva(strip_pac(pc));
	if (lr && n < SAMPLE_DEPTH) {
		uintptr_t clr = strip_pac(lr);

		if (clr)
			frames[n++] = addr_rva(clr - 1u);
	}

	while (n < SAMPLE_DEPTH && g_stack_hi && sp < g_stack_hi && fp >= sp &&
	       fp < g_stack_hi && g_stack_hi - fp >= 2u * sizeof(uintptr_t) &&
	       !(fp & (FP_ALIGN - 1u))) {
		const uintptr_t *rec = (const uintptr_t *)fp;
		uintptr_t next = rec[0];
		uintptr_t ret = strip_pac(rec[1]);
		uint32_t a;

		if (!ret)
			break;
		a = addr_rva(ret - 1u);
		if (!(lr && n == 2 && a == frames[1]))
			frames[n++] = a;
		if (next <= fp)
			break;
		fp = next;
	}

	uint32_t need = 1u + n;
	uint32_t head = atomic_load_explicit(&g_head, memory_order_relaxed);
	uint32_t tail = atomic_load_explicit(&g_tail, memory_order_acquire);

	if ((uint32_t)(head - tail) + need > RING_WORDS)
		return;

	g_ring[head & RING_MASK] = n;
	for (uint32_t i = 0; i < n; ++i)
		g_ring[(head + 1u + i) & RING_MASK] = frames[i];
	atomic_store_explicit(&g_head, head + need, memory_order_release);
}

static size_t sampler_drain(void)
{
	uint32_t tail = atomic_load_explicit(&g_tail, memory_order_relaxed);
	uint32_t head = atomic_load_explicit(&g_head, memory_order_acquire);
	uint32_t avail = (uint32_t)(head - tail);
	uint32_t pos = tail & RING_MASK;
	uint32_t first;

	if (!avail)
		return 0;
	if (g_write_err) {
		atomic_store_explicit(&g_tail, tail + avail,
				      memory_order_release);
		return 0;
	}
	first = RING_WORDS - pos;
	if (first > avail)
		first = avail;
	if (fwrite(&g_ring[pos], sizeof(uint32_t), first, g_out) != first ||
	    (avail > first && fwrite(&g_ring[0], sizeof(uint32_t),
				     avail - first, g_out) != avail - first) ||
	    ferror(g_out)) {
		g_write_err = 1;
		atomic_store_explicit(&g_tail, tail + avail,
				      memory_order_release);
		return 0;
	}
	atomic_store_explicit(&g_tail, tail + avail, memory_order_release);
	return avail;
}

static void *sampler_writer(void *unused)
{
	unsigned int ticks = 0;
	size_t pending = 0;

	(void)unused;
	while (!atomic_load_explicit(&g_stop, memory_order_acquire)) {
		struct timespec ts = { 0, 50000000L }; /* 50 ms */

		while (nanosleep(&ts, &ts) != 0 && errno == EINTR)
			;
		pending += sampler_drain();
		if (++ticks >= 4 && pending) {
			if (!g_write_err && fflush(g_out) != 0)
				g_write_err = 1;
			pending = 0;
			ticks = 0;
		}
	}
	sampler_drain();
	if (!g_write_err)
		fflush(g_out);
	fclose(g_out);
	g_out = NULL;
	return NULL;
}

static void sampler_stop(void)
{
	struct sigaction sa;

	if (!g_started)
		return;
	g_started = 0;
	atomic_store_explicit(&g_stop, 1, memory_order_release);
#if defined(HAVE_POSIX_THREAD_TIMER)
	if (g_timer_armed) {
		timer_delete(g_timer);
		g_timer_armed = 0;
	}
#endif
	if (g_use_itimer) {
		struct itimerval off;

		memset(&off, 0, sizeof(off));
		setitimer(ITIMER_PROF, &off, NULL);
		g_use_itimer = 0;
	}
	memset(&sa, 0, sizeof(sa));
	sa.sa_handler = SIG_IGN;
	sigaction(SIGPROF, &sa, NULL);

	pthread_join(g_writer, NULL);
}

static int arm_timer(void)
{
#if defined(HAVE_POSIX_THREAD_TIMER)
	struct sigevent sev;
	struct itimerspec its;
	const char *wall = getenv("FFXI_SAMPLE_WALL");
	clockid_t clk = (wall && *wall && *wall != '0') ?
				CLOCK_MONOTONIC :
				CLOCK_THREAD_CPUTIME_ID;

	memset(&sev, 0, sizeof(sev));
	sev.sigev_notify = SIGEV_THREAD_ID;
	sev.sigev_signo = SIGPROF;
#if defined(sigev_notify_thread_id)
	sev.sigev_notify_thread_id = g_target_tid;
#else
	sev._sigev_un._tid = g_target_tid;
#endif
	if (timer_create(clk, &sev, &g_timer) == 0) {
		its.it_interval.tv_sec = 0;
		its.it_interval.tv_nsec = 1000000L; /* 1 ms */
		its.it_value = its.it_interval;
		if (timer_settime(g_timer, 0, &its, NULL) == 0) {
			g_timer_armed = 1;
			return 1;
		}
		timer_delete(g_timer);
	}
#endif
	struct itimerval it;

	it.it_interval.tv_sec = 0;
	it.it_interval.tv_usec = 1000;
	it.it_value = it.it_interval;
	if (setitimer(ITIMER_PROF, &it, NULL) != 0)
		return 0;
	g_use_itimer = 1;
	return 1;
}

int sampler_start(const char *path)
{
#if !defined(SAMPLER_SUPPORTED)
	(void)path;
	return 0;
#else
	struct sigaction sa, old_sa;
	sigset_t mask, old;

	if (g_started)
		return 1;
	g_img_base = 0;
	g_exec_lo = 0;
	g_exec_hi = 0;
	g_stack_hi = 0;
	g_write_err = 0;
	g_use_itimer = 0;
#if defined(HAVE_POSIX_THREAD_TIMER)
	g_timer_armed = 0;
#endif

	g_out = fopen(path, "wb");
	if (!g_out)
		return 0;
	if (fwrite("FXSAMPL1", 1, 8, g_out) != 8 || fflush(g_out) != 0) {
		fclose(g_out);
		g_out = NULL;
		unlink(path);
		return 0;
	}

	find_image_bounds();
	find_stack_bounds();
#if defined(__linux__)
	g_target_tid = (pid_t)syscall(SYS_gettid);
#elif defined(__APPLE__)
	g_target_thread = pthread_self();
#endif
	atomic_store_explicit(&g_head, 0, memory_order_relaxed);
	atomic_store_explicit(&g_tail, 0, memory_order_relaxed);
	atomic_store_explicit(&g_stop, 0, memory_order_relaxed);

	memset(&sa, 0, sizeof(sa));
	sa.sa_sigaction = sampler_sigprof;
	sa.sa_flags = SA_SIGINFO | SA_RESTART;
	sigemptyset(&sa.sa_mask);
	if (sigaction(SIGPROF, &sa, &old_sa) != 0) {
		fclose(g_out);
		g_out = NULL;
		unlink(path);
		return 0;
	}

	/* Keep SIGPROF masked in the writer thread, unblocked in this one. */
	sigemptyset(&mask);
	sigaddset(&mask, SIGPROF);
	pthread_sigmask(SIG_BLOCK, &mask, &old);
	if (pthread_create(&g_writer, NULL, sampler_writer, NULL) != 0) {
		pthread_sigmask(SIG_SETMASK, &old, NULL);
		sigaction(SIGPROF, &old_sa, NULL);
		fclose(g_out);
		g_out = NULL;
		unlink(path);
		return 0;
	}
	pthread_sigmask(SIG_UNBLOCK, &mask, NULL);

	if (!arm_timer()) {
		pthread_sigmask(SIG_SETMASK, &old, NULL);
		sigaction(SIGPROF, &old_sa, NULL);
		atomic_store_explicit(&g_stop, 1, memory_order_release);
		pthread_join(g_writer, NULL);
		unlink(path);
		return 0;
	}
	g_started = 1;
	atexit(sampler_stop);
	return 1;
#endif
}
