/*
 * Cg for a draw's keys (gfx.h), for the PS Vita's compiler. See gfx_cg.h.
 *
 * It follows gfx_hlsl.c. The differences:
 *   - Vertices come in as attributes, not as bytes fetched by hand. GXM
 *     links each attribute to a stream, offset and type, so gfx_gxm.c makes
 *     a vertex program per layout.
 *   - Uniforms are plain globals found by name. The compiler drops the ones
 *     a program does not read.
 *   - A float4x4 holds D3D's bytes as they are, and mul(v, m) is D3D's
 *     v * M.
 *   - GXM's clip space is OpenGL's in z (-w to w), with y up and row 0 of a
 *     target at the top, as in D3D. So only z is remapped.
 *   - D3D8 puts pixel centers on integers and GXM on half-integers, so
 *     every position moves by half a pixel.
 *
 * Not written yet: vs.1.x and ps.1.x shaders, flat shading.
 */
#include <stdarg.h>
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "gfx_cg.h"

struct sb {
	char *s;
	size_t len, cap;
};

__attribute__((format(printf, 2, 3))) static void put(struct sb *b,
						      const char *fmt, ...)
{
	va_list ap;

	for (;;) {
		size_t room = b->cap - b->len;
		int n;

		va_start(ap, fmt);
		n = b->cap ? vsnprintf(b->s + b->len, room, fmt, ap) : -1;
		va_end(ap);
		if (n >= 0 && (size_t)n < room) {
			b->len += (size_t)n;
			return;
		}
		b->cap = b->cap ? b->cap * 2 : 8192;
		if (n >= 0 && b->cap < b->len + (size_t)n + 1)
			b->cap = b->len + (size_t)n + 1;
		b->s = realloc(b->s, b->cap);
		if (!b->s)
			abort();
	}
}

/* --- uniforms --- */
#define NUNIFORMS (3 + 8 + 10 + GFX_NLIGHTS * 7 + 2)
static struct gfx_cg_uniform g_uniforms[NUNIFORMS];
static int g_nuniforms;

static void uniform(const char *name, size_t byte_offset, unsigned int count)
{
	struct gfx_cg_uniform *u = &g_uniforms[g_nuniforms++];

	snprintf(u->name, sizeof(u->name), "%s", name);
	u->offset = (uint16_t)(byte_offset / sizeof(float));
	u->count = (uint16_t)count;
}

const struct gfx_cg_uniform *gfx_cg_uniforms(int *n)
{
	static const char *const light[7] = { "diffuse", "specular", "ambient",
					      "pos",	 "dir",	     "att",
					      "spot" };
	char name[20];

	if (!g_nuniforms) {
		uniform("u_wvp", offsetof(GfxU, wvp), 16);
		uniform("u_wv", offsetof(GfxU, wv), 16);
		uniform("u_wvit", offsetof(GfxU, wvit), 16);
		for (int i = 0; i < 8; ++i) {
			snprintf(name, sizeof(name), "u_texm%d", i);
			uniform(name, offsetof(GfxU, texm[i]), 16);
		}
		uniform("u_mat_d", offsetof(GfxU, mat_d), 4);
		uniform("u_mat_a", offsetof(GfxU, mat_a), 4);
		uniform("u_mat_s", offsetof(GfxU, mat_s), 4);
		uniform("u_mat_e", offsetof(GfxU, mat_e), 4);
		uniform("u_params", offsetof(GfxU, params), 4);
		uniform("u_ambient", offsetof(GfxU, ambient), 4);
		uniform("u_tfactor", offsetof(GfxU, tfactor), 4);
		uniform("u_fogcolor", offsetof(GfxU, fogcolor), 4);
		uniform("u_params2", offsetof(GfxU, params2), 4);
		uniform("u_vp", offsetof(GfxU, vp), 4);
		for (int i = 0; i < GFX_NLIGHTS; ++i)
			for (int j = 0; j < 7; ++j) {
				snprintf(name, sizeof(name), "u_l%d_%s", i,
					 light[j]);
				uniform(name,
					offsetof(GfxU, light[i]) +
						(size_t)j * 16,
					4);
			}
		uniform("u_vsc", offsetof(GfxU, vsc), GFX_NVSC * 4);
		uniform("u_psc", offsetof(GfxU, psc), GFX_NPSC * 4);
	}
	*n = g_nuniforms;
	return g_uniforms;
}

