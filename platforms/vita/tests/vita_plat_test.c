/*
 * Tests the platform layer on the PS Vita (plat_posix.c's __vita__ parts,
 * plat_vita.c, gwin.c's 512 MB window), on a console.
 * tools/build_vita.py plat-test builds it as a .vpk.
 *
 * It checks what the game needs from the OS before any game code is built:
 * - the guest window can be reserved
 * - commit gives zeroed, writable pages and keeps already committed pages
 * - decommit + commit gives zeroed pages back
 * - how much the guest can commit at most
 * - waiting on an address and waking it from another thread
 * - files and directories on the memory card
 * - time and memory figures
 *
 * Results go to ux0:data/xi-on-anything/plat-test.log: one PASS or FAIL line
 * per check and a summary. The screen is blue while it runs, then green when
 * every check passed and red when not. Cross exits.
 */
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <arpa/inet.h>
#include <netdb.h>
#include <netinet/in.h>
#include <sys/socket.h>
#include <unistd.h>

#include <psp2/ctrl.h>
#include <psp2/display.h>
#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>
#include <psp2/net/net.h>
#include <psp2/sysmodule.h>

#include "gwin.h"
#include "guest.h"
#include "plat.h"
#include "plat_vita.h"
#include "runtime.h"

#define DIR_ROOT "ux0:data/xi-on-anything"
#define MB (1024u * 1024u)

#define FB_W 960
#define FB_H 544
#define FB_BYTES (2u * MB)

#define BLUE 0xFF804020u
#define GREEN 0xFF208020u
#define RED 0xFF2020C0u

/* Small C heap: the guest window takes the rest of main memory. */
unsigned int _newlib_heap_size_user = 32 * MB;
unsigned int sceUserMainThreadStackSize = 1 * MB;

static int g_failed, g_passed, g_lines;
static uint32_t *g_fb;

static void say(const char *fmt, ...)
{
	char line[512];
	va_list ap;

	va_start(ap, fmt);
	vsnprintf(line, sizeof line, fmt, ap);
	va_end(ap);
	/*
	 * Opened and closed for every line: a line is on the card before
	 * the next step runs, so a hang shows where it happened.
	 */
	FILE *f = fopen(DIR_ROOT "/plat-test.log", g_lines++ ? "a" : "w");

	if (f) {
		fputs(line, f);
		fclose(f);
	}
}

static void screen(uint32_t colour)
{
	SceDisplayFrameBuf fb;

	if (!g_fb)
		return;
	for (uint32_t i = 0; i < FB_W * FB_H; ++i)
		g_fb[i] = colour;
	memset(&fb, 0, sizeof fb);
	fb.size = sizeof fb;
	fb.base = g_fb;
	fb.pitch = FB_W;
	fb.pixelformat = SCE_DISPLAY_PIXELFORMAT_A8B8G8R8;
	fb.width = FB_W;
	fb.height = FB_H;
	sceDisplaySetFrameBuf(&fb, SCE_DISPLAY_SETBUF_NEXTFRAME);
}

static void screen_init(void)
{
	void *base = NULL;
	SceUID id = sceKernelAllocMemBlock(
		"plat-test fb", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW,
		FB_BYTES, NULL);

	if (id >= 0 && sceKernelGetMemBlockBase(id, &base) >= 0)
		g_fb = (uint32_t *)base;
	screen(BLUE);
}

static void check(int ok, const char *what)
{
	say("%s %s\n", ok ? "PASS" : "FAIL", what);
	if (ok)
		++g_passed;
	else
		++g_failed;
}

static int all_bytes(const unsigned char *p, size_t n, unsigned char v)
{
	for (size_t i = 0; i < n; ++i)
		if (p[i] != v)
			return 0;
	return 1;
}

