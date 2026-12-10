/*
 * Finds which use of kubridge's reserved memory makes freeing it hang the
 * console. tools/build_vita.py window-test builds it as a .vpk.
 *
 * It runs cases in order, the ones expected to work first. Each reserves a range, commits and
 * decommits part of it, and frees it. Every step is written to
 * ux0:data/xi-on-anything/window-test.log before it runs, so after a hang
 * the last line names the case and the step.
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
	vsnprintf(line, sizeof line, fmt, ap);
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
		"window-test fb", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW,
		FB_BYTES, NULL);

	if (id >= 0 && sceKernelGetMemBlockBase(id, &base) >= 0)
		g_fb = (uint32_t *)base;
	screen(BLUE);
}

/*
 * One case: reserve `reserve` bytes, commit [off, off + len) in pieces of
 * `piece`, write to it, decommit it in pieces of `back`, free the range.
 */
static void run(int n, uint32_t reserve, uint32_t off, uint32_t len,
		uint32_t piece, uint32_t back)
{
	const uint32_t rw = KU_KERNEL_PROT_READ | KU_KERNEL_PROT_WRITE;
	void *addr = NULL;
	unsigned char *base;
	SceUID id;
	uint64_t t0;
	int r = 0;

	say("case %d: reserve %u KB, commit %u KB at %u KB by %u KB, "
	    "decommit by %u KB\n",
	    n, reserve / KB, len / KB, off / KB, piece / KB, back / KB);
	id = kuKernelMemReserve(&addr, reserve,
				SCE_KERNEL_MEMBLOCK_TYPE_USER_RW);
	base = (unsigned char *)addr;
	say("  reserved: 0x%08X at %p\n", (unsigned int)id, addr);
	if (id < 0 || !base)
		return;
	if (len) {
		say("  committing\n");
		t0 = sceKernelGetProcessTimeWide();
		for (uint32_t o = 0; o < len && r >= 0; o += piece)
			r = kuKernelMemCommit(base + off + o, piece, rw, NULL);
		say("  committed: 0x%08X in %u ms\n", (unsigned int)r,
		    (unsigned int)((sceKernelGetProcessTimeWide() - t0) /
				   1000));
		if (r >= 0) {
			memset(base + off, 0x5A, len);
			say("  written\n");
		}
		r = 0;
		t0 = sceKernelGetProcessTimeWide();
		for (uint32_t o = 0; o < len; o += back) {
			int d = kuKernelMemDecommit(base + off + o, back);

			if (d < 0)
				r = d;
		}
		say("  decommitted: 0x%08X in %u ms\n", (unsigned int)r,
		    (unsigned int)((sceKernelGetProcessTimeWide() - t0) /
				   1000));
	}
	say("  freeing\n");
	r = sceKernelFreeMemBlock(id);
	say("  freed: 0x%08X\n", (unsigned int)r);
}

int main(void)
{
	SceCtrlData pad;

	screen_init();
	mkdir("ux0:data", 0777);
	mkdir(DIR_ROOT, 0777);
	say("XI on Anything: kubridge window test\n");

	/*
	 * Case 4 of the first list hung a console: 64 KB committed at the
	 * start of a range, then freed. The probe's 4 KB and unaligned
	 * commits did not. These cases find which sizes and alignments are
	 * safe, the ones expected to be safe first.
	 */
	/* one 4 KB page */
	run(1, 16 * MB, 0, 4 * KB, 4 * KB, 4 * KB);
	/* 64 KB pieces that start 4 KB off a 64 KB boundary */
	run(2, 16 * MB, 4 * KB, 64 * KB, 64 * KB, 64 * KB);
	run(3, 16 * MB, 1 * MB + 4 * KB, 8 * MB, 64 * KB, 64 * KB);
	run(4, 514 * MB, 1 * MB + 4 * KB, 256 * MB, 64 * KB, 64 * KB);
	/* 1 MB and 4 MB pieces on 1 MB boundaries */
	run(5, 16 * MB, 1 * MB, 1 * MB, 1 * MB, 1 * MB);
	run(6, 16 * MB, 4 * MB, 4 * MB, 4 * MB, 4 * MB);
	run(7, 16 * MB, 1 * MB, 8 * MB, 1 * MB, 1 * MB);
	/* 4 KB pages on a 64 KB boundary, 16 in a row */
	run(8, 16 * MB, 0, 64 * KB, 4 * KB, 4 * KB);
	/* expected to hang: 128 KB on a 64 KB boundary */
	run(9, 16 * MB, 0, 128 * KB, 128 * KB, 128 * KB);

	say("all cases done\n");
	screen(GREEN);
	for (;;) {
		memset(&pad, 0, sizeof pad);
		sceCtrlPeekBufferPositive(0, &pad, 1);
		if (pad.buttons & SCE_CTRL_CROSS)
			break;
		sceKernelDelayThread(50 * 1000);
	}
	say("exiting\n");
	sceKernelExitProcess(0);
	return 0;
}