static void emit_uniforms(struct sb *b, int vertex, int nlights)
{
	static const char *const light[7] = { "diffuse", "specular", "ambient",
					      "pos",	 "dir",	     "att",
					      "spot" };

	if (vertex) {
		put(b, "uniform float4x4 u_wvp;\nuniform float4x4 u_wv;\n"
		       "uniform float4x4 u_wvit;\n");
		for (int i = 0; i < 8; ++i)
			put(b, "uniform float4x4 u_texm%d;\n", i);
		put(b, "uniform float4 u_mat_d;\nuniform float4 u_mat_a;\n"
		       "uniform float4 u_mat_s;\nuniform float4 u_mat_e;\n"
		       "uniform float4 u_ambient;\nuniform float4 u_vp;\n");
		for (int i = 0; i < nlights; ++i)
			for (int j = 0; j < 7; ++j)
				put(b, "uniform float4 u_l%d_%s;\n", i,
				    light[j]);
	} else {
		put(b, "uniform float4 u_tfactor;\n"
		       "uniform float4 u_fogcolor;\n");
	}
	put(b, "uniform float4 u_params;\nuniform float4 u_params2;\n");
}

/* --- vertex --- */
/* An attribute's Cg type, and v<reg> as a float4 made from it. */
static void emit_fetch(struct sb *b, const GfxVsKey *k, int reg)
{
	const GfxElem *e = &k->el[reg];

	if (!e->used) {
		put(b, "  float4 v%d = float4(0.0, 0.0, 0.0, 1.0);\n", reg);
		return;
	}
	switch (e->type) {
	case GFX_FLOAT1:
		put(b, "  float4 v%d = float4(a%d, 0.0, 0.0, 1.0);\n", reg,
		    reg);
		break;
	case GFX_FLOAT2:
	case GFX_SHORT2:
		put(b, "  float4 v%d = float4(a%d, 0.0, 1.0);\n", reg, reg);
		break;
	case GFX_FLOAT3:
		put(b, "  float4 v%d = float4(a%d, 1.0);\n", reg, reg);
		break;
	case GFX_D3DCOLOR: /* the bytes are b, g, r, a */
		put(b, "  float4 v%d = a%d.zyxw;\n", reg, reg);
		break;
	default:
		put(b, "  float4 v%d = a%d;\n", reg, reg);
		break;
	}
}

static const char *attr_type(uint8_t type)
{
	switch (type) {
	case GFX_FLOAT1:
		return "float";
	case GFX_FLOAT2:
	case GFX_SHORT2:
		return "float2";
	case GFX_FLOAT3:
		return "float3";
	default:
		return "float4";
	}
}

static int elem_components(uint8_t type)
{
	switch (type) {
	case GFX_FLOAT1:
		return 1;
	case GFX_FLOAT2:
	case GFX_SHORT2:
		return 2;
	case GFX_FLOAT3:
		return 3;
	default:
		return 4;
	}
}

static void emit_vs_signature(struct sb *b, const GfxVsKey *k)
{
	put(b, "void main(\n");
	for (int r = 0; r < GFX_NREGS; ++r)
		if (k->el[r].used)
			put(b, "  %s a%d,\n", attr_type(k->el[r].type), r);
	put(b, "  out float4 o_pos : POSITION,\n"
	       "  out float4 o_d : COLOR0,\n"
	       "  out float4 o_s : COLOR1,\n");
	for (int i = 0; i < k->ntex; ++i)
		put(b, "  out float4 o_t%d : TEXCOORD%d,\n", i, i);
	/* x: the fog factor. y: the eye-space depth. */
	put(b, "  out float2 o_fz : TEXCOORD8)\n{\n");
}

/* D3D's clip space into GXM's. */
static void emit_vs_end(struct sb *b)
{
	put(b, "  o_pos.x += o_pos.w / u_vp.z;\n"
	       "  o_pos.y -= o_pos.w / u_vp.w;\n"
	       "  o_pos.z = 2.0 * o_pos.z - o_pos.w;\n}\n");
}

/* A D3DMATERIALCOLORSOURCE: the vertex's color if it has one. */
static const char *mcs(const GfxVsKey *k, int src, const char *mat)
{
	return src == 1 && k->el[GFX_R_DIFFUSE].used  ? "v5" :
	       src == 2 && k->el[GFX_R_SPECULAR].used ? "v6" :
							mat;
}

