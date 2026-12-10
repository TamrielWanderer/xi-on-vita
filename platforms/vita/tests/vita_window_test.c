/*
 * Checks the memory the guest window is built from: ordinary 1 MB blocks
 * placed at fixed addresses with kuKernelAllocMemBlock.
 * tools/build_vita.py window-test builds it as a .vpk.
 *
 * Every step is written to ux0:data/xi-on-anything/window-test.log before
 * it runs, so after a hang the last line names the step.
 *
 * The screen is blue while it runs and green at the end. Cross exits.
 */
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/stat.h>

#include <psp2/ctrl.h>
#include <psp2/display.h>
#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>

#include <kubridge.h>

#define DIR_ROOT "ux0:data/xi-on-anything"
#define KB 1024u
#define MB (1024u * 1024u)

#define FB_W 960
#define FB_H 544
#define FB_BYTES (2u * MB)

#define BLUE 0xFF804020u
#define GREEN 0xFF208020u

unsigned int _newlib_heap_size_user = 16 * MB;

static uint32_t *g_fb;
static int g_lines;

static void say(const char *fmt, ...)
{
	char line[256];
	va_list ap;
	FILE *f;

	va_start(ap, fmt);
	vsnprintf(line, sizeof(line), fmt, ap);
	va_end(ap);
	f = fopen(DIR_ROOT "/window-test.log", g_lines++ ? "a" : "w");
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
		"window-test fb", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW,
		FB_BYTES, NULL);

	if (id >= 0 && sceKernelGetMemBlockBase(id, &base) >= 0)
		g_fb = (uint32_t *)base;
	screen(BLUE);
}

#define HAS_VBASE 0x1u /* SceKernelAllocMemBlockKernelOpt.attr */
#define MAX_BLOCKS 2048u

static SceUID g_ids[MAX_BLOCKS];

static SceUID block_at(uintptr_t addr, uint32_t size)
{
	SceKernelAllocMemBlockKernelOpt opt;

	memset(&opt, 0, sizeof(opt));
	opt.size = sizeof(opt);
	opt.attr = HAS_VBASE;
	opt.field_C = (SceUInt32)addr;
	return kuKernelAllocMemBlock(
		"window-test", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, size, &opt);
}

static unsigned int ms_since(uint64_t t0)
{
	return (unsigned int)((sceKernelGetProcessTimeWide() - t0) / 1000);
}

/* One block at addr: allocate, check where it landed, write, free. */
static int one(uintptr_t addr)
{
	void *got = NULL;
	SceUID id;
	int r;

	say("  block at 0x%08X: allocating\n", (unsigned int)addr);
	id = block_at(addr, MB);
	say("  allocated: 0x%08X\n", (unsigned int)id);
	if (id < 0)
		return 0;
	r = sceKernelGetMemBlockBase(id, &got);
	say("  base: %p (0x%08X)\n", got, (unsigned int)r);
	if (got == (void *)addr) {
		say("  first byte: %u\n", *(unsigned char *)addr);
		memset((void *)addr, 0x5A, MB);
		say("  written\n");
	}
	say("  freeing\n");
	r = sceKernelFreeMemBlock(id);
	say("  freed: 0x%08X\n", (unsigned int)r);
	return got == (void *)addr && r >= 0;
}

/* `count` blocks of `size` side by side from base: allocate, write, free. */
static void many(uintptr_t base, uint32_t size, uint32_t count)
{
	SceKernelFreeMemorySizeInfo info;
	uint32_t n = 0;
	uint64_t t0;

	say("  %u blocks of %u KB: allocating\n", count, size / KB);
	t0 = sceKernelGetProcessTimeWide();
	while (n < count) {
		g_ids[n] = block_at(base + (uintptr_t)n * size, size);
		if (g_ids[n] < 0)
			break;
		++n;
	}
	say("  allocated %u in %u ms", n, ms_since(t0));
	if (n < count)
		say(", then 0x%08X", (unsigned int)g_ids[n]);
	memset(&info, 0, sizeof(info));
	info.size = sizeof(info);
	sceKernelGetFreeMemorySize(&info);
	say(", %u MB left\n", (unsigned int)(info.size_user / MB));
	t0 = sceKernelGetProcessTimeWide();
	for (uint32_t i = 0; i < n; ++i)
		memset((void *)(base + (uintptr_t)i * size), 0x5A, size);
	say("  written in %u ms\n", ms_since(t0));
	say("  freeing\n");
	t0 = sceKernelGetProcessTimeWide();
	for (uint32_t i = 0; i < n; ++i)
		sceKernelFreeMemBlock(g_ids[i]);
	say("  freed in %u ms\n", ms_since(t0));
}

int main(void)
{
	static const uintptr_t bases[] = { 0xA0000000u, 0x98000000u,
					   0x90000000u };
	uintptr_t base = 0;
	SceCtrlData pad;

	screen_init();
	mkdir("ux0:data", 0777);
	mkdir(DIR_ROOT, 0777);
	say("XI on Anything: window test 3, fixed-address blocks\n");

	for (size_t i = 0; i < sizeof(bases) / sizeof(bases[0]); ++i) {
		say("case 1: both ends of a 513 MB window at 0x%08X\n",
		    (unsigned int)bases[i]);
		if (one(bases[i]) && one(bases[i] + 512u * MB)) {
			base = bases[i];
			break;
		}
	}
	say("window base: 0x%08X\n", (unsigned int)base);
	if (base) {
		say("case 2: the same block twice\n");
		one(base + 16u * MB);
		one(base + 16u * MB);
		say("case 3: 1 MB blocks\n");
		many(base, MB, 300);
		say("case 4: 256 KB blocks\n");
		many(base, 256 * KB, 1024);
		say("case 5: 64 KB blocks\n");
		many(base, 64 * KB, 2048);
	}

	say("all cases done\n");
	screen(GREEN);
	for (;;) {
		memset(&pad, 0, sizeof(pad));
		sceCtrlPeekBufferPositive(0, &pad, 1);
		if (pad.buttons & SCE_CTRL_CROSS)
			break;
		sceKernelDelayThread(50 * 1000);
	}
	say("exiting\n");
	sceKernelExitProcess(0);
	return 0;
}
