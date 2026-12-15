/*
 * Entry point of the PS Vita build (docs/platforms/vita-dev.md).
 *
 * It starts the network, adds the arguments in
 * ux0:data/xi-on-anything/run.args, finds the game folder that
 * tools/build_vita.py setup copied beside them and logs to host64.log there.
 * Then it starts the portable host (host64.c, with main renamed to
 * xi_host_main), as switch_main.c does.
 *
 * A line FFXI_NAME=value in run.args sets an environment variable, since
 * there is no shell to set one.
 */
#include <malloc.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include <psp2/io/fcntl.h>
#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>
#include <psp2/net/net.h>
#include <psp2/net/netctl.h>
#include <psp2/power.h>
#include <psp2/sysmodule.h>

#include <kubridge.h>

#include "../../host/frame.h"
#include "plat_vita.h"
#include "../../runtime/portable/gfx/gfx_queue.h"
#include "../../runtime/portable/gthread.h"
#include "../../runtime/portable/winapi/d3d8.h"
#include "../../runtime/portable/winapi/thunk.h"

int xi_host_main(int argc, char **argv);
int main(int argc, char **argv);

#define APP_DIR "ux0:data/xi-on-anything"
#define MAX_ARGS 64
#define MB (1024u * 1024u)

/*
 * The C heap: the host, SDL, mbedtls and the renderer. The game's own
 * memory is not in it (plat_vita.c).
 */
/*
 * The C heap is taken whole at start and is lost to the guest. The most
 * seen in use is 37 MB, in the world. Going back to the title screen
 * then needs more for the render queue's batches.
 */
unsigned int _newlib_heap_size_user = 48 * MB;
unsigned int sceUserMainThreadStackSize = 2 * MB;

/*
 * FFXI_VITA_MEMLOG=1 (run.args): the C heap in use, the main memory left
 * and what the main thread is doing, logged every 10 seconds.
 */
static SceUID g_main_thread;

/*
 * FFXI_VITA_SAMPLE=1: where the game's threads spend their time. Every
 * millisecond a thread notes which translated function or shim is running
 * (rt_prof_at), and the busiest are logged every 10 seconds. A function's
 * count includes native code it calls that is not a shim.
 */
#define SAMPLE_SLOTS 4096u
static struct {
	const char *name;
	uint32_t n;
} g_samples[SAMPLE_SLOTS];
static volatile uint32_t g_sample_total;
/* The samples taken while another thread than the game's had the lock. */
static struct {
	const char *name;
	uint32_t n;
} g_others[SAMPLE_SLOTS];
static uint32_t g_other_total;
/* The same samples by function and caller, where the caller is known. */
static struct {
	const char *name, *from;
	uint32_t n;
} g_pairs[SAMPLE_SLOTS];

static void pair_note(const char *at, const char *from)
{
	uint32_t h =
		(((uintptr_t)at >> 2) ^ ((uintptr_t)from << 7)) * 2654435761u;

	for (uint32_t k = 0; k < SAMPLE_SLOTS; ++k) {
		uint32_t i = (h + k) & (SAMPLE_SLOTS - 1u);

		if (!g_pairs[i].name)
			g_pairs[i].name = at, g_pairs[i].from = from;
		if (g_pairs[i].name == at && g_pairs[i].from == from) {
			g_pairs[i].n++;
			break;
		}
	}
}

static void *sampler(void *arg)
{
	(void)arg;
	for (;;) {
		const char *at = rt_prof_at, *from = rt_prof_from;
		uint32_t h = ((uintptr_t)at >> 2) * 2654435761u;
		int other = gt_other_holds(NULL, NULL);

		sceKernelDelayThread(1000);
		if (!at)
			continue;
		for (uint32_t k = 0; other && k < SAMPLE_SLOTS; ++k) {
			uint32_t i = (h + k) & (SAMPLE_SLOTS - 1u);

			if (!g_others[i].name)
				g_others[i].name = at;
			if (g_others[i].name == at) {
				g_others[i].n++;
				g_other_total++;
				break;
			}
		}
		for (uint32_t k = 0; k < SAMPLE_SLOTS; ++k) {
			uint32_t i = (h + k) & (SAMPLE_SLOTS - 1u);

			if (!g_samples[i].name)
				g_samples[i].name = at;
			if (g_samples[i].name == at) {
				g_samples[i].n++;
				break;
			}
		}
		if (from)
			pair_note(at, from);
		g_sample_total++;
	}
	return NULL;
}