static void emit_fog_factor(struct sb *b, const char *dst, int mode,
			    const char *dist)
{
	switch (mode) {
	case 1:
		put(b, "  %s = saturate(exp(-u_params2.x * %s));\n", dst, dist);
		break;
	case 2:
		put(b,
		    "  %s = saturate(exp(-(u_params2.x * %s) * (u_params2.x * %s)));\n",
		    dst, dist, dist);
		break;
	case 3:
		put(b,
		    "  {\n    float fog_span = u_params.w - u_params.z;\n"
		    "    if (abs(fog_span) < 1e-6)\n      fog_span = 1e-6;\n"
		    "    %s = saturate((u_params.w - %s) / fog_span);\n  }\n",
		    dst, dist);
		break;
	default:
		put(b, "  %s = 1.0;\n", dst);
		break;
	}
}

/*
 * D3D lighting from N and pe (view space) and the material colors cd, ca,
 * cs, ce in scope, into lit_d and lit_s.
 */
static void emit_lighting(struct sb *b, const GfxVsKey *k)
{
	put(b, "  float3 amb = u_ambient.rgb;\n"
	       "  float3 dif = float3(0.0, 0.0, 0.0);\n"
	       "  float3 spc = float3(0.0, 0.0, 0.0);\n");
	if (k->specular) {
		if (k->localviewer)
			put(b, "  float vl = length(pe);\n"
			       "  float3 V = float3(0.0, 0.0, -1.0);\n"
			       "  if (vl > 1e-20)\n    V = -pe / vl;\n");
		else
			put(b, "  float3 V = float3(0.0, 0.0, -1.0);\n");
	}
	for (int i = 0; i < k->nlights; ++i) {
		int t = k->light_type[i];

		put(b, "  {\n");
		if (t == 3) {
			put(b,
			    "    float3 l = u_l%d_dir.xyz;\n    float a = 1.0;\n",
			    i);
		} else {
			put(b,
			    "    float3 lv = u_l%d_pos.xyz - pe;\n"
			    "    float d = length(lv);\n"
			    "    float3 l = lv / max(d, 1e-20);\n"
			    "    float a = d > u_l%d_pos.w ? 0.0 : 1.0 / max(u_l%d_att.x + u_l%d_att.y * d + u_l%d_att.z * d * d, 1e-20);\n",
			    i, i, i, i, i);
			if (t == 2)
				put(b,
				    "    float rho = dot(-l, u_l%d_dir.xyz);\n"
				    "    a *= rho > u_l%d_spot.x ? 1.0 : rho <= u_l%d_spot.y ? 0.0 : pow(saturate((rho - u_l%d_spot.y) / (u_l%d_spot.x - u_l%d_spot.y)), u_l%d_dir.w);\n",
				    i, i, i, i, i, i, i);
		}
		put(b,
		    "    amb += u_l%d_ambient.rgb * a;\n"
		    "    float ndl = max(dot(N, l), 0.0);\n"
		    "    dif += u_l%d_diffuse.rgb * (ndl * a);\n",
		    i, i);
		if (k->specular)
			put(b,
			    "    if (ndl > 0.0) {\n"
			    "      float3 hv = V + l;\n"
			    "      float hl = length(hv);\n"
			    "      float ndh = 0.0;\n"
			    "      if (hl > 1e-20)\n"
			    "        ndh = max(dot(N, hv / hl), 0.0);\n"
			    "      float sp = 0.0;\n"
			    "      if (ndh > 0.0)\n"
			    "        sp = pow(ndh, u_params.x);\n"
			    "      spc += u_l%d_specular.rgb * (sp * a);\n"
			    "    }\n",
			    i);
		put(b, "  }\n");
	}
	put(b,
	    "  float4 lit_d = saturate(float4(ce.rgb + ca.rgb * amb + cd.rgb * dif, cd.a));\n"
	    "  float4 lit_s = saturate(float4(cs.rgb * spc, cs.a));\n");
}

