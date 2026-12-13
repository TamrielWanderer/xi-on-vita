/*
 * The PS Vita's character uniforms (runtime/portable/gfx/gfx_gxm_chars.h),
 * without a console.
 *
 * It skins and lights random vertices two ways and compares them:
 * - reference(): from GfxCharState and the palette, as the Switch's
 *   dk_shaders/chars.glsl does;
 * - program(): from the packed array, step by step as GXM_CHARS_VS reads
 *   it.
 *
 * It proves the packing and the program's arithmetic. It does not compile
 * the Cg text: only the console can.
 *
 * usage: python3 tools/build_posix.py gxmcharstest
 *        Exit status 0 when every check passes.
 */
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../../runtime/portable/gfx/gfx_gxm_chars.h"

struct out {
	float pos[4], col[4], fog;
};

static uint64_t rng = 0x9e3779b97f4a7c15ull;

static uint32_t rand32(void)
{
	rng ^= rng << 13;
	rng ^= rng >> 7;
	rng ^= rng << 17;
	return (uint32_t)(rng >> 16);
}

/* -1 to 1 */
static float randf(void)
{
	return (float)(rand32() & 0xffff) / 32767.5f - 1.0f;
}

static float sat(float x)
{
	return x < 0.0f ? 0.0f : x > 1.0f ? 1.0f : x;
}

static float dot3(const float *a, const float *b)
{
	return a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
}

static float dot4(const float *a, const float *b)
{
	return dot3(a, b) + a[3] * b[3];
}

static float step(float edge, float x)
{
	return x >= edge ? 1.0f : 0.0f;
}

static float lerp(float a, float b, float t)
{
	return a + t * (b - a);
}

/* D3D's v * M for a row vector. */
static void mul(float out[4], const float v[4], const float *m)
{
	for (int i = 0; i < 4; ++i)
		out[i] = v[0] * m[i] + v[1] * m[4 + i] + v[2] * m[8 + i] +
			 v[3] * m[12 + i];
}

static void reference(struct out *o, const GfxCharVertex *v,
		      const GfxCharState *s, const float *palette,
		      const float pixel[2], int mirrored)
{
	static const float sign[4][3] = {
		{ 1, 1, 1 }, { -1, 1, 1 }, { 1, -1, 1 }, { 1, 1, -1 }
	};
	uint32_t ba = v->bones & 0xff, bb = (v->bones >> 8) & 0xff;
	float va[4], vb[4], na[4] = { 0 }, nb[4] = { 0 };
	float pa[4], pb[4], qa[4], qb[4], p[4], n[4], wp[4], wn[4], len;
	float amb[3], dif[3] = { 0 };

	memcpy(va, v->a, sizeof(va));
	memcpy(vb, v->b, sizeof(vb));
	memcpy(na, v->na, 12);
	memcpy(nb, v->nb, 12);
	if (mirrored) {
		const float *sa = sign[v->mirror & 3];
		const float *sb = sign[(v->mirror >> 2) & 3];

		ba = (v->bones >> 16) & 0xff;
		bb = v->bones >> 24;
		for (int c = 0; c < 3; ++c) {
			va[c] *= sa[c];
			na[c] *= sa[c];
			vb[c] *= sb[c];
			nb[c] *= sb[c];
		}
	}
	mul(pa, va, palette + 16 * (ba & 127));
	mul(pb, vb, palette + 16 * (bb & 127));
	mul(qa, na, palette + 16 * (ba & 127));
	mul(qb, nb, palette + 16 * (bb & 127));
	for (int c = 0; c < 3; ++c) {
		p[c] = pa[c] + pb[c];
		n[c] = qa[c] + qb[c];
	}
	p[3] = 1.0f;
	n[3] = 0.0f;
	mul(wp, p, s->world);
	mul(wn, n, s->world);
	len = sqrtf(dot3(wn, wn));
	for (int c = 0; c < 3; ++c)
		wn[c] /= len;
	mul(o->pos, p, s->wvp);
	o->fog = s->fog[2] > 0.0f ? sat((s->fog[1] - o->pos[3]) /
					fmaxf(s->fog[1] - s->fog[0], 1e-6f)) :
				    1.0f;
	o->pos[0] += o->pos[3] * pixel[0];
	o->pos[1] -= o->pos[3] * pixel[1];
	/* D3D's depth (0 to w) as GXM's (-w to w). */
	o->pos[2] = 2.0f * o->pos[2] - o->pos[3];
	memcpy(amb, s->ambient, sizeof(amb));
	for (int k = 0; k < 4; ++k) {
		const GfxCharLight *l = &s->light[k];
		float at = 1.0f, dir[3], ndl;

		if (l->dir[3] == 0.0f)
			continue;
		memcpy(dir, l->dir, sizeof(dir));
		if (l->dir[3] > 1.5f) {
			float d[3], dist;

			for (int c = 0; c < 3; ++c)
				d[c] = l->pos[c] - wp[c];
			dist = sqrtf(dot3(d, d));
			if (dist > l->pos[3])
				continue;
			for (int c = 0; c < 3; ++c)
				dir[c] = d[c] / fmaxf(dist, 1e-6f);
			at = 1.0f / fmaxf(l->att[0] + l->att[1] * dist +
						  l->att[2] * dist * dist,
					  1e-6f);
		}
		ndl = fmaxf(dot3(wn, dir), 0.0f);
		for (int c = 0; c < 3; ++c) {
			amb[c] += l->ambient[c] * at;
			dif[c] += l->diffuse[c] * at * ndl;
		}
	}
	for (int c = 0; c < 3; ++c)
		o->col[c] =
			sat(s->mat_ambient[c] * amb[c] +
			    s->mat_diffuse[c] * dif[c] + s->mat_emissive[c]);
	o->col[3] = s->mat_diffuse[3];
}