static void sample_log(void)
{
	uint32_t total = g_sample_total;
	char line[1200];
	int o;

	if (!total)
		return;
	o = snprintf(line, sizeof(line),
		     "[vita] samples (%u):", (unsigned int)total);
	for (int rank = 0; rank < 40; ++rank) {
		uint32_t best = SAMPLE_SLOTS;

		for (uint32_t i = 0; i < SAMPLE_SLOTS; ++i)
			if (g_samples[i].n &&
			    (best == SAMPLE_SLOTS ||
			     g_samples[i].n > g_samples[best].n))
				best = i;
		if (best == SAMPLE_SLOTS || o > (int)sizeof(line) - 80)
			break;
		o += snprintf(line + o, sizeof(line) - (size_t)o, " %s %.1f%%",
			      g_samples[best].name,
			      100.0 * g_samples[best].n / total);
		g_samples[best].n = 0;
	}
	fprintf(stderr, "%s\n", line);
	o = snprintf(line, sizeof(line), "[vita] callers:");
	for (int rank = 0; rank < 24; ++rank) {
		uint32_t best = SAMPLE_SLOTS;

		for (uint32_t i = 0; i < SAMPLE_SLOTS; ++i)
			if (g_pairs[i].n && (best == SAMPLE_SLOTS ||
					     g_pairs[i].n > g_pairs[best].n))
				best = i;
		if (best == SAMPLE_SLOTS || o > (int)sizeof(line) - 100)
			break;
		o += snprintf(line + o, sizeof(line) - (size_t)o,
			      " %s<%s %.1f%%", g_pairs[best].name,
			      g_pairs[best].from,
			      100.0 * g_pairs[best].n / total);
		g_pairs[best].n = 0;
	}
	if (o > 16)
		fprintf(stderr, "%s\n", line);
	o = snprintf(line, sizeof(line), "[vita] other threads' samples (%u):",
		     (unsigned int)g_other_total);
	for (int rank = 0; rank < 16; ++rank) {
		uint32_t best = SAMPLE_SLOTS;

		for (uint32_t i = 0; i < SAMPLE_SLOTS; ++i)
			if (g_others[i].n && (best == SAMPLE_SLOTS ||
					      g_others[i].n > g_others[best].n))
				best = i;
		if (best == SAMPLE_SLOTS || o > (int)sizeof(line) - 80)
			break;
		o += snprintf(line + o, sizeof(line) - (size_t)o, " %s %.1f%%",
			      g_others[best].name,
			      100.0 * g_others[best].n / total);
		g_others[best].n = 0;
	}
	if (g_other_total)
		fprintf(stderr, "%s\n", line);
	memset(g_others, 0, sizeof(g_others));
	g_other_total = 0;
	memset(g_samples, 0, sizeof(g_samples));
	memset(g_pairs, 0, sizeof(g_pairs));
	g_sample_total = 0;
}

/*
 * What moved since the last line: the game's calls into the runtime, takes
 * of the guest lock and the render thread's commands. A stall shows as
 * counts that stand still, with who holds the lock.
 */
