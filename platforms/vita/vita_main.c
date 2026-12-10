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
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include <psp2/kernel/processmgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/kernel/threadmgr.h>
#include <psp2/net/net.h>
#include <psp2/net/netctl.h>
#include <psp2/power.h>
#include <psp2/sysmodule.h>

#include "../../host/frame.h"

int xi_host_main(int argc, char **argv);

#define APP_DIR "ux0:data/xi-on-anything"
#define MAX_ARGS 64
#define MB (1024u * 1024u)

/*
 * The C heap: the host, SDL, mbedtls and the renderer. The game's own
 * memory is not in it (plat_vita.c).
 */
unsigned int _newlib_heap_size_user = 96 * MB;
unsigned int sceUserMainThreadStackSize = 2 * MB;

/*
 * FFXI_VITA_MEMLOG=1 (run.args): the C heap in use and the main memory
 * left, logged every 10 seconds. For sizing the heap.
 */
static void *mem_log(void *arg)
{
	(void)arg;
	for (;;) {
		SceKernelFreeMemorySizeInfo info;
		struct mallinfo m = mallinfo();

		memset(&info, 0, sizeof(info));
		info.size = sizeof(info);
		sceKernelGetFreeMemorySize(&info);
		fprintf(stderr,
			"[vita] heap %u of %u MB used, main memory %u MB free\n",
			(unsigned int)(m.uordblks / MB),
			_newlib_heap_size_user / MB,
			(unsigned int)(info.size_user / MB));
		sceKernelDelayThread(10 * 1000 * 1000);
	}
	return NULL;
}

static void mem_log_start(void)
{
	const char *e = getenv("FFXI_VITA_MEMLOG");
	pthread_t t;

	if (e && *e == '1')
		pthread_create(&t, NULL, mem_log, NULL);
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

	scePowerSetArmClockFrequency(444);
	scePowerSetBusClockFrequency(222);
	scePowerSetGpuClockFrequency(222);
	scePowerSetGpuXbarClockFrequency(166);
	net_start();

	args[n++] = argc > 0 && argv[0] ? argv[0] : (char *)"xi-on-anything";
	n += read_args(APP_DIR "/run.args", args + n, MAX_ARGS - 12 - n);

	/*
	 * 30 frames a second unless run.args sets a rate. With frame delta
	 * sites the game keeps wall-clock speed at any rate, so no cap.
	 */
	if (!has_arg(n, args, "--fps-divisor") &&
	    !has_arg(n, args, "--fps-limit")) {
		args[n++] = "--fps-divisor";
		args[n++] = frame_supported() ? "0" : "2";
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
	args[n] = NULL;

	fprintf(stderr, "[vita] host64 with %d arguments:", n - 1);
	for (int i = 1; i < n; ++i) {
		int secret = i > 1 && (!strcmp(args[i - 1], "--pass") ||
				       !strcmp(args[i - 1], "--otp"));

		fprintf(stderr, " %s", secret ? "(hidden)" : args[i]);
	}
	fprintf(stderr, "\n");

	mem_log_start();
	ret = xi_host_main(n, args);
	fprintf(stderr, "[vita] host exit %d\n", ret);
	fflush(NULL);
	sceKernelExitProcess(0);
	return ret;
}