/* The first float4 of a bone, as GXM_CHARS_VS finds it. */
static int bone_row(float bone)
{
	float f =
		3.0f * floorf(fminf(fmaxf(bone, 0.0f), 127.0f) + 0.5f) + 33.0f;

	/* Whole, so a cast that rounds gives the same row. */
	return (int)lroundf(f) == (int)f ? (int)f : -1;
}

/* GXM_CHARS_VS, a line at a time. u is u_c as floats. */
static void program(struct out *o, const GfxCharVertex *v, const float *u)
{
	const uint8_t *bytes = (const uint8_t *)&v->bones;
	float a_bone[4] = { bytes[0], bytes[1], bytes[2], bytes[3] };
	float a_mir = (float)*(const uint8_t *)&v->mirror;
	float mirrored = u[4 * 7 + 2];
	float bi[2] = { lerp(a_bone[0], a_bone[2], mirrored),
			lerp(a_bone[1], a_bone[3], mirrored) };
	float mb = floorf(a_mir * 0.25f + 0.01f), ma = a_mir - 4.0f * mb;
	float va[4], vb[4], na[3], nb[3], p[4], n[3], wp[3], wn[3], len;
	float pos[4], fog, amb[3], dif[3] = { 0 };
	const float *a, *b;

	for (int c = 0; c < 3; ++c) {
		float axis = (float)(c + 1);
		float sa =
			1.0f - 2.0f * mirrored * step(fabsf(axis - ma), 0.25f);
		float sb =
			1.0f - 2.0f * mirrored * step(fabsf(axis - mb), 0.25f);

		va[c] = v->a[c] * sa;
		vb[c] = v->b[c] * sb;
		na[c] = v->na[c] * sa;
		nb[c] = v->nb[c] * sb;
	}
	va[3] = v->a[3];
	vb[3] = v->b[3];
	a = u + 4 * bone_row(bi[0]);
	b = u + 4 * bone_row(bi[1]);
	for (int c = 0; c < 3; ++c) {
		p[c] = dot4(va, a + 4 * c) + dot4(vb, b + 4 * c);
		n[c] = dot3(na, a + 4 * c) + dot3(nb, b + 4 * c);
	}
	p[3] = 1.0f;
	for (int c = 0; c < 3; ++c) {
		wp[c] = dot4(p, u + 4 * (4 + c));
		wn[c] = dot3(n, u + 4 * (4 + c));
	}
	len = sqrtf(dot3(wn, wn));
	for (int c = 0; c < 3; ++c)
		wn[c] /= len;
	for (int c = 0; c < 4; ++c)
		pos[c] = dot4(p, u + 4 * c);
	fog = sat((u[4 * 8] - pos[3]) * u[4 * 8 + 1]);
	o->fog = lerp(1.0f, fog, u[4 * 8 + 2]);
	pos[0] += pos[3] * u[4 * 7];
	pos[1] -= pos[3] * u[4 * 7 + 1];
	pos[2] = 2.0f * pos[2] - pos[3];
	memcpy(o->pos, pos, sizeof(pos));
	memcpy(amb, u + 4 * 9, sizeof(amb));
	for (int k = 0; k < 4; ++k) {
		const float *lp = u + 4 * (13 + 5 * k), *ld = lp + 4;
		const float *la = lp + 16;
		float lv[3], dist, pt, l[3], at;

		for (int c = 0; c < 3; ++c)
			lv[c] = lp[c] - wp[c];
		dist = sqrtf(dot3(lv, lv));
		pt = step(1.5f, ld[3]);
		for (int c = 0; c < 3; ++c)
			l[c] = lerp(ld[c], lv[c] / fmaxf(dist, 1e-6f), pt);
		at = step(dist, lp[3]) /
		     fmaxf(la[0] + la[1] * dist + la[2] * dist * dist, 1e-6f);
		at = step(0.5f, ld[3]) * lerp(1.0f, at, pt);
		for (int c = 0; c < 3; ++c) {
			amb[c] += lp[12 + c] * at;
			dif[c] += lp[8 + c] * (at * fmaxf(dot3(wn, l), 0.0f));
		}
	}
	for (int c = 0; c < 3; ++c)
		o->col[c] = sat(u[4 * 11 + c] * amb[c] +
				u[4 * 10 + c] * dif[c] + u[4 * 12 + c]);
	o->col[3] = u[4 * 10 + 3];
}