static void progress_log(void)
{
	static uint32_t calls_was, takes_was, ops_was, stalls, lines;
	static uint32_t waits_was, wait_us_was, sleeps_was, slept_us_was;
	static uint32_t shut_us_was, yields_was, yield_us_was, late_was;
	uint32_t shut_us, yields, yield_us, late;
	static uint32_t oholds_was, ohold_us_was;
	uint32_t oholds, ohold_us;
	static uint32_t osleeps_was[4];
	uint32_t osleeps[4];
	static uint32_t after_us_was;
	uint32_t waits, wait_us, sleeps, slept_us, after_us;
	uint32_t held, tid, held_ms, takes, head, tail, op, ops;
	uint32_t wsent, wrun, wrecs;
	uint32_t calls = thunk_calls;
	const char *last = thunk_last;

	gt_progress(&held, &tid, &held_ms, &takes);
	gfxq_progress(&head, &tail, &op, &ops);
	fprintf(stderr,
		"[vita] progress: %u runtime calls (last %s), guest lock taken %u times, %s by thread %x for %u ms, render thread ran %u commands (queue %u to %u, in %u)\n",
		(unsigned int)(calls - calls_was), last ? last : "none",
		(unsigned int)(takes - takes_was), held ? "held" : "last held",
		(unsigned int)tid, (unsigned int)held_ms,
		(unsigned int)(ops - ops_was), (unsigned int)tail,
		(unsigned int)head, (unsigned int)op);
	gt_game_lock_waits(&waits, &wait_us);
	gt_game_sleep_stats(&sleeps, &slept_us, &after_us);
	fprintf(stderr,
		"[vita] game thread: waited %u ms for the guest lock in %u waits (%u ms of it after a Sleep), slept %u ms in %u Sleep calls\n",
		(unsigned int)((wait_us - wait_us_was) / 1000u),
		(unsigned int)(waits - waits_was),
		(unsigned int)((after_us - after_us_was) / 1000u),
		(unsigned int)((slept_us - slept_us_was) / 1000u),
		(unsigned int)(sleeps - sleeps_was));
	gt_game_lock_detail(&shut_us, &yields, &yield_us, &late);
	fprintf(stderr,
		"[vita] game thread: %u ms of the wait the lock was free but kept for a hungry thread; gave up %u turns, %u ms until a waiter took them, %u not taken\n",
		(unsigned int)((shut_us - shut_us_was) / 1000u),
		(unsigned int)(yields - yields_was),
		(unsigned int)((yield_us - yield_us_was) / 1000u),
		(unsigned int)(late - late_was));
	gt_other_holds(&oholds, &ohold_us);
	fprintf(stderr,
		"[vita] other threads: held the guest lock %u ms in %u holds\n",
		(unsigned int)((ohold_us - ohold_us_was) / 1000u),
		(unsigned int)(oholds - oholds_was));
	gt_other_sleeps(osleeps);
	fprintf(stderr,
		"[vita] other threads: Sleep calls of 0 ms %u, 1 ms %u, 2 to 9 ms %u, longer %u\n",
		(unsigned int)(osleeps[0] - osleeps_was[0]),
		(unsigned int)(osleeps[1] - osleeps_was[1]),
		(unsigned int)(osleeps[2] - osleeps_was[2]),
		(unsigned int)(osleeps[3] - osleeps_was[3]));
	memcpy(osleeps_was, osleeps, sizeof(osleeps));
	oholds_was = oholds;
	ohold_us_was = ohold_us;
	shut_us_was = shut_us;
	yields_was = yields;
	yield_us_was = yield_us;
	late_was = late;
	waits_was = waits;
	wait_us_was = wait_us;
	sleeps_was = sleeps;
	slept_us_was = slept_us;
	after_us_was = after_us;
	d3d8_worker_progress(&wsent, &wrun, &wrecs);
	if (wrecs)
		fprintf(stderr,
			"[vita] the D3D worker: %u records, batches %u sent, %u run\n",
			(unsigned int)wrecs, (unsigned int)wsent,
			(unsigned int)wrun);
	if (vita_wait_missed)
		fprintf(stderr, "[vita] %u waits ended with no wake seen\n",
			(unsigned int)vita_wait_missed);
	/*
	 * Where every thread is: when nothing was drawn for 10 seconds, and
	 * once a minute for a thread that hangs while the game goes on.
	 */
	if ((ops == ops_was && ops && stalls++ < 6) || ++lines % 6 == 0)
		gt_threads_log();
	calls_was = calls, takes_was = takes, ops_was = ops;
}

