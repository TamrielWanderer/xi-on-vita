/*
 * The PS2 client's limits on the Vita. Included by host64.c. These cut the
 * game thread's work in crowds, which is the Vita's limit:
 *   chars_cap   at most FFXI_VITA_CHARS characters drawn (15, the PS2's
 *               floor; 0 leaves Config 60's)
 *   ps2eng.inc  hidden actors keep their last pose, and effects thin out
 *               as frames get long (FFXI_PS2_ENGINE=0 turns these off)
 *   dispobj.inc only the nearest actors get an object (FFXI_DISPOBJ=0 off)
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

#include "resfree.inc"

#include "ps2eng.inc"

#include "dispobj.inc"

static void vita_ps2_setup(void)
{
	if (xi_ps2_limits()) {
		setenv("FFXI_PS2_ENGINE", "1", 0);
		/* As the Wii: a hidden actor is not posed, however near. */
		setenv("FFXI_PS2_POSENEAR", "0", 0);
		setenv("FFXI_DISPOBJ", "1", 0);
	}
	setup_chars_cap();
	setup_ps2_engine();
	dispobj_setup();
}
