/*
 * Measures what the PS Vita gives the port, on a console, before any game
 * code is built. tools/build_vita.py probe builds it as xi-probe.vpk.
 *
 * It checks and measures:
 * - free memory by budget (main, CDRAM, PHYCONT) and the largest block of each
 * - the guest window through kubridge: 512 MB reserved, commit gives
 *   writable pages (zeroed or not), and how much can be committed at most
 * - threads, files on the memory card and the card's speed
 * - the network and the console's address
 * - the shader compiler (libshacccg.suprx) and where the game folder is
 * - rough CPU figures at 444 MHz
 *
 * Results go to ux0:data/xi-on-anything/probe.log, one PASS, FAIL or INFO
 * line per check and a summary. The screen is blue while it runs, then green
 * when every check passed and red when not. Cross exits.
 *
 * XI_NO_KUBRIDGE (XI_VITA_KUBRIDGE=0) builds it without kubridge, for a
 * console that does not have the plugin yet. An app that imports kubridge
 * does not start without it.
 */
#include <pthread.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

#include <psp2/ctrl.h>
#include <psp2/display.h>
#include <psp2/io/fcntl.h>
#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>
#include <psp2/net/net.h>
#include <psp2/net/netctl.h>
#include <psp2/power.h>
#include <psp2/sysmodule.h>

#ifndef XI_NO_KUBRIDGE
#include <kubridge.h>
#endif

#define DIR_ROOT "ux0:data/xi-on-anything"
#define MB (1024u * 1024u)
#define PAGE 0x1000u
#define WINDOW 0x20000000u /* the guest window: 512 MB, as the Wii's */
#define STEP (4u * MB)

#define FB_W 960
#define FB_H 544
#define FB_BYTES (2u * MB) /* 960 x 544 x 4, rounded up to CDRAM's 256 KB */

#define BLUE 0xFF804020u
#define GREEN 0xFF208020u
#define RED 0xFF2020C0u

/* Small C heap: the tests below want the memory left in the budgets. */
unsigned int _newlib_heap_size_user = 32 * MB;
unsigned int sceUserMainThreadStackSize = 1 * MB;

static FILE *g_log;
static int g_failed, g_passed;
static uint32_t *g_fb;

static void say(const char *fmt, ...)
{
	char line[512];
	va_list ap;

	va_start(ap, fmt);
	vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	if (g_log) {
		fputs(line, g_log);
		fflush(g_log);
	}
}

static void check(int ok, const char *what)
{
	say("%s %s\n", ok ? "PASS" : "FAIL", what);
	if (ok)
		g_passed++;
	else
		g_failed++;
}

static void screen(uint32_t colour)
{
	SceDisplayFrameBuf fb;

	if (!g_fb)
		return;
	for (uint32_t i = 0; i < FB_W * FB_H; ++i)
		g_fb[i] = colour;
	memset(&fb, 0, sizeof(fb));
	fb.size = sizeof(fb);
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
		"probe fb", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW, FB_BYTES,
		NULL);

	if (id >= 0 && sceKernelGetMemBlockBase(id, &base) >= 0)
		g_fb = (uint32_t *)base;
	screen(BLUE);
}

static uint64_t now_us(void)
{
	return sceKernelGetProcessTimeWide();
}

/* The largest single block of a type, looked for in steps of align. */
static uint32_t largest_block(SceKernelMemBlockType type, uint32_t from,
			      uint32_t align)
{
	for (uint32_t size = from; size >= align; size -= align) {
		SceUID id = sceKernelAllocMemBlock("probe", type, size, NULL);

		if (id >= 0) {
			sceKernelFreeMemBlock(id);
			return size;
		}
	}
	return 0;
}

static void test_memory(void)
{
	SceKernelFreeMemorySizeInfo info;

	memset(&info, 0, sizeof(info));
	info.size = sizeof(info);
	check(sceKernelGetFreeMemorySize(&info) >= 0, "free memory read");
	say("INFO free: main %d MB, cdram %d MB, phycont %d MB\n",
	    info.size_user / (int)MB, info.size_cdram / (int)MB,
	    info.size_phycont / (int)MB);
	say("INFO largest block: main %u MB, cdram %u MB, phycont %u MB\n",
	    largest_block(SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, 400 * MB, STEP) /
		    MB,
	    largest_block(SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW, 128 * MB,
			  STEP) /
		    MB,
	    largest_block(SCE_KERNEL_MEMBLOCK_TYPE_USER_MAIN_PHYCONT_RW,
			  128 * MB, STEP) /
		    MB);
	/* The extended budget (ATTRIBUTE2=12) is 365 MiB of main memory. */
	check(info.size_user >= 300 * (int)MB,
	      "extended main memory (300 MB or more free)");
}

#ifndef XI_NO_KUBRIDGE
static int all_zero(const unsigned char *p, uint32_t n)
{
	for (uint32_t i = 0; i < n; ++i)
		if (p[i])
			return 0;
	return 1;
}