static void *mem_log(void *arg)
{
	(void)arg;
	for (;;) {
		SceKernelFreeMemorySizeInfo info;
		struct mallinfo m = mallinfo();

		memset(&info, 0, sizeof(info));
		info.size = sizeof(info);
		sceKernelGetFreeMemorySize(&info);
		SceKernelThreadInfo th;

		memset(&th, 0, sizeof(th));
		th.size = sizeof(th);
		sceKernelGetThreadInfo(g_main_thread, &th);
		fprintf(stderr,
			"[vita] heap %u of %u MB used, main memory %u MB free, main thread status %x wait %x on %x, ran %u ms\n",
			(unsigned int)(m.uordblks / MB),
			_newlib_heap_size_user / MB,
			(unsigned int)(info.size_user / MB),
			(unsigned int)th.status, (unsigned int)th.waitType,
			(unsigned int)th.waitId,
			(unsigned int)(th.runClocks / 1000));
		{
			unsigned int units, pages;

			vita_window_use(&units, &pages);
			fprintf(stderr,
				"[vita] guest window: %u MB of main memory holds %u MB of pages, in %u KB units\n",
				units, pages, vita_unit_kb());
		}
		progress_log();
		sample_log();
		sceKernelDelayThread(10 * 1000 * 1000);
	}
	return NULL;
}

static void mem_log_start(void)
{
	const char *e = getenv("FFXI_VITA_MEMLOG");
	pthread_t t;

	g_main_thread = sceKernelGetThreadId();
	if (e && *e == '1')
		pthread_create(&t, NULL, mem_log, NULL);
	e = getenv("FFXI_VITA_SAMPLE");
	if (e && *e == '1')
		pthread_create(&t, NULL, sampler, NULL);
}

/*
 * A fault in the game would otherwise stop its thread without a word.
 * This writes where it happened to host64.log and ends the process.
 * tools: arm-vita-eabi-addr2line -f -e build/vita/xi-on-anything.elf <pc>
 */
static void on_fault(KuKernelExceptionContext *c)
{
	static const char *const kind[] = { "data abort", "prefetch abort",
					    "undefined instruction" };
	char line[512];
	const uint32_t *sp = (const uint32_t *)c->sp;
	int n;
	SceUID f;

	n = snprintf(
		line, sizeof(line),
		"[vita] fault: %s at pc %08x lr %08x, address %08x (status %08x), thread %08x\n"
		"[vita]   r0 %08x r1 %08x r2 %08x r3 %08x r4 %08x r5 %08x r6 %08x r7 %08x\n"
		"[vita]   r8 %08x r9 %08x r10 %08x r11 %08x r12 %08x sp %08x, main at %08x\n",
		kind[c->exceptionType < 3 ? c->exceptionType : 0],
		(unsigned int)c->pc, (unsigned int)c->lr, (unsigned int)c->FAR,
		(unsigned int)c->FSR, (unsigned int)sceKernelGetThreadId(),
		(unsigned int)c->r0, (unsigned int)c->r1, (unsigned int)c->r2,
		(unsigned int)c->r3, (unsigned int)c->r4, (unsigned int)c->r5,
		(unsigned int)c->r6, (unsigned int)c->r7, (unsigned int)c->r8,
		(unsigned int)c->r9, (unsigned int)c->r10, (unsigned int)c->r11,
		(unsigned int)c->r12, (unsigned int)c->sp,
		(unsigned int)(uintptr_t)&main);
	f = sceIoOpen(APP_DIR "/host64.log",
		      SCE_O_WRONLY | SCE_O_APPEND | SCE_O_CREAT, 0666);
	if (f >= 0) {
		sceIoWrite(f, line, (SceSize)n);
		/* The stack's words: the return addresses among them. */
		if (((uintptr_t)sp & 3) == 0 && (uintptr_t)sp > 0x80000000u) {
			n = snprintf(line, sizeof(line), "[vita]   stack:");
			for (int i = 0; i < 32; ++i)
				n += snprintf(line + n, sizeof(line) - n,
					      " %08x", (unsigned int)sp[i]);
			n += snprintf(line + n, sizeof(line) - n, "\n");
			sceIoWrite(f, line, (SceSize)n);
		}
		sceIoClose(f);
	}
	sceKernelExitProcess(1);
}