/* --- memory --- */
static void test_memory(void)
{
	uint64_t total = 0, avail = 0;

	plat_memory(&total, &avail);
	say("memory: total %llu MB, available %llu MB\n",
	    (unsigned long long)(total / MB), (unsigned long long)(avail / MB));

	check(gwin_init(), "gwin_init reserves the 512 MB guest window");
	if (!rt_guest_base)
		return;
	say("guest window at %p\n", (void *)rt_guest_base);

	/* 64 MB: committed pages are zero and writable */
	uint32_t a = gwin_reserve(0, 64 * MB);

	check(a != 0, "gwin_reserve 64 MB");
	if (!a)
		return;
	int ok = gwin_commit(a, 64 * MB);

	check(ok, "gwin_commit 64 MB");
	if (!ok)
		return;
	check(all_bytes(GUEST_PTR(a), 64 * MB, 0),
	      "committed pages read as zero");
	memset(GUEST_PTR(a), 0xA5, 64 * MB);
	check(all_bytes(GUEST_PTR(a), 64 * MB, 0xA5),
	      "committed pages hold what is written");

	/* committing a range again keeps what its committed pages hold */
	gwin_decommit(a + 32 * MB, 32 * MB);
	ok = gwin_commit(a, 64 * MB);
	check(ok, "gwin_commit over a partly committed range");
	check(ok && all_bytes(GUEST_PTR(a), 32 * MB, 0xA5),
	      "the committed half keeps its contents");
	check(ok && all_bytes(GUEST_PTR(a + 32 * MB), 32 * MB, 0),
	      "the recommitted half is zero again");

	gwin_decommit(a, 64 * MB);
	ok = gwin_commit(a, 64 * MB);
	check(ok && all_bytes(GUEST_PTR(a), 64 * MB, 0),
	      "decommit + commit gives zeroed pages");
	gwin_decommit(a, 64 * MB);
	gwin_release(a);

	uint32_t top = gwin_reserve(0x1FF00000u, 0x10000u);

	check(top == 0x1FF00000u,
	      "a reservation at the top of the 512 MB window");
	if (top && gwin_commit(top, 0x10000u)) {
		*GUEST_PTR(top + 0xFFFF) = 1;
		check(*GUEST_PTR(top + 0xFFFF) == 1,
		      "its last byte is writable");
		gwin_decommit(top, 0x10000u);
	}
	if (top)
		gwin_release(top);

	/* how much the guest can have committed at once */
	enum { STEP = 16 * MB, MAXN = 31 };
	uint32_t got[MAXN];
	unsigned int n = 0;

	for (; n < MAXN; ++n) {
		uint32_t r = gwin_reserve(0, STEP);

		if (!r)
			break;
		if (!gwin_commit(r, STEP)) {
			gwin_release(r);
			break;
		}
		GUEST_PTR(r)[0] = 1;
		got[n] = r;
	}
	say("the guest committed %u MB before commit failed%s\n",
	    n * (STEP / MB), n == MAXN ? " (the whole window)" : "");
	check(n * (STEP / MB) >= 256, "the guest can commit at least 256 MB");
	GwinStats s;

	gwin_stats(&s);
	say("gwin_stats: committed %llu MB, peak %llu MB, top 0x%08x\n",
	    (unsigned long long)(s.committed / MB),
	    (unsigned long long)(s.committed_peak / MB), (unsigned int)s.top);
	for (unsigned int i = 0; i < n; ++i) {
		say("decommit %u of %u at 0x%08x\n", i + 1, n,
		    (unsigned int)got[i]);
		gwin_decommit(got[i], STEP);
		gwin_release(got[i]);
	}
	say("decommitted\n");
	plat_memory(&total, &avail);
	say("after release: available %llu MB\n",
	    (unsigned long long)(avail / MB));
	say("releasing the window\n");
	vita_release();
	plat_memory(&total, &avail);
	say("window released: available %llu MB\n",
	    (unsigned long long)(avail / MB));
}

/* --- waiting ---------------------------------------------------------------------------------------- */
static volatile uint32_t g_flag, g_seen;

static RT_TLS uint32_t t_local;

static void waker(void *arg)
{
	(void)arg;
	t_local = 99;
	plat_sleep_ms(50);
	plat_atomic_add32(&g_flag, 1);
	plat_wake_all32(&g_flag);
	g_seen = plat_thread_id();
}

static void test_wait(void)
{
	uint32_t me = plat_thread_id();
	check(me != 0, "plat_thread_id is non-zero");
	uint64_t t0 = rt_monotonic_ns();
	check(plat_thread_start(waker, NULL), "plat_thread_start");
	while (g_flag == 0)
		plat_wait32(&g_flag, 0);
	uint64_t waited = (rt_monotonic_ns() - t0) / 1000000;
	check(g_flag == 1,
	      "plat_wait32 returns once another thread changes the value and wakes it");
	say("woken after %llu ms\n", (unsigned long long)waited);
	plat_sleep_ms(20);
	check(g_seen != 0 && g_seen != me, "the other thread has its own id");
	check(t_local == 0, "thread-local storage is per thread");

	volatile uint32_t never = 0;
	t0 = rt_monotonic_ns();
	plat_wait32_ms(&never, 0, 100);
	waited = (rt_monotonic_ns() - t0) / 1000000;
	check(waited >= 90 && waited < 1000,
	      "plat_wait32_ms times out after about 100 ms");

	volatile uint32_t v = 5;
	check(plat_atomic_cas32(&v, 5, 7) == 5 && v == 7, "plat_atomic_cas32");
	check(plat_atomic_add32(&v, 3) == 7 && v == 10, "plat_atomic_add32");
}