static void emit_ff_vs(struct sb *b, const GfxVsKey *k)
{
	int need_normal = k->lighting;
	const char *dif_in =
		k->el[GFX_R_DIFFUSE].used ? "v5" : "float4(1.0, 1.0, 1.0, 1.0)";
	const char *spe_in = k->el[GFX_R_SPECULAR].used ?
				     "v6" :
				     "float4(0.0, 0.0, 0.0, 0.0)";

	emit_vs_signature(b, k);
	for (int r = 0; r < GFX_NREGS; ++r)
		emit_fetch(b, k, r);
	if (k->rhw) {
		put(b,
		    "  float w = v0.w != 0.0 ? 1.0 / v0.w : 1.0;\n"
		    "  float2 ndc = float2((v0.x - u_vp.x) / u_vp.z * 2.0 - 1.0, 1.0 - (v0.y - u_vp.y) / u_vp.w * 2.0);\n"
		    "  o_pos = float4(ndc * w, v0.z * w, w);\n"
		    "  float3 pe = float3(0.0, 0.0, w);\n");
	} else {
		put(b, "  float4 P = float4(v0.xyz, 1.0);\n"
		       "  o_pos = mul(P, u_wvp);\n"
		       "  float3 pe = mul(P, u_wv).xyz;\n");
	}
	for (int i = 0; i < k->ntex; ++i)
		need_normal |= (k->tci[i] >> 4) == 1 || (k->tci[i] >> 4) == 3;
	if (need_normal && !k->rhw) {
		put(b, "  float3 N = mul(float4(v3.xyz, 0.0), u_wvit).xyz;\n");
		if (k->normalize)
			put(b, "  N = normalize(N);\n");
	} else {
		put(b, "  float3 N = float3(0.0, 0.0, 1.0);\n");
	}

	if (k->lighting && !k->rhw) {
		put(b,
		    "  float4 cd = %s;\n  float4 ca = %s;\n"
		    "  float4 cs = %s;\n  float4 ce = %s;\n",
		    mcs(k, k->src_diffuse, "u_mat_d"),
		    mcs(k, k->src_ambient, "u_mat_a"),
		    mcs(k, k->src_specular, "u_mat_s"),
		    mcs(k, k->src_emissive, "u_mat_e"));
		emit_lighting(b, k);
		put(b, "  o_d = lit_d;\n  o_s = lit_s;\n");
	} else {
		put(b, "  o_d = %s;\n  o_s = %s;\n", dif_in, spe_in);
	}

	put(b, "  float fogf;\n");
	if (k->fog_vertex && !k->rhw) {
		put(b, "  float fd = %s;\n",
		    k->range_fog ? "length(pe)" : "abs(pe.z)");
		emit_fog_factor(b, "fogf", k->fog_vertex, "fd");
	} else {
		put(b, "  fogf = %s.a;\n",
		    k->el[GFX_R_SPECULAR].used ? "v6" :
						 "float4(1.0, 1.0, 1.0, 1.0)");
	}
	put(b, "  o_fz = float2(fogf, pe.z);\n");

	for (int i = 0; i < k->ntex; ++i) {
		int idx = k->tci[i] & 7, gen = k->tci[i] >> 4;
		int count = k->ttf[i] & 7;

		if (k->rhw)
			gen = 0;
		switch (gen) {
		case 1:
			put(b, "  float4 c%d = float4(N, 1.0);\n", i);
			break;
		case 2:
			put(b, "  float4 c%d = float4(pe, 1.0);\n", i);
			break;
		case 3:
			put(b, "  float4 c%d = float4(reflect(%s, N), 1.0);\n",
			    i,
			    k->localviewer ? "normalize(pe)" :
					     "float3(0.0, 0.0, 1.0)");
			break;
		default: {
			int reg = GFX_R_TEXCOORD0 + idx;

			if (!k->el[reg].used) {
				put(b,
				    "  float4 c%d = float4(0.0, 0.0, 0.0, 1.0);\n",
				    i);
			} else if (count) {
				/*
				 * D3D fills the component after the last
				 * given one with 1. A 2D texture matrix
				 * carries its translation that way.
				 */
				int n = elem_components(k->el[reg].type);
				char y[16] = "1.0", z[16] = "1.0";
				char w[16] = "1.0";

				if (n > 1)
					snprintf(y, sizeof(y), "v%d.y", reg);
				if (n > 2)
					snprintf(z, sizeof(z), "v%d.z", reg);
				if (n > 3)
					snprintf(w, sizeof(w), "v%d.w", reg);
				put(b,
				    "  float4 c%d = float4(v%d.x, %s, %s, %s);\n",
				    i, reg, y, z, w);
			} else {
				put(b, "  float4 c%d = v%d;\n", i, reg);
			}
			break;
		}
		}
		if (count && !k->rhw)
			put(b, "  c%d = mul(c%d, u_texm%d);\n", i, i, i);
		put(b, "  o_t%d = c%d;\n", i, i);
	}
	emit_vs_end(b);
}