static void faults_start(void)
{
	for (SceUInt32 t = 0; t < 3; ++t) {
		int r = kuKernelRegisterExceptionHandler(t, on_fault, NULL,
							 NULL);

		if (r < 0)
			fprintf(stderr, "[vita] no fault handler %u: 0x%x\n",
				(unsigned int)t, (unsigned int)r);
	}
}

static void net_start(void)
{
	static char mem[1 * MB];
	SceNetInitParam param = { mem, sizeof(mem), 0 };
	int r;

	sceSysmoduleLoadModule(SCE_SYSMODULE_NET);
	r = sceNetInit(&param);
	if (r < 0)
		fprintf(stderr, "[vita] sceNetInit failed: 0x%x (no network)\n",
			(unsigned int)r);
	sceNetCtlInit();
}

static int read_args(const char *path, char **out, int room)
{
	FILE *f = fopen(path, "r");
	char line[2048];
	int n = 0;

	if (!f)
		return 0;
	while (n < room && fgets(line, sizeof(line), f)) {
		size_t len = strcspn(line, "\r\n");
		char *eq;

		line[len] = 0;
		eq = strchr(line, '=');
		if (!strncmp(line, "FFXI_", 5) && eq) {
			*eq = 0;
			setenv(line, eq + 1, 1);
			fprintf(stderr, "[vita] set %s=%s\n", line, eq + 1);
		} else if (len) {
			out[n++] = strdup(line);
		}
	}
	fclose(f);
	return n;
}

static int has_arg(int argc, char **argv, const char *name)
{
	for (int i = 1; i < argc; ++i)
		if (!strcmp(argv[i], name))
			return 1;
	return 0;
}

static int is_dir(const char *path)
{
	struct stat st;

	return stat(path, &st) == 0 && S_ISDIR(st.st_mode);
}

/*
 * Empties the log, then opens both streams to append. With stderr at its
 * own offset, its lines and stdout's overwrite each other. The previous
 * run's log is kept, so a crash's log survives the next start.
 */
static void log_start(void)
{
	FILE *empty;

	remove(APP_DIR "/host64.prev.log");
	rename(APP_DIR "/host64.log", APP_DIR "/host64.prev.log");
	empty = fopen(APP_DIR "/host64.log", "w");
	if (empty)
		fclose(empty);
	if (freopen(APP_DIR "/host64.log", "a", stderr))
		setvbuf(stderr, NULL, _IOLBF, 0);
	if (freopen(APP_DIR "/host64.log", "a", stdout))
		setvbuf(stdout, NULL, _IOLBF, 0);
}

