/*
 * The PS2 client's limits on the Vita. Included by host64.c. These cut the
 * game thread's work in crowds, which is the Vita's limit:
 *   chars_cap   at most FFXI_VITA_CHARS characters drawn (15, the PS2's
 *               floor; 0 leaves Config 60's)
 *   ps2eng.inc  hidden actors keep their last pose, and effects thin out
 *               as frames get long (FFXI_PS2_ENGINE=0 turns these off)
 *   dispobj.inc only the nearest actors get an object (FFXI_DISPOBJ=0 off)
 *   data_heap   the game's pool 58 MB, not 90 (FFXI_POOL_DATA_MB)
 *   collprune   collision tests skip meshes out of reach
 *               (FFXI_COLL_PRUNE)
 * The Wii's pager and heap rules (ps2limits.inc) are not used. The budget
 * for effects and the gate on file opens need what only the Wii has.
 * vita_ps2_setup() sets it all up from main().
 */
static int xi_ps2_limits(void)
{
	const char *e = getenv("FFXI_PS2");

	return !e || !*e || strcmp(e, "0") != 0;
}

#if defined(FFXI_HOOK_CHARS_CAP) && defined(FFXI_CHARS_DRAWN)
#define HAVE_CHARS_CAP 1
extern GuestFn rt_hook_chars_cap;
/* g_cap_mode and g_cap are dispobj.inc's view of the cap. */
static int g_cap_mode, g_cap = -1;

/* The game has stored Config 60 as its cap, which is one more than drawn. */
static void chars_cap(Guest *g)
{
	(void)g;
	wr32(FFXI_CHARS_DRAWN + RD + 4u, (uint32_t)g_cap + 1u);
}

static void setup_chars_cap(void)
{
	const char *e = getenv("FFXI_VITA_CHARS");
	int cap = e && *e ? atoi(e) : 15;

	if (!xi_ps2_limits() || cap <= 0)
		return;
	g_cap = cap > 254 ? 254 : cap;
	g_cap_mode = 1;
	rt_hook_chars_cap = chars_cap;
	fprintf(stderr,
		"[charcap] at most %d characters drawn (FFXI_VITA_CHARS; 0 is Config 60's)\n",
		g_cap);
}
#else
static void setup_chars_cap(void)
{
	fprintf(stderr,
		"[charcap] build %s has no chars_cap hook: Config 60 sets the cap\n",
		FFXI_BUILD);
}
#endif

/*
 * data_heap: hooked where the game has chosen its pool's size. The pool is
 * one block of real memory here, whatever the game uses of it. Its Data
 * heap becomes FFXI_POOL_DATA_MB (32; 0 leaves the game's 64) and the other
 * four heaps stay as they are. The Wii runs 28 MB with the same caps. A
 * heap too small for what one scene refers to makes the game load again
 * and wait for ever.
 */
#if defined(FFXI_HOOK_DATA_HEAP)
extern GuestFn rt_hook_data_heap;
static uint32_t g_data_heap; /* bytes */

static void data_heap(Guest *g)
{
	uint32_t was = g->edi;

	g->edi = g_data_heap;
	g->ecx = g_data_heap + 0x1A02000u;
	fprintf(stderr,
		"[ps2] the Data heap: %.2f MB in place of the game's %.2f (the pool %.2f MB in place of %.2f)\n",
		g_data_heap / 1048576.0, was / 1048576.0,
		(g_data_heap + 0x1A02000u) / 1048576.0,
		(was + 0x1A02000u) / 1048576.0);
}

static void setup_data_heap(void)
{
	const char *e = getenv("FFXI_POOL_DATA_MB");
	double mb = e && *e ? atof(e) : xi_ps2_limits() ? 32.0 : 0.0;

	if (mb <= 0)
		return;
	mb = mb < 4 ? 4 : mb > 256 ? 256 : mb;
	g_data_heap = ((uint32_t)(mb * 1048576.0) + 0x8000u) & ~0xFFFFu;
	rt_hook_data_heap = data_heap;
}
#else
static void setup_data_heap(void)
{
	fprintf(stderr,
		"[ps2] build %s has no data_heap hook: the pool is the game's size\n",
		FFXI_BUILD);
}
#endif

#include "resfree.inc"

#include "ps2eng.inc"

#include "dispobj.inc"

#include "collprune.inc"

static void vita_ps2_setup(void)
{
	if (xi_ps2_limits()) {
		setenv("FFXI_PS2_ENGINE", "1", 0);
		/* As the Wii: a hidden actor is not posed, however near. */
		setenv("FFXI_PS2_POSENEAR", "0", 0);
		setenv("FFXI_DISPOBJ", "1", 0);
	}
	setup_data_heap();
	setup_chars_cap();
	setup_ps2_engine();
	dispobj_setup();
	collprune_setup();
}