static void test_window(void)
{
	const uint32_t rw = KU_KERNEL_PROT_READ | KU_KERNEL_PROT_WRITE;
	void *addr = NULL;
	SceUID id = kuKernelMemReserve(&addr, WINDOW,
				       SCE_KERNEL_MEMBLOCK_TYPE_USER_RW);
	unsigned char *base = (unsigned char *)addr;
	unsigned char *top;
	uint32_t done = 0;
	uint64_t t0;
	int zeroed;

	check(id >= 0 && base, "guest window: 512 MB reserved");
	if (id < 0 || !base) {
		say("INFO kuKernelMemReserve: 0x%08X\n", (unsigned)id);
		return;
	}
	say("INFO guest window at %p\n", addr);

	check(kuKernelMemCommit(base, PAGE, rw, NULL) >= 0,
	      "commit: one page at the bottom");
	zeroed = all_zero(base, PAGE);
	memset(base, 0xA5, PAGE);
	check(kuKernelMemCommit(base + PAGE, PAGE, rw, NULL) >= 0 &&
		      base[PAGE - 1] == 0xA5,
	      "commit beside a page keeps its contents");
	check(kuKernelMemDecommit(base, 2 * PAGE) >= 0, "decommit");
	check(kuKernelMemCommit(base, PAGE, rw, NULL) >= 0,
	      "commit again after decommit");
	zeroed = zeroed && all_zero(base, PAGE);
	/* The game expects zeroed pages. Where commit leaves them, the port
	 * clears them. */
	say("INFO commit zeroes pages: %s\n", zeroed ? "yes" : "no");
	kuKernelMemDecommit(base, PAGE);

	top = base + WINDOW - PAGE;
	check(kuKernelMemCommit(top, PAGE, rw, NULL) >= 0,
	      "commit: the window's top page");
	top[PAGE - 1] = 1;
	kuKernelMemDecommit(top, PAGE);

	/* How much the guest can commit, every page touched. */
	t0 = now_us();
	while (done + STEP <= WINDOW) {
		if (kuKernelMemCommit(base + done, STEP, rw, NULL) < 0)
			break;
		for (uint32_t o = 0; o < STEP; o += PAGE)
			base[done + o] = 1;
		done += STEP;
	}
	say("INFO guest window: %u MB committed at most, in %u ms\n", done / MB,
	    (unsigned)((now_us() - t0) / 1000));
	check(done >= 256 * MB, "256 MB or more of the window committed");
	if (done)
		kuKernelMemDecommit(base, done);
	sceKernelFreeMemBlock(id);
}
#endif

static volatile uint32_t g_counter;

static void *thread_main(void *arg)
{
	(void)arg;
	__atomic_add_fetch(&g_counter, 1, __ATOMIC_SEQ_CST);
	return NULL;
}

static void test_threads(void)
{
	pthread_t t[16];
	int made = 0;

	for (int i = 0; i < 16; ++i)
		if (!pthread_create(&t[i], NULL, thread_main, NULL))
			made++;
		else
			break;
	for (int i = 0; i < made; ++i)
		pthread_join(t[i], NULL);
	check(made == 16 && g_counter == 16, "16 threads made and joined");
}

static int exists(const char *path)
{
	struct stat st;

	return stat(path, &st) == 0;
}

static void test_files(void)
{
	static const char *tmp = DIR_ROOT "/probe.tmp";
	const uint32_t size = 8 * MB;
	unsigned char *buf = (unsigned char *)malloc(size);
	uint64_t t0, write_us = 0, read_us = 0;
	int ok = 0;
	SceUID fd;
	FILE *f;

	if (!buf) {
		check(0, "files: 8 MB buffer");
		return;
	}
	for (uint32_t i = 0; i < size; ++i)
		buf[i] = (unsigned char)(i * 31u);
	t0 = now_us();
	f = fopen(tmp, "wb");
	if (f) {
		ok = fwrite(buf, 1, size, f) == size;
		fclose(f);
	}
	write_us = now_us() - t0;
	check(ok, "files: 8 MB written");

	memset(buf, 0, size);
	ok = 0;
	t0 = now_us();
	f = fopen(tmp, "rb");
	if (f) {
		ok = fread(buf, 1, size, f) == size;
		fclose(f);
	}
	read_us = now_us() - t0;
	for (uint32_t i = 0; ok && i < size; i += 4099)
		ok = buf[i] == (unsigned char)(i * 31u);
	check(ok, "files: 8 MB read back the same");
	if (write_us && read_us)
		say("INFO card: write %u KB/s, read %u KB/s\n",
		    (unsigned)(8ull * 1024 * 1000000 / write_us),
		    (unsigned)(8ull * 1024 * 1000000 / read_us));

	/* The same read without the C library, 1 MB a call. */
	fd = sceIoOpen(tmp, SCE_O_RDONLY, 0);
	if (fd >= 0) {
		uint32_t got = 0;

		t0 = now_us();
		while (got < size) {
			int n = sceIoRead(fd, buf + got, MB);

			if (n <= 0)
				break;
			got += (uint32_t)n;
		}
		read_us = now_us() - t0;
		sceIoClose(fd);
		if (got == size && read_us)
			say("INFO card: direct read %u KB/s\n",
			    (unsigned)(8ull * 1024 * 1000000 / read_us));
	}
	remove(tmp);
	free(buf);

	say("INFO game folder: FFXiMain.dll %s, ROM %s\n",
	    exists(DIR_ROOT "/FINAL FANTASY XI/FFXiMain.dll") ? "found" :
								"not found",
	    exists(DIR_ROOT "/FINAL FANTASY XI/ROM") ? "found" : "not found");
}