int main(int argc, char **argv)
{
	static char *args[MAX_ARGS];
	static char game[] = APP_DIR "/SquareEnix/FINAL FANTASY XI";
	static char reg[] = APP_DIR "/ffxi.reg";
	static char vita_reg[] = APP_DIR "/vita.reg";
	static char overlay[] = APP_DIR "/settings.reg";
	static char data[] = APP_DIR "/data";
	struct stat st;
	int n = 0;
	int ret;

	mkdir("ux0:data", 0777);
	mkdir(APP_DIR, 0777);
	chdir(APP_DIR);
	log_start();
	faults_start();

	scePowerSetArmClockFrequency(444);
	scePowerSetBusClockFrequency(222);
	scePowerSetGpuClockFrequency(222);
	scePowerSetGpuXbarClockFrequency(166);
	net_start();

	args[n++] = argc > 0 && argv[0] ? argv[0] : (char *)"xi-on-anything";
	n += read_args(APP_DIR "/run.args", args + n, MAX_ARGS - 20 - n);
	/* After run.args, which may turn the fourth core off. */
	vita_cores_init();
	fprintf(stderr, "[vita] clocks: CPU %d MHz, bus %d MHz, GPU %d MHz\n",
		scePowerGetArmClockFrequency(), scePowerGetBusClockFrequency(),
		scePowerGetGpuClockFrequency());

	/*
	 * 30 frames a second unless run.args sets a rate. With frame delta
	 * sites the game keeps wall-clock speed at any rate, so no cap.
	 */
	if (!has_arg(n, args, "--fps-divisor") &&
	    !has_arg(n, args, "--fps-limit")) {
		args[n++] = "--fps-divisor";
		args[n++] = frame_supported() ? "0" : "2";
	}
	/* The game's own, cheaper pick of far models. */
	if (!has_arg(n, args, "--lod")) {
		args[n++] = "--lod";
		args[n++] = "game";
	}
	/* Half the game's draw distance, the least the host takes. */
	if (!has_arg(n, args, "--draw-distance")) {
		args[n++] = "--draw-distance";
		args[n++] = "0.5";
	}
	if (!has_arg(n, args, "--game") && is_dir(game)) {
		args[n++] = "--game";
		args[n++] = game;
	}
	if (!has_arg(n, args, "--game"))
		fprintf(stderr,
			"[vita] no game folder: copy it with tools/build_vita.py setup --game (to %s)\n",
			game);
	if (!has_arg(n, args, "--reg") && stat(reg, &st) == 0) {
		args[n++] = "--reg";
		args[n++] = reg;
		/* The Vita's defaults go over the desktop's. */
		if (stat(vita_reg, &st) == 0) {
			args[n++] = "--reg";
			args[n++] = vita_reg;
		}
	}
	if (!has_arg(n, args, "--reg-overlay")) {
		args[n++] = "--reg-overlay";
		args[n++] = overlay;
	}
	if (!has_arg(n, args, "--data-dir")) {
		mkdir(data, 0777);
		args[n++] = "--data-dir";
		args[n++] = data;
	}
	setenv("FFXI_DISCORD", "0", 0);
	setenv("FFXI_FX", "0", 0);
	setenv("FFXI_FPS", "0", 0);
	/*
	 * The frame rate and the busiest functions, in the log, while the
	 * port is tuned. FFXI_PROFILE times every shim, which costs too much
	 * here to leave on.
	 */
	setenv("FFXI_GXM_STATS", "1", 0);
	/* What the game's thread waited for from the D3D worker. */
	setenv("FFXI_D3D_STATS", "1", 0);
	/* Each check stops the game for up to 60 ms. */
	setenv("FFXI_D3D_CHECK", "240", 0);
	setenv("FFXI_AUDIO_STATS", "1", 0);
	/* Character skinning on NEON (runtime/portable/geometry). */
	setenv("FFXI_NATIVE_GEOMETRY", "1", 0);
	/* The zone's scenery drawn by host/gxworld.c. */
	setenv("FFXI_GX_WORLD", "1", 0);
	/*
	 * The PS2 limits (host/ps2eng.inc) start when a frame passes 30 fps
	 * and are full at 15: effects thin out and far poses are skipped.
	 */
	setenv("FFXI_PS2_FRAME_ROOM", "33", 0);
	setenv("FFXI_PS2_FRAME_SLOW", "66", 0);
	/*
	 * Under that pressure a busy effect emitter draws about 12 elements.
	 * The Bastok airship is 12 emitters of up to 45.
	 */
	setenv("FFXI_PS2_FXOWNER", "12", 0);
	setenv("FFXI_VITA_SAMPLE", "1", 0);
	/* Memory and progress every 10 seconds; the sampler logs with it. */
	setenv("FFXI_VITA_MEMLOG", "1", 0);
	args[n] = NULL;

	fprintf(stderr, "[vita] host64 with %d arguments:", n - 1);
	for (int i = 1; i < n; ++i) {
		int secret = i > 1 && (!strcmp(args[i - 1], "--pass") ||
				       !strcmp(args[i - 1], "--otp"));

		fprintf(stderr, " %s", secret ? "(hidden)" : args[i]);
	}
	fprintf(stderr, "\n");
#ifdef XI_WII_TRANSLATION
	fprintf(stderr, "[vita] translation: with the Wii's cuts\n");
#endif

	mem_log_start();
	ret = xi_host_main(n, args);
	fprintf(stderr, "[vita] host exit %d\n", ret);
	fflush(NULL);
	sceKernelExitProcess(0);
	return ret;
}
