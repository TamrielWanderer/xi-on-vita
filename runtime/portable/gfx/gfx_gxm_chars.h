/*
 * The character programs of gfx_gxm.c, and how their uniforms are packed.
 * Apart from the device so tests/gfx/gxm_chars_test.c can check the
 * packing on a PC.
 *
 * The vertex program reads one array, u_c. It starts with GXM_CH_HEAD
 * float4s for a draw's state, then three float4s for each bone.
 *
 *    0-3   world x view x projection, by column
 *    4-6   world, by column (x, y, z)
 *    7     1 / viewport width, 1 / viewport height, mirrored, 0
 *    8     fog end, 1 / (end - start), fog on, 0
 *    9     the device's ambient
 *   10-12  material diffuse, ambient, emissive
 *   13-32  four lights, as GfxCharLight
 *
 * A bone is columns x, y and z of its D3D matrix, so a dot product with a
 * row vector gives one coordinate.
 */
#pragma once

#include <string.h>

#include "../gfx.h"

#define GXM_CH_HEAD 33
#define GXM_CH_BONES 128
#define GXM_CH_FLOATS ((GXM_CH_HEAD + 3 * GXM_CH_BONES) * 4)

/*
 * The program text below spells these out: u_c[417], 33.0, 127.0. Every
 * index it casts to int is a whole number, so it does not matter whether
 * the GPU's cast truncates or rounds.
 */
_Static_assert(GXM_CH_HEAD == 33 && GXM_CH_BONES == 128,
	       "change GXM_CHARS_VS with them");

/* One light. b is the index of its first float4 in u_c. */
#define GXM_CH_LIGHT(b)                                                  \
	"  {\n"                                                          \
	"    float4 lp = u_c[" b "];\n"                                  \
	"    float4 ld = u_c[" b " + 1];\n"                              \
	"    float4 la = u_c[" b " + 4];\n"                              \
	"    float3 lv = lp.xyz - wp;\n"                                 \
	"    float dist = length(lv);\n"                                 \
	"    float pt = step(1.5, ld.w);\n"                              \
	"    float3 l = lerp(ld.xyz, lv / max(dist, 1e-6), pt);\n"       \
	"    float at = step(dist, lp.w) /\n"                            \
	"      max(la.x + la.y * dist + la.z * dist * dist, 1e-6);\n"    \
	"    at = step(0.5, ld.w) * lerp(1.0, at, pt);\n"                \
	"    amb += u_c[" b " + 3].rgb * at;\n"                          \
	"    dif += u_c[" b " + 2].rgb * (at * max(dot(wn, l), 0.0));\n" \
	"  }\n"

/*
 * a_pa and a_pb are the position times each bone's weight, with the weight
 * in w. a_bone is the two bones, then the two a mirrored copy uses. a_mir
 * is the axis the mirror flips for each: 0 none, 1 x, 2 y, 3 z, in two
 * bits each.
 */
static const char GXM_CHARS_VS[] =
	"uniform float4 u_c[417];\n"
	"void main(float4 a_pa, float4 a_pb, float3 a_na, float3 a_nb,\n"
	"  float4 a_bone, float a_mir, float2 a_uv,\n"
	"  out float4 o_pos : POSITION,\n"
	"  out float4 o_d : COLOR0,\n"
	"  out float2 o_uv : TEXCOORD0,\n"
	"  out float2 o_fz : TEXCOORD1)\n{\n"
	"  float mirrored = u_c[7].z;\n"
	"  float2 bi = lerp(a_bone.xy, a_bone.zw, mirrored);\n"
	"  float mb = floor(a_mir * 0.25 + 0.01);\n"
	"  float ma = a_mir - 4.0 * mb;\n"
	"  float3 axis = float3(1.0, 2.0, 3.0);\n"
	"  float3 tol = float3(0.25, 0.25, 0.25);\n"
	"  float3 sa = float3(1.0, 1.0, 1.0) -\n"
	"    2.0 * mirrored * step(abs(axis - ma), tol);\n"
	"  float3 sb = float3(1.0, 1.0, 1.0) -\n"
	"    2.0 * mirrored * step(abs(axis - mb), tol);\n"
	"  float4 va = float4(a_pa.xyz * sa, a_pa.w);\n"
	"  float4 vb = float4(a_pb.xyz * sb, a_pb.w);\n"
	"  float3 na = a_na * sa;\n"
	"  float3 nb = a_nb * sb;\n"
	"  float fa = 3.0 * floor(clamp(bi.x, 0.0, 127.0) + 0.5) + 33.0;\n"
	"  float fb = 3.0 * floor(clamp(bi.y, 0.0, 127.0) + 0.5) + 33.0;\n"
	"  float4 a0 = u_c[(int)fa];\n"
	"  float4 a1 = u_c[(int)(fa + 1.0)];\n"
	"  float4 a2 = u_c[(int)(fa + 2.0)];\n"
	"  float4 b0 = u_c[(int)fb];\n"
	"  float4 b1 = u_c[(int)(fb + 1.0)];\n"
	"  float4 b2 = u_c[(int)(fb + 2.0)];\n"
	"  float4 p = float4(dot(va, a0) + dot(vb, b0),\n"
	"    dot(va, a1) + dot(vb, b1), dot(va, a2) + dot(vb, b2), 1.0);\n"
	"  float3 n = float3(dot(na, a0.xyz) + dot(nb, b0.xyz),\n"
	"    dot(na, a1.xyz) + dot(nb, b1.xyz),\n"
	"    dot(na, a2.xyz) + dot(nb, b2.xyz));\n"
	"  float3 wp = float3(dot(p, u_c[4]), dot(p, u_c[5]), dot(p, u_c[6]));\n"
	"  float3 wn = normalize(float3(dot(n, u_c[4].xyz),\n"
	"    dot(n, u_c[5].xyz), dot(n, u_c[6].xyz)));\n"
	"  float4 pos = float4(dot(p, u_c[0]), dot(p, u_c[1]),\n"
	"    dot(p, u_c[2]), dot(p, u_c[3]));\n"
	"  float fog = saturate((u_c[8].x - pos.w) * u_c[8].y);\n"
	"  o_fz = float2(lerp(1.0, fog, u_c[8].z), pos.w);\n"
	"  pos.x += pos.w * u_c[7].x;\n"
	"  pos.y -= pos.w * u_c[7].y;\n"
	"  pos.z = 2.0 * pos.z - pos.w;\n"
	"  o_pos = pos;\n"
	"  o_uv = a_uv;\n"
	"  float3 amb = u_c[9].rgb;\n"
	"  float3 dif = float3(0.0, 0.0, 0.0);\n" GXM_CH_LIGHT("13")
		GXM_CH_LIGHT("18") GXM_CH_LIGHT("23") GXM_CH_LIGHT(
			"28") "  o_d = float4(saturate(u_c[11].rgb * amb + u_c[10].rgb * dif +\n"
			      "    u_c[12].rgb), u_c[10].a);\n}\n";

