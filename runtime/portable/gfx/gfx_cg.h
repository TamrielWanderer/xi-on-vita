/*
 * Cg shader text for the PS Vita's own compiler (gfx_cg.c), for gfx_gxm.c.
 * The same fixed function pipeline as gfx_hlsl.c, as one vertex program and
 * one fragment program. GXM compiles and caches the two apart.
 */
#pragma once

#include <stdint.h>

#include "../gfx.h"

/*
 * The vertex program for a key. Its inputs are real vertex attributes named
 * va0 .. va16 by input register, typed by the key's elements. Malloc'd. NULL
 * when a vs.1.x shader uses something the translator does not know.
 */
char *gfx_cg_vs(const GfxVsKey *vk, const uint32_t *vs_tokens);
/*
 * The fragment program for a key. It reads the first ntex texture coordinate
 * sets of the vertex program it is drawn with. Its samplers are tex0 .. tex7
 * by stage. Malloc'd, or NULL when a ps.1.x shader cannot be translated.
 */
char *gfx_cg_fs(const GfxFsKey *fk, int ntex, const uint32_t *ps_tokens);

/*
 * A uniform of the generated programs: its name, where its floats are in
 * GfxU, and how many. gfx_gxm.c looks each one up in a compiled program and
 * copies those it finds.
 */
struct gfx_cg_uniform {
	char name[20];
	uint16_t offset; /* in floats */
	uint16_t count;
};
extern const struct gfx_cg_uniform *gfx_cg_uniforms(int *n);