/* --- files ------------------------------------------------------------------------------------------ */
static void test_files(void)
{
	const char *dir = DIR_ROOT "/plat-test.d";
	const char *file = DIR_ROOT "/plat-test.d/file.bin";
	plat_unlink(file);
	plat_rmdir(dir);
	check(plat_mkdir(dir), "plat_mkdir on the memory card");
	PlatFile *f =
		plat_file_open(file, PLAT_WRITE | PLAT_CREATE | PLAT_TRUNCATE);
	check(f != NULL, "plat_file_open to write");
	if (!f)
		return;
	static unsigned char buf[256 * 1024];
	for (size_t i = 0; i < sizeof buf; ++i)
		buf[i] = (unsigned char)(i * 7);
	check(plat_file_write(f, buf, sizeof buf) == (int64_t)sizeof buf,
	      "plat_file_write 256 KB");
	check(plat_file_size(f) == (int64_t)sizeof buf, "plat_file_size");
	plat_file_close(f);

	size_t n = 0;
	unsigned char *back = plat_read_file(file, &n);
	check(back && n == sizeof buf && memcmp(back, buf, n) == 0,
	      "plat_read_file reads it back");
	free(back);

	PlatStat st;
	check(plat_stat(file, &st) && !st.is_dir && st.size == sizeof buf,
	      "plat_stat on the file");
	check(plat_stat(dir, &st) && st.is_dir, "plat_stat on the directory");
	say("file mtime %llu (ms since 1970)\n",
	    (unsigned long long)st.mtime_ms);

	PlatDir *d = plat_dir_open(dir);
	int found = 0;
	for (const char *e; d && (e = plat_dir_next(d));)
		found += strcmp(e, "file.bin") == 0;
	if (d)
		plat_dir_close(d);
	check(found == 1, "plat_dir_open lists the file");

	check(!plat_stat(DIR_ROOT "/no-such-file", &st) &&
		      plat_error() == PLAT_NOT_FOUND,
	      "a missing file is PLAT_NOT_FOUND");
	check(plat_unlink(file) && plat_rmdir(dir),
	      "plat_unlink and plat_rmdir");
}

/* --- network ---------------------------------------------------------------------------------------- */
/*
 * ux0:data/xi-on-anything/net-test.host holds "name port" (a
 * LandSandBoat server's sign-in, 54231). The name is resolved and a TCP
 * connection opened and closed. Nothing is sent. Skipped without the file.
 */
static void test_net(void)
{
	FILE *f = fopen(DIR_ROOT "/net-test.host", "r");
	if (!f) {
		say("network: skipped (no net-test.host)\n");
		return;
	}
	char host[256] = "";
	int port = 54231;
	if (fscanf(f, "%255s %d", host, &port) < 1)
		host[0] = 0;
	fclose(f);
	if (!host[0])
		return;
	static char mem[1 * MB];
	SceNetInitParam param = { mem, sizeof mem, 0 };

	sceSysmoduleLoadModule(SCE_SYSMODULE_NET);
	sceNetInit(&param);
	struct addrinfo hints, *res = NULL;
	memset(&hints, 0, sizeof hints);
	hints.ai_family = AF_INET;
	hints.ai_socktype = SOCK_STREAM;
	char ports[16];
	snprintf(ports, sizeof ports, "%d", port);
	int ok = getaddrinfo(host, ports, &hints, &res) == 0 && res;
	check(ok, "getaddrinfo resolves the server");
	if (ok) {
		struct sockaddr_in *a = (struct sockaddr_in *)res->ai_addr;
		say("%s is %s\n", host, inet_ntoa(a->sin_addr));
		int s = socket(AF_INET, SOCK_STREAM, 0);
		uint64_t t0 = rt_monotonic_ns();
		int c = s >= 0 &&
			connect(s, res->ai_addr, res->ai_addrlen) == 0;
		check(c, "a TCP connection to the server's sign-in port");
		if (c)
			say("connected in %llu ms\n",
			    (unsigned long long)((rt_monotonic_ns() - t0) /
						 1000000));
		if (s >= 0)
			close(s);
		freeaddrinfo(res);
	}
}

/* --- time ------------------------------------------------------------------------------------------- */
static void test_time(void)
{
	uint64_t now = plat_wall_ms();
	PlatTime t;
	plat_split_time(now, 1, &t);
	say("local time %04d-%02d-%02d %02d:%02d:%02d, UTC bias %d minutes\n",
	    t.year, t.month, t.day, t.hour, t.minute, t.second,
	    plat_utc_bias_minutes());
	check(t.year >= 2024, "plat_wall_ms is a real date");
	uint64_t a = rt_monotonic_ns();
	plat_sleep_ms(30);
	uint64_t b = rt_monotonic_ns();
	check(b - a >= 25000000ull,
	      "rt_monotonic_ns advances across plat_sleep_ms");
}

int main(void)
{
	SceCtrlData pad;

	screen_init();
	mkdir("ux0:data", 0777);
	mkdir(DIR_ROOT, 0777);
	say("XI on Anything: PS Vita platform test\n");

	test_time();
	test_files();
	test_wait();
	test_net();
	test_memory();

	say("\n%d passed, %d failed: %s\n", g_passed, g_failed,
	    g_failed ? "FAILED" : "ALL PASSED");
	screen(g_failed ? RED : GREEN);
	for (;;) {
		memset(&pad, 0, sizeof pad);
		sceCtrlPeekBufferPositive(0, &pad, 1);
		if (pad.buttons & SCE_CTRL_CROSS)
			break;
		sceKernelDelayThread(50 * 1000);
	}
	say("exiting\n");
	/* exit(), not sceKernelExitProcess: the window is released at exit */
	exit(g_failed ? 1 : 0);
}