static void test_net(void)
{
	static char mem[1 * MB];
	SceNetInitParam param;
	SceNetCtlInfo info;
	int r;

	check(sceSysmoduleLoadModule(SCE_SYSMODULE_NET) >= 0,
	      "network module loaded");
	param.memory = mem;
	param.size = sizeof(mem);
	param.flags = 0;
	r = sceNetInit(&param);
	say("INFO sceNetInit: 0x%08X\n", (unsigned)r);
	r = sceNetCtlInit();
	say("INFO sceNetCtlInit: 0x%08X\n", (unsigned)r);
	memset(&info, 0, sizeof(info));
	r = sceNetCtlInetGetInfo(SCE_NETCTL_INFO_GET_IP_ADDRESS, &info);
	check(r >= 0 && info.ip_address[0], "the console has an address");
	if (r >= 0)
		say("INFO address %s\n", info.ip_address);
}

static void test_shader_compiler(void)
{
	int ur0 = exists("ur0:data/libshacccg.suprx");
	int ux0 = exists("ux0:data/libshacccg.suprx");

	check(ur0 || ux0, "libshacccg.suprx (the shader compiler) present");
	say("INFO libshacccg.suprx: ur0:data %s, ux0:data %s\n",
	    ur0 ? "yes" : "no", ux0 ? "yes" : "no");
}

/* Rough figures, to compare builds and consoles with each other. */
static void test_cpu(void)
{
	const uint32_t size = 16 * MB;
	SceUID ia = sceKernelAllocMemBlock(
		"probe a", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, size, NULL);
	SceUID ib = sceKernelAllocMemBlock(
		"probe b", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, size, NULL);
	void *pa = NULL, *pb = NULL;
	unsigned char *a, *b;
	volatile float sink;
	float x = 1.0f;
	uint32_t sum = 0;
	uint64_t t0;

	if (ia >= 0)
		sceKernelGetMemBlockBase(ia, &pa);
	if (ib >= 0)
		sceKernelGetMemBlockBase(ib, &pb);
	a = (unsigned char *)pa;
	b = (unsigned char *)pb;
	scePowerSetArmClockFrequency(444);
	say("INFO clocks: ARM %d MHz, bus %d MHz, GPU %d MHz\n",
	    scePowerGetArmClockFrequency(), scePowerGetBusClockFrequency(),
	    scePowerGetGpuClockFrequency());
	if (a && b) {
		memset(a, 1, size);
		t0 = now_us();
		for (int i = 0; i < 4; ++i)
			memcpy(b, a, size);
		say("INFO memcpy: %u MB/s\n",
		    (unsigned)(64ull * 1000000 / (now_us() - t0 + 1)));

		/* word reads at a base plus an offset, as guest reads are */
		t0 = now_us();
		for (uint32_t i = 0; i + 4 <= size; i += 4) {
			uint32_t v;

			memcpy(&v, a + ((i * 2654435761u) & (size - 4)), 4);
			sum += v;
		}
		say("INFO scattered reads: %u ns each (sum %u)\n",
		    (unsigned)((now_us() - t0) * 1000 / (size / 4)),
		    (unsigned)sum);
	}
	t0 = now_us();
	for (int i = 0; i < 10000000; ++i)
		x = x * 1.0000001f + 0.5f;
	sink = x;
	(void)sink;
	say("INFO float multiply-add: %u ns each\n",
	    (unsigned)((now_us() - t0) / 10000));
	if (ia >= 0)
		sceKernelFreeMemBlock(ia);
	if (ib >= 0)
		sceKernelFreeMemBlock(ib);
}

int main(void)
{
	SceCtrlData pad;

	screen_init();
	mkdir("ux0:data", 0777);
	mkdir(DIR_ROOT, 0777);
	g_log = fopen(DIR_ROOT "/probe.log", "w");
	say("XI on Anything probe\n");

	test_memory();
#ifndef XI_NO_KUBRIDGE
	test_window();
#else
	say("INFO built without kubridge: the guest window not tested\n");
#endif
	test_threads();
	test_files();
	test_net();
	test_shader_compiler();
	test_cpu();

	say("%d passed, %d failed\n", g_passed, g_failed);
	if (g_log)
		fclose(g_log);
	screen(g_failed ? RED : GREEN);
	for (;;) {
		memset(&pad, 0, sizeof(pad));
		sceCtrlPeekBufferPositive(0, &pad, 1);
		if (pad.buttons & SCE_CTRL_CROSS)
			break;
		sceKernelDelayThread(50 * 1000);
	}
	sceKernelExitProcess(0);
	return 0;
}