char *gfx_cg_vs(const GfxVsKey *vk, const uint32_t *vs_tokens)
{
	struct sb b = { 0 };

	(void)vs_tokens;
	if (vk->prog)
		return NULL;
	emit_uniforms(&b, 1, vk->lighting && !vk->rhw ? vk->nlights : 0);
	emit_ff_vs(&b, vk);
	return b.s;
}

/* --- fragment: the texture stage cascade --- */
static void arg_expr(char *out, size_t n, int a)
{
	const char *base;
	char v[64];

	switch (a & 0xF) {
	case 0:
		base = "vin_d";
		break;
	case 2:
		base = "tx";
		break;
	case 3:
		base = "u_tfactor";
		break;
	case 4:
		base = "vin_s";
		break;
	case 5:
		base = "tmp";
		break;
	default:
		base = "cur";
		break;
	}
	if (a & 0x20)
		snprintf(v, sizeof(v), "%s.aaaa", base);
	else
		snprintf(v, sizeof(v), "%s", base);
	if (a & 0x10)
		snprintf(out, n, "(1.0 - %s)", v);
	else
		snprintf(out, n, "%s", v);
}

/* A D3DTEXTUREOP on float4 arguments. The caller keeps .rgb or .a. */
static void op_expr(char *out, size_t n, int op, const char *a1, const char *a2,
		    const char *a0)
{
	switch (op) {
	case 3:
		snprintf(out, n, "%s", a2);
		break;
	case 4:
		snprintf(out, n, "(%s * %s)", a1, a2);
		break;
	case 5:
		snprintf(out, n, "(%s * %s * 2.0)", a1, a2);
		break;
	case 6:
		snprintf(out, n, "(%s * %s * 4.0)", a1, a2);
		break;
	case 7:
		snprintf(out, n, "(%s + %s)", a1, a2);
		break;
	case 8:
		snprintf(out, n, "(%s + %s - 0.5)", a1, a2);
		break;
	case 9:
		snprintf(out, n, "((%s + %s - 0.5) * 2.0)", a1, a2);
		break;
	case 10:
		snprintf(out, n, "(%s - %s)", a1, a2);
		break;
	case 11:
		snprintf(out, n, "(%s + %s - %s * %s)", a1, a2, a1, a2);
		break;
	case 12:
		snprintf(out, n, "lerp(%s, %s, vin_d.a)", a2, a1);
		break;
	case 13:
		snprintf(out, n, "lerp(%s, %s, tx.a)", a2, a1);
		break;
	case 14:
		snprintf(out, n, "lerp(%s, %s, u_tfactor.a)", a2, a1);
		break;
	case 15:
		snprintf(out, n, "(%s + %s * (1.0 - tx.a))", a1, a2);
		break;
	case 16:
		snprintf(out, n, "lerp(%s, %s, cur.a)", a2, a1);
		break;
	case 18:
		snprintf(out, n, "(%s + %s.a * %s)", a1, a1, a2);
		break;
	case 19:
		snprintf(out, n, "(%s * %s + %s.a)", a1, a2, a1);
		break;
	case 20:
		snprintf(out, n, "((1.0 - %s.a) * %s + %s)", a1, a2, a1);
		break;
	case 21:
		snprintf(out, n, "((1.0 - %s) * %s + %s.a)", a1, a2, a1);
		break;
	case 24:
		snprintf(
			out, n,
			"(float4(1.0, 1.0, 1.0, 1.0) * saturate(dot((%s.rgb - 0.5) * 2.0, (%s.rgb - 0.5) * 2.0)))",
			a1, a2);
		break;
	case 25:
		snprintf(out, n, "(%s + %s * %s)", a0, a1, a2);
		break;
	case 26:
		snprintf(out, n, "(%s * %s + (1.0 - %s) * %s)", a0, a1, a0, a2);
		break;
	default: /* SELECTARG1, PREMODULATE, the bump ops */
		snprintf(out, n, "%s", a1);
		break;
	}
}

static void emit_fs_signature(struct sb *b, const GfxFsKey *k, int ntex)
{
	for (int i = 0; i < 8; ++i) {
		int tex = k->prog || i < k->nstages ? k->st[i].tex : 0;

		if (tex == 2)
			put(b, "uniform samplerCUBE tex%d;\n", i);
		else if (tex)
			put(b, "uniform sampler2D tex%d;\n", i);
	}
	put(b, "float4 main(\n  float4 vin_d : COLOR0,\n"
	       "  float4 vin_s : COLOR1,\n");
	for (int i = 0; i < ntex; ++i)
		put(b, "  float4 vin_t%d : TEXCOORD%d,\n", i, i);
	put(b, "  float2 vin_fz : TEXCOORD8) : COLOR\n{\n");
}