static void random_matrix(float *m, float scale)
{
	for (int i = 0; i < 16; ++i)
		m[i] = randf() * scale;
	m[3] = m[7] = m[11] = 0.0f;
	m[15] = 1.0f;
}

static void random_state(GfxCharState *s)
{
	memset(s, 0, sizeof(*s));
	random_matrix(s->world, 1.0f);
	for (int i = 0; i < 16; ++i)
		s->wvp[i] = randf() * 2.0f;
	for (int k = 0; k < 4; ++k) {
		GfxCharLight *l = &s->light[k];
		uint32_t kind = rand32() % 3;

		for (int c = 0; c < 3; ++c) {
			l->diffuse[c] = 0.5f + 0.5f * randf();
			l->ambient[c] = 0.1f + 0.1f * randf();
			l->dir[c] = randf();
			l->pos[c] = randf() * 4.0f;
			l->att[c] = 0.3f + 0.25f * randf();
		}
		l->pos[3] = 3.0f + 3.0f * randf();
		l->dir[3] = (float)kind;
	}
	for (int c = 0; c < 4; ++c) {
		s->ambient[c] = 0.2f + 0.2f * randf();
		s->mat_diffuse[c] = 0.5f + 0.5f * randf();
		s->mat_ambient[c] = 0.5f + 0.5f * randf();
		s->mat_emissive[c] = 0.1f + 0.1f * randf();
	}
	s->fog[0] = 1.0f + randf();
	s->fog[1] = s->fog[0] + 3.0f + randf();
	s->fog[2] = (float)(rand32() & 1);
}

static void random_vertex(GfxCharVertex *v, uint32_t nbones)
{
	float w = 0.5f + 0.5f * randf();

	for (int c = 0; c < 3; ++c) {
		v->a[c] = randf() * w;
		v->b[c] = randf() * (1.0f - w);
		v->na[c] = randf() * w;
		v->nb[c] = randf() * (1.0f - w);
	}
	v->a[3] = w;
	v->b[3] = 1.0f - w;
	v->na[3] = v->nb[3] = 0.0f;
	v->bones = rand32() % nbones | (rand32() % nbones) << 8 |
		   (rand32() % nbones) << 16 | (rand32() % nbones) << 24;
	v->mirror = rand32() & 15;
}

static int near(float a, float b)
{
	return fabsf(a - b) <= 1e-4f * (1.0f + fabsf(a) + fabsf(b));
}

int main(void)
{
	static float palette[GXM_CH_BONES * 16], u[GXM_CH_FLOATS];
	unsigned int checks = 0, errors = 0;

	for (int round = 0; round < 200; ++round) {
		uint32_t nbones = 1 + rand32() % GXM_CH_BONES;
		float pixel[2] = { 1.0f / 960.0f, 1.0f / 544.0f };
		GfxCharState s;

		for (uint32_t b = 0; b < nbones; ++b)
			random_matrix(palette + 16 * b, 1.5f);
		random_state(&s);
		gxm_ch_bones(u, palette, nbones);
		for (int i = 0; i < 100; ++i) {
			int mirrored = (int)(rand32() & 1);
			GfxCharVertex v;
			struct out want, got;
			int ok = 1;

			random_vertex(&v, nbones);
			gxm_ch_head(u, &s, pixel, mirrored);
			reference(&want, &v, &s, palette, pixel, mirrored);
			program(&got, &v, u);
			for (int c = 0; c < 4; ++c)
				ok &= near(want.pos[c], got.pos[c]) &&
				      near(want.col[c], got.col[c]);
			ok &= near(want.fog, got.fog);
			checks++;
			if (!ok && errors++ < 10)
				printf("FAIL round %d vertex %d: pos %g %g %g %g, want %g %g %g %g; fog %g, want %g\n",
				       round, i, got.pos[0], got.pos[1],
				       got.pos[2], got.pos[3], want.pos[0],
				       want.pos[1], want.pos[2], want.pos[3],
				       got.fog, want.fog);
		}
	}
	printf("gxm_chars_test: %u checks, %u errors\n", checks, errors);
	return errors ? 1 : 0;
}