/*
 * The game's two texture stages and its alpha test. u_f is the texture
 * factor, the fog color, then the alpha reference (0 to 255) in x.
 */
static const char GXM_CHARS_FS[] =
	"uniform sampler2D tex0;\n"
	"uniform float4 u_f[3];\n"
	"float4 main(float4 vin_d : COLOR0, float2 vin_uv : TEXCOORD0,\n"
	"  float2 vin_fz : TEXCOORD1) : COLOR\n{\n"
	"  float4 tx = tex2D(tex0, vin_uv);\n"
	"  float3 c = saturate(2.0 * tx.rgb * vin_d.rgb);\n"
	"  c = saturate(2.0 * c * u_f[0].rgb);\n"
	"  float a = saturate(2.0 * tx.a * u_f[0].a);\n"
	"  a = saturate(4.0 * a * u_f[0].a);\n"
	"  if (!(a * 255.0 > u_f[2].x))\n"
	"    discard;\n"
	"  c = lerp(u_f[1].rgb, c, saturate(vin_fz.x));\n"
	"  return float4(c, a);\n}\n";

/* Column c of a D3D matrix. */
static inline void gxm_ch_column(float *out, const float *m, int c)
{
	out[0] = m[c];
	out[1] = m[4 + c];
	out[2] = m[8 + c];
	out[3] = m[12 + c];
}

/* The first GXM_CH_HEAD float4s of u_c for a state. */
static inline void gxm_ch_head(float *u, const GfxCharState *s,
			       const float pixel[2], int mirrored)
{
	float span = s->fog[1] - s->fog[0];

	for (int c = 0; c < 4; ++c)
		gxm_ch_column(u + 4 * c, s->wvp, c);
	for (int c = 0; c < 3; ++c)
		gxm_ch_column(u + 16 + 4 * c, s->world, c);
	u[28] = pixel[0];
	u[29] = pixel[1];
	u[30] = mirrored ? 1.0f : 0.0f;
	u[31] = 0.0f;
	u[32] = s->fog[1];
	u[33] = 1.0f / (span > 1e-6f ? span : 1e-6f);
	u[34] = s->fog[2] > 0.0f ? 1.0f : 0.0f;
	u[35] = 0.0f;
	memcpy(u + 36, s->ambient, 16);
	memcpy(u + 40, s->mat_diffuse, 16);
	memcpy(u + 44, s->mat_ambient, 16);
	memcpy(u + 48, s->mat_emissive, 16);
	memcpy(u + 52, s->light, sizeof(s->light));
}

/* n bones of a palette, after the head. */
static inline void gxm_ch_bones(float *u, const float *palette, uint32_t n)
{
	float *o = u + 4 * GXM_CH_HEAD;

	for (uint32_t b = 0; b < n; ++b, palette += 16, o += 12)
		for (int c = 0; c < 3; ++c)
			gxm_ch_column(o + 4 * c, palette, c);
}

/* The fragment program's u_f. */
static inline void gxm_ch_frag(float u[12], const GfxCharState *s,
			       float alpha_ref)
{
	memcpy(u, s->tfactor, 16);
	memcpy(u + 4, s->fog_col, 16);
	u[8] = alpha_ref;
	u[9] = u[10] = u[11] = 0.0f;
}