static void emit_fs_tail(struct sb *b, const GfxFsKey *k, const char *col)
{
	static const char *const cmp[] = { "",	"",   "<",  "==", "<=",
					   ">", "!=", ">=", "" };

	if (k->alpha_func == 1)
		put(b, "  discard;\n");
	else if (k->alpha_func > 1 && k->alpha_func < 8)
		put(b,
		    "  if (!(round(saturate(%s.a) * 255.0) %s u_params.y))\n"
		    "    discard;\n",
		    col, cmp[k->alpha_func]);
	if (k->fog) {
		if (k->fog == 4) {
			put(b, "  float f = saturate(vin_fz.x);\n");
		} else {
			put(b, "  float f;\n  float fd = abs(vin_fz.y);\n");
			emit_fog_factor(b, "f", k->fog, "fd");
		}
		put(b, "  %s.rgb = lerp(u_fogcolor.rgb, %s.rgb, f);\n", col,
		    col);
	}
	put(b, "  return %s;\n}\n", col);
}

static void emit_ff_fs(struct sb *b, const GfxFsKey *k, int ntex)
{
	emit_fs_signature(b, k, ntex);
	put(b, "  float4 cur = vin_d;\n"
	       "  float4 tmp = float4(0.0, 0.0, 0.0, 0.0);\n"
	       "  float4 tx = float4(1.0, 1.0, 1.0, 1.0);\n");
	for (int i = 0; i < k->nstages; ++i) {
		const GfxStage *s = &k->st[i];
		char a1[64], a2[64], a0[64], ce[512], ae[512];
		const char *dst = s->result == 5 ? "tmp" : "cur";
		char t[32];

		if (i < ntex)
			snprintf(t, sizeof(t), "vin_t%d", i);
		else
			snprintf(t, sizeof(t), "float4(0.0, 0.0, 0.0, 1.0)");
		if (s->tex == 1 || s->tex == 3 || s->tex == 4) {
			if (s->projected) {
				const char *w = s->ncoord == 3 ? "z" :
						s->ncoord == 4 ? "w" :
								 "y";

				put(b, "  tx = tex2D(tex%d, %s.xy / %s.%s);\n",
				    i, t, t, w);
			} else {
				put(b, "  tx = tex2D(tex%d, %s.xy);\n", i, t);
			}
		} else if (s->tex == 2) {
			put(b, "  tx = texCUBE(tex%d, %s.xyz);\n", i, t);
		} else {
			put(b, "  tx = float4(1.0, 1.0, 1.0, 1.0);\n");
		}
		arg_expr(a1, sizeof(a1), s->ca1);
		arg_expr(a2, sizeof(a2), s->ca2);
		arg_expr(a0, sizeof(a0), s->ca0);
		op_expr(ce, sizeof(ce), s->cop, a1, a2, a0);
		/* DOTPRODUCT3 goes to every channel, alpha too. */
		if (s->cop == 24) {
			put(b, "  %s = saturate(%s);\n", dst, ce);
			continue;
		}
		if (s->aop > 1) {
			arg_expr(a1, sizeof(a1), s->aa1);
			arg_expr(a2, sizeof(a2), s->aa2);
			arg_expr(a0, sizeof(a0), s->aa0);
			op_expr(ae, sizeof(ae), s->aop, a1, a2, a0);
			put(b,
			    "  {\n    float3 c = saturate(%s.rgb);\n"
			    "    float a = saturate(%s.a);\n"
			    "    %s = float4(c, a);\n  }\n",
			    ce, ae, dst);
		} else {
			/* Alpha is off: it carries on unchanged. */
			put(b,
			    "  {\n    float3 c = saturate(%s.rgb);\n"
			    "    %s = float4(c, %s.a);\n  }\n",
			    ce, dst, i ? "cur" : "vin_d");
		}
	}
	if (k->specular_add)
		put(b, "  cur.rgb = saturate(cur.rgb + vin_s.rgb);\n");
	emit_fs_tail(b, k, "cur");
}

char *gfx_cg_fs(const GfxFsKey *fk, int ntex, const uint32_t *ps_tokens)
{
	struct sb b = { 0 };

	(void)ps_tokens;
	if (fk->prog)
		return NULL;
	emit_uniforms(&b, 0, 0);
	emit_ff_fs(&b, fk, ntex);
	return b.s;
}
