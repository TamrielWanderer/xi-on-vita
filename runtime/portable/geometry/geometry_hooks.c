/* geometry_guest.c's wrappers on this build's skinning functions (recomp/meta/builds.json "wraps" and
 * "geometry"). Off unless FFXI_NATIVE_GEOMETRY=1; builds without a verified layout keep the
 * translation. Each wrapper falls back to the original body it replaces. */
#include "build.h"
#include "geometry_guest.h"
#include "runtime.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifndef FFXI_GEOMETRY_CHECK
#define FFXI_GEOMETRY_CHECK 0
#endif

#if FFXI_GEOMETRY_LAYOUT == 1
#define ORIGINAL(name)                 \
	extern GuestFn rt_wrap_##name; \
	extern const GuestFn rt_orig_##name
ORIGINAL(geometry_parent);
ORIGINAL(geometry_feature_sse);
ORIGINAL(geometry_feature_sse2);
ORIGINAL(geometry_rigid);
ORIGINAL(geometry_weighted);
#undef ORIGINAL
static const GeometryLayout layout = { FFXI_GEOMETRY_INFO,
				       FFXI_GEOMETRY_CALLBACK,
				       FFXI_GEOMETRY_PALETTE,
				       FFXI_GEOMETRY_COUNTS };
static void parent(Guest *g)
{
	if (!geometry_guest_run(g, &layout, rt_orig_geometry_parent))
		rt_orig_geometry_parent(g);
}
static void feature_sse(Guest *g)
{
	geometry_guest_feature(g, rt_orig_geometry_feature_sse);
}
static void feature_sse2(Guest *g)
{
	geometry_guest_feature(g, rt_orig_geometry_feature_sse2);
}
static void rigid(Guest *g)
{
	geometry_guest_rigid(g, rt_orig_geometry_rigid);
}
static void weighted(Guest *g)
{
	geometry_guest_weighted(g, rt_orig_geometry_weighted);
}
#endif

#if FFXI_GEOMETRY_LAYOUT == 1 && FFXI_GEOMETRY_CHECK
/* Whether the 32-bit value v is in the image's bytes [from, from + n). */
static int has32(uint32_t from, uint32_t n, uint32_t v)
{
	for (uint32_t a = from; a + 4 <= from + n; ++a)
		if (rd32(a) == v)
			return 1;
	return 0;
}

/* A call of target (E8 rel32), or its address as a value. */
static int refers(uint32_t from, uint32_t n, uint32_t target)
{
	for (uint32_t a = from; a + 5 <= from + n; ++a)
		if (rd8(a) == 0xE8 && a + 5 + rd32(a + 1) == target)
			return 1;
	return has32(from, n, target);
}

/* Logs where the image calls target, up to four places. */
static void callers_log(const char *what, uint32_t target)
{
	uint32_t from = rt_image_base + RD + rt_image_text_rva;
	uint32_t end = from + rt_image_text_size;
	char line[96];
	int o = 0, n = 0;

	for (uint32_t a = from; a + 5 <= end && n < 4; ++a)
		if (rd8(a) == 0xE8 && a + 5 + rd32(a + 1) == target) {
			o += snprintf(line + o, sizeof(line) - (size_t)o,
				      " %08x", (unsigned)(a - RD));
			n++;
		}
	rt_log("[recomp] geometry: %s is called from:%s\n", what,
	       n ? line : " nowhere directly");
}

/*
 * This build's addresses were carried over from 2025-11-12 by their offsets
 * (the functions' sizes and order match in recomp/meta). The image must agree
 * before anything is replaced: both feature getters read the info pointer,
 * the parent uses the other three addresses and a getter, and the code from
 * the parent up to the leaves calls both leaves.
 */
static int carried_ok(void)
{
	enum { GETTER = 16, PARENT = 3776 };
	uint32_t parent = FFXI_WRAP_GEOMETRY_PARENT + RD;
	uint32_t sse = FFXI_WRAP_GEOMETRY_FEATURE_SSE + RD,
		 sse2 = FFXI_WRAP_GEOMETRY_FEATURE_SSE2 + RD;
	uint32_t rigid = FFXI_WRAP_GEOMETRY_RIGID + RD,
		 weighted = FFXI_WRAP_GEOMETRY_WEIGHTED + RD;
	uint32_t upto = rigid > parent ? rigid - parent : PARENT;
	int ok[8] = {
		has32(sse, GETTER, layout.info + RD),
		has32(sse2, GETTER, layout.info + RD),
		refers(parent, upto, rigid),
		refers(parent, upto, weighted),
		refers(parent, PARENT, sse) || refers(parent, PARENT, sse2),
		has32(parent, PARENT, layout.callback + RD),
		has32(parent, PARENT, layout.palette + RD),
		has32(parent, PARENT, layout.counts + RD),
	};
	int all = rt_orig_geometry_parent && rt_orig_geometry_rigid &&
		  rt_orig_geometry_weighted && rt_orig_geometry_feature_sse &&
		  rt_orig_geometry_feature_sse2;

	for (int i = 0; i < 8; ++i)
		all = all && ok[i];
	rt_log("[recomp] geometry: carried-over addresses %s: getters %d %d, rigid %d and weighted %d called by the parent's code, parent uses a getter %d callback %d palette %d counts %d\n",
	       all ? "agree with the image" : "do NOT agree, left off", ok[0],
	       ok[1], ok[2], ok[3], ok[4], ok[5], ok[6], ok[7]);
	if (!ok[2])
		callers_log("rigid", rigid);
	if (!ok[3])
		callers_log("weighted", weighted);
	return all;
}
#endif

void geometry_hooks_init(void)
{
	const char *enabled = getenv("FFXI_NATIVE_GEOMETRY");
	if (!enabled || strcmp(enabled, "1"))
		return;
#if FFXI_GEOMETRY_LAYOUT == 1
	/* all or nothing, and never over another extension's wrapper */
	if (rt_wrap_geometry_parent || rt_wrap_geometry_feature_sse ||
	    rt_wrap_geometry_feature_sse2 || rt_wrap_geometry_rigid ||
	    rt_wrap_geometry_weighted)
		return;
#if FFXI_GEOMETRY_CHECK
	if (!carried_ok())
		return;
#endif
	rt_wrap_geometry_feature_sse = feature_sse;
	rt_wrap_geometry_feature_sse2 = feature_sse2;
	rt_wrap_geometry_rigid = rigid;
	rt_wrap_geometry_weighted = weighted;
	rt_wrap_geometry_parent = parent;
	rt_log("[recomp] geometry: opt-in SSE-order adapter installed for %s; guarded fallback active\n",
	       FFXI_BUILD);
#else
	rt_log("[recomp] geometry: no verified adapter for %s; original translation retained\n",
	       FFXI_BUILD);
#endif
}
