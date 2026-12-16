/*
 * The graphics back end on GXM, the PS Vita's own graphics library. It
 * implements gfx.h with shaders from gfx_cg.c, compiled on the console by
 * its Cg compiler (libshacccg.suprx) and kept on the memory card.
 *
 * Threads: every call comes from the render queue's thread (GFXQ_OWNED,
 * gfx_queue.c), which also brings the device up.
 *
 * How GXM differs from the other devices:
 *  - It is a tile-based deferred renderer. Draws go into a scene on one
 *    color and one depth surface. Changing targets ends the scene. A scene
 *    starts when the first draw or clear needs it.
 *  - A depth surface keeps its contents between scenes only when asked
 *    (force load and store). A whole clear that opens a scene sets the
 *    surface's background value instead, which costs nothing.
 *  - The GPU reads what a scene points at after the calls return, up to
 *    two frames later. Per-draw vertices and indices go into one of two
 *    rings that swap each frame. Freed memory is kept for three frames.
 *  - Vertex attributes are part of a vertex program, so there is one per
 *    shader and vertex layout. Blending is part of a fragment program, so
 *    there is one per shader pair and blend state.
 *  - Compressed textures and cube maps are stored in Morton order.
 *  - Every draw is indexed. Draws without indices get a run of them.
 *
 * Not done yet: vs.1.x and ps.1.x shaders, scene effects, the scene
 * renderer's zone and its characters' environment maps, mipmaps of
 * textures that are not a power of two, border colors, render targets on
 * cube faces or mip levels, copies between compressed textures, a
 * per-pixel scissor.
 */
#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include <psp2/common_dialog.h>
#include <psp2/display.h>
#include <psp2/gxm.h>
#include <psp2/ime_dialog.h>
#include <psp2/io/fcntl.h>
#include <psp2/io/stat.h>
#include <psp2/kernel/modulemgr.h>
#include <psp2/kernel/sysmem.h>
#include <psp2/shacccg.h>

#include "../gfx.h"
#include "../plat.h"
#include "gfx_cg.h"
#include "gfx_gxm_chars.h"
#include "plat_vita.h"
#include "runtime.h"

#define DISPLAY_W 960u
#define DISPLAY_H 544u
#define DISPLAY_STRIDE 1024u
#define CACHE_DIR "ux0:data/xi-on-anything/cgcache"

#define MB (1024u * 1024u)
#define ALIGN_UP(x, a) (((x) + ((a) - 1)) & ~((uint32_t)(a) - 1))
#define FOURCC(a, b, c, d)                                          \
	((uint32_t)(a) | (uint32_t)(b) << 8 | (uint32_t)(c) << 16 | \
	 (uint32_t)(d) << 24)

#define LOG(...)                                       \
	do {                                           \
		fprintf(stderr, "[gxm] " __VA_ARGS__); \
		fflush(stderr);                        \
	} while (0)

/* The first n times it is reached: where a first run got to. */
#define EARLY(n, ...)                     \
	do {                              \
		static int early_count;   \
		if (early_count < (n)) {  \
			early_count++;    \
			LOG(__VA_ARGS__); \
		}                         \
	} while (0)

/* --- what gfx.h declares for every back end (as gfx_null.c) --- */
int gfx_profiling;
int gfx_tracing;
uint32_t gfx_present_tag;
uint64_t gfx_present_at_ns;
int gfx_present_holds;
int gfx_shadow_multi;
int gfx_dump_every;
uint64_t gfx_dump_written, gfx_dump_dropped;
void (*gfx_dump_flush)(int ms);
struct gfx_shown gfx_shown[GFX_SHOWN_RING];
uint32_t gfx_shown_made;
struct gfx_trace gfx_trace;

struct prof {
	uint64_t frames, draws, bytes, front_ns, present_ns, since_ns;
	uint64_t draw_ns, scenes, programs;
	uint64_t finishes, finish_ns, scene_ns;
	/* Scenes by target size, and the draws in them. */
	struct {
		uint16_t w, h;
		uint32_t scenes, draws;
	} by[6];
	int cur;
	/* gfx_chars_draw: items in, draws out, uniform sets and their bytes. */
	uint64_t ch_items, ch_draws, ch_sets, ch_bytes, ch_ns;
};
static struct prof g_prof;
static int g_stats; /* FFXI_GXM_STATS or FFXI_PROFILE: the frame log */
static uint32_t g_failures;
static uint32_t g_frame;

uint64_t gfx_now_ns(void)
{
	return rt_monotonic_ns();
}

void gfx_prof_front(uint64_t ns)
{
	g_prof.front_ns += ns;
}

void gfx_prof_skip(int reason)
{
	(void)reason;
}

void gfx_prof_shim(uint64_t ns)
{
	(void)ns;
}

/* Every two seconds, from Present: the average frame. */
static void prof_frame(uint64_t present_start)
{
	uint64_t now = gfx_now_ns();
	double f, ms;

	g_prof.present_ns += now - present_start;
	g_prof.frames++;
	if (!g_prof.since_ns)
		g_prof.since_ns = now;
	if (now - g_prof.since_ns < 2000000000ull)
		return;
	f = (double)g_prof.frames;
	ms = 1e-6 / f;
	LOG("%.1f fps: frame %.2f ms, draws %.2f ms, present %.2f ms | %.0f draws, %.1f scenes, %.0f KB up, %u new programs\n",
	    f / ((double)(now - g_prof.since_ns) * 1e-9),
	    (double)(now - g_prof.since_ns) * ms, (double)g_prof.draw_ns * ms,
	    (double)g_prof.present_ns * ms, (double)g_prof.draws / f,
	    (double)g_prof.scenes / f, (double)g_prof.bytes / f / 1024.0,
	    (unsigned int)g_prof.programs);
	{
		char line[256];
		int o = 0;

		for (int i = 0; i < 6 && g_prof.by[i].scenes; ++i)
			o += snprintf(line + o, sizeof(line) - (size_t)o,
				      " %ux%u %.1f scenes %.0f draws;",
				      g_prof.by[i].w, g_prof.by[i].h,
				      (double)g_prof.by[i].scenes / f,
				      (double)g_prof.by[i].draws / f);
		LOG("  per frame:%s scene begin and end %.2f ms, %.1f waits for the GPU %.2f ms\n",
		    o ? line : " no scenes;", (double)g_prof.scene_ns * ms,
		    (double)g_prof.finishes / f, (double)g_prof.finish_ns * ms);
	}
	if (g_prof.ch_items)
		LOG("  characters per frame: %.0f items, %.0f draws, %.0f uniform sets of %.0f KB, %.2f ms\n",
		    (double)g_prof.ch_items / f, (double)g_prof.ch_draws / f,
		    (double)g_prof.ch_sets / f,
		    (double)g_prof.ch_bytes / f / 1024.0,
		    (double)g_prof.ch_ns * ms);
	memset(&g_prof, 0, sizeof(g_prof));
	g_prof.since_ns = now;
}

static void prof_scene(uint32_t w, uint32_t h)
{
	int i;

	for (i = 0; i < 5; ++i)
		if (!g_prof.by[i].scenes ||
		    (g_prof.by[i].w == w && g_prof.by[i].h == h))
			break;
	g_prof.by[i].w = (uint16_t)w, g_prof.by[i].h = (uint16_t)h;
	g_prof.by[i].scenes++;
	g_prof.cur = i;
}

static SceGxmContext *g_ctx;

/* Waits for the GPU to finish everything sent so far. */
static void gpu_finish(void)
{
	uint64_t t0 = gfx_now_ns();

	sceGxmFinish(g_ctx);
	g_prof.finishes++;
	g_prof.finish_ns += gfx_now_ns() - t0;
}

/* --- GPU memory --- */
/*
 * Memory the GPU can read comes from the kernel in blocks of at least 256
 * KB, so textures and buffers are cut from pools. A pool is a list of
 * segments in address order. Everything is aligned to 64 bytes.
 */
#define POOL_CHUNK (8u * MB)
#define MAX_POOLS 64

struct seg {
	uint32_t off, size;
	int used;
	struct seg *next;
};

struct pool {
	uint8_t *base;
	uint32_t size;
	SceUID uid;
	struct seg *segs;
};

static struct pool g_pools[MAX_POOLS];
static int g_npools;
static uint32_t g_pool_bytes, g_pool_used;

static struct pool *pool_add(uint32_t size)
{
	struct pool *p;
	void *base = NULL;
	SceUID uid;
	uint32_t n = ALIGN_UP(size, 256u * 1024u);

	if (g_npools == MAX_POOLS)
		return NULL;
	uid = sceKernelAllocMemBlock(
		"xi_gpu", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW, n, NULL);
	if (uid < 0) {
		LOG("video memory is full at %u MB, using main memory\n",
		    (unsigned int)(g_pool_bytes / MB));
		uid = sceKernelAllocMemBlock(
			"xi_gpu", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW, n, NULL);
	}
	if (uid < 0 || sceKernelGetMemBlockBase(uid, &base) < 0 || !base) {
		LOG("no memory for a %u KB pool (0x%x)\n",
		    (unsigned int)(n / 1024), (unsigned int)uid);
		if (uid >= 0)
			sceKernelFreeMemBlock(uid);
		return NULL;
	}
	if (sceGxmMapMemory(base, n, SCE_GXM_MEMORY_ATTRIB_RW) < 0) {
		LOG("sceGxmMapMemory failed for a pool\n");
		sceKernelFreeMemBlock(uid);
		return NULL;
	}
	p = &g_pools[g_npools++];
	p->base = base;
	p->size = n;
	p->uid = uid;
	p->segs = calloc(1, sizeof(*p->segs));
	if (!p->segs)
		abort();
	p->segs->size = n;
	g_pool_bytes += n;
	return p;
}

static void *pool_take(struct pool *p, uint32_t size)
{
	for (struct seg *s = p->segs; s; s = s->next) {
		if (s->used || s->size < size)
			continue;
		if (s->size > size) {
			struct seg *rest = calloc(1, sizeof(*rest));

			if (!rest)
				abort();
			rest->off = s->off + size;
			rest->size = s->size - size;
			rest->next = s->next;
			s->next = rest;
			s->size = size;
		}
		s->used = 1;
		g_pool_used += size;
		return p->base + s->off;
	}
	return NULL;
}

static void *gmem_alloc(uint32_t size)
{
	struct pool *p;
	void *m;

	size = ALIGN_UP(size ? size : 1, 64);
	for (int i = 0; i < g_npools; ++i) {
		m = pool_take(&g_pools[i], size);
		if (m)
			return m;
	}
	p = pool_add(size > POOL_CHUNK ? size : POOL_CHUNK);
	return p ? pool_take(p, size) : NULL;
}

static void gmem_free(void *m)
{
	uint8_t *b = m;

	for (int i = 0; i < g_npools; ++i) {
		struct pool *p = &g_pools[i];
		struct seg *prev = NULL;

		if (b < p->base || b >= p->base + p->size)
			continue;
		for (struct seg *s = p->segs; s; prev = s, s = s->next) {
			if (p->base + s->off != b)
				continue;
			s->used = 0;
			g_pool_used -= s->size;
			if (s->next && !s->next->used) {
				struct seg *n = s->next;

				s->size += n->size;
				s->next = n->next;
				free(n);
			}
			if (prev && !prev->used) {
				prev->size += s->size;
				prev->next = s->next;
				free(s);
			}
			return;
		}
	}
}

/* Memory the GPU may still read: freed three frames on. */
struct trash {
	void *mem;
	uint32_t frame;
};
static struct trash *g_trash;
static uint32_t g_ntrash, g_trash_cap;

static void gmem_free_later(void *m)
{
	if (!m)
		return;
	if (g_ntrash == g_trash_cap) {
		g_trash_cap = g_trash_cap ? g_trash_cap * 2 : 256;
		g_trash = realloc(g_trash, g_trash_cap * sizeof(*g_trash));
		if (!g_trash)
			abort();
	}
	g_trash[g_ntrash].mem = m;
	g_trash[g_ntrash++].frame = g_frame;
}

static void trash_collect(void)
{
	uint32_t n = 0;

	for (uint32_t i = 0; i < g_ntrash; ++i) {
		if (g_frame - g_trash[i].frame >= 3)
			gmem_free(g_trash[i].mem);
		else
			g_trash[n++] = g_trash[i];
	}
	g_ntrash = n;
}

/* The frame's vertices and indices. */
#define RING_SIZE (4u * MB)
static uint8_t *g_ring[2];
static uint32_t g_ring_at;

static void *ring_alloc(uint32_t n)
{
	void *m;

	n = ALIGN_UP(n, 16);
	g_prof.bytes += n;
	if (g_ring_at + n <= RING_SIZE) {
		m = g_ring[g_frame & 1] + g_ring_at;
		g_ring_at += n;
		return m;
	}
	m = gmem_alloc(n);
	gmem_free_later(m);
	return m;
}

/* --- a map from bytes to an object --- */
struct map_ent {
	struct map_ent *next;
	uint32_t hash, klen;
	void *obj;
	uint8_t key[];
};

struct map {
	struct map_ent *bucket[1024];
};

static uint64_t hash64(const void *data, size_t n)
{
	const uint8_t *p = data;
	uint64_t h = 0xcbf29ce484222325ull;

	for (size_t i = 0; i < n; ++i)
		h = (h ^ p[i]) * 0x100000001b3ull;
	return h;
}

static struct map_ent *map_find(struct map *m, const void *key, size_t klen)
{
	uint32_t h = (uint32_t)hash64(key, klen);
	struct map_ent *e = m->bucket[h & 1023];

	for (; e; e = e->next)
		if (e->hash == h && e->klen == klen &&
		    !memcmp(e->key, key, klen))
			return e;
	return NULL;
}

static void map_put(struct map *m, const void *key, size_t klen, void *obj)
{
	uint32_t h = (uint32_t)hash64(key, klen);
	struct map_ent *e = malloc(sizeof(*e) + klen);

	if (!e)
		abort();
	e->hash = h;
	e->klen = (uint32_t)klen;
	e->obj = obj;
	memcpy(e->key, key, klen);
	e->next = m->bucket[h & 1023];
	m->bucket[h & 1023] = e;
}

/* --- the device --- */
struct display_data {
	void *addr;
};

static SceGxmContext *g_ctx;
static SceGxmShaderPatcher *g_patcher;
static SceGxmRenderTarget *g_disp_rt;
static SceGxmColorSurface g_disp_surf[2];
static SceGxmSyncObject *g_disp_sync[2];
static void *g_disp_mem[2];
static int g_front, g_back = 1;
static SceGxmDepthStencilSurface g_no_ds;
static int g_vsync = 1;
static int g_ready;

struct GfxBuf {
	uint8_t *mem;
	uint32_t size;
	uint32_t used_frame; /* the last frame a draw read it, + 1 */
};

struct GfxTex {
	int type, use;
	uint32_t fmt, w, h, levels;
	uint32_t pw, ph; /* the layout's size: powers of two when swizzled */
	SceGxmTextureFormat gfmt;
	uint32_t esize; /* bytes in an element: a pixel, or a DXT block */
	int dxt, swizzled, pow2, x8, has_stencil;
	uint8_t *mem;
	uint32_t face_size;
	uint32_t off[16]; /* each level's start in a face */
	SceGxmTexture tex;
	/* GFX_USE_RT */
	SceGxmColorSurface surf;
	SceGxmRenderTarget *rt;
	/* GFX_USE_DEPTH */
	SceGxmDepthStencilSurface ds;
	uint8_t *stencil_mem;
	int bg_pending;
	float bg_z;
	uint32_t bg_stencil;
	uint32_t drawn_frame; /* the last frame it was a target, + 1 */
};

static GfxTex *g_color, *g_depth;
static int g_scene; /* between BeginScene and EndScene */
static GfxTex *g_scene_ds; /* the open scene's depth surface, or NULL */
static GfxTex *g_white;

static void display_callback(const void *data)
{
	const struct display_data *d = data;
	SceDisplayFrameBuf fb;

	memset(&fb, 0, sizeof(fb));
	fb.size = sizeof(fb);
	fb.base = d->addr;
	fb.pitch = DISPLAY_STRIDE;
	fb.pixelformat = SCE_DISPLAY_PIXELFORMAT_A8B8G8R8;
	fb.width = DISPLAY_W;
	fb.height = DISPLAY_H;
	sceDisplaySetFrameBuf(&fb, SCE_DISPLAY_SETBUF_NEXTFRAME);
	if (g_vsync)
		sceDisplayWaitVblankStart();
}

/* Memory of the kernel's own, mapped for the GPU's fixed buffers. */
static void *block_alloc(const char *name, SceKernelMemBlockType type,
			 uint32_t size)
{
	void *base = NULL;
	SceUID uid;

	size = ALIGN_UP(size, type == SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW ?
				      256u * 1024u :
				      4096u);
	uid = sceKernelAllocMemBlock(name, type, size, NULL);
	if (uid < 0 || sceKernelGetMemBlockBase(uid, &base) < 0)
		return NULL;
	return base;
}

static void *patcher_alloc(void *user, SceSize size)
{
	(void)user;
	return malloc(size);
}

static void patcher_free(void *user, void *mem)
{
	(void)user;
	free(mem);
}

/* One render target object per size; they are never many. */
struct rt_ent {
	uint32_t w, h;
	SceGxmRenderTarget *rt;
};
static struct rt_ent g_rts[32];
static int g_nrts;

static SceGxmRenderTarget *rt_for(uint32_t w, uint32_t h)
{
	SceGxmRenderTargetParams p;
	SceGxmRenderTarget *rt = NULL;
	int err;

	for (int i = 0; i < g_nrts; ++i)
		if (g_rts[i].w == w && g_rts[i].h == h)
			return g_rts[i].rt;
	if (g_nrts == 32) {
		LOG("too many render target sizes (%ux%u)\n", (unsigned int)w,
		    (unsigned int)h);
		return NULL;
	}
	memset(&p, 0, sizeof(p));
	p.width = (uint16_t)w;
	p.height = (uint16_t)h;
	p.scenesPerFrame = w * h >= DISPLAY_W * DISPLAY_H / 4 ? 8 : 2;
	p.multisampleMode = SCE_GXM_MULTISAMPLE_NONE;
	p.driverMemBlock = -1;
	err = sceGxmCreateRenderTarget(&p, &rt);
	if (err < 0) {
		LOG("sceGxmCreateRenderTarget %ux%u: 0x%x\n", (unsigned int)w,
		    (unsigned int)h, (unsigned int)err);
		g_failures++;
		return NULL;
	}
	g_rts[g_nrts].w = w;
	g_rts[g_nrts].h = h;
	g_rts[g_nrts++].rt = rt;
	return rt;
}

/* --- the shader compiler --- */
static int g_cg_state; /* 0 not loaded, 1 ready, -1 missing */
static SceShaccCgSourceFile g_cg_input;

static void *cg_malloc(unsigned int n)
{
	return malloc(n);
}

static void cg_free(void *p)
{
	free(p);
}

static SceShaccCgSourceFile *cg_open(const char *name,
				     const SceShaccCgSourceLocation *from,
				     const SceShaccCgCompileOptions *opt,
				     const char **error)
{
	(void)name, (void)from, (void)opt, (void)error;
	return &g_cg_input;
}

static int cg_load(void)
{
	static const char *const path[] = { "ur0:data/libshacccg.suprx",
					    "ux0:data/libshacccg.suprx" };
	SceUID id = -1;

	if (g_cg_state)
		return g_cg_state > 0;
	for (int i = 0; i < 2 && id < 0; ++i)
		id = sceKernelLoadStartModule(path[i], 0, NULL, 0, NULL, NULL);
	if (id < 0) {
		LOG("the shader compiler did not load (0x%x): put libshacccg.suprx in ur0:data\n",
		    (unsigned int)id);
		g_cg_state = -1;
		return 0;
	}
	sceShaccCgSetDefaultAllocator(cg_malloc, cg_free);
	g_cg_state = 1;
	LOG("shader compiler loaded\n");
	return 1;
}

static void *file_read(const char *path, uint32_t *size)
{
	SceUID fd = sceIoOpen(path, SCE_O_RDONLY, 0);
	SceOff n;
	void *p;

	if (fd < 0)
		return NULL;
	n = sceIoLseek(fd, 0, SCE_SEEK_END);
	sceIoLseek(fd, 0, SCE_SEEK_SET);
	p = n > 0 && n < (SceOff)MB ? malloc((size_t)n) : NULL;
	if (p && sceIoRead(fd, p, (SceSize)n) != (int)n) {
		free(p);
		p = NULL;
	}
	sceIoClose(fd);
	if (p)
		*size = (uint32_t)n;
	return p;
}

/*
 * A compiled program for Cg text, from the card when it was compiled
 * before. The memory is never freed: GXM keeps reading it.
 */
static const SceGxmProgram *cg_program(const char *src, int fragment)
{
	SceShaccCgCallbackList cb;
	SceShaccCgCompileOptions opt;
	const SceShaccCgCompileOutput *out;
	char path[128];
	uint32_t size = 0;
	uint64_t t0 = gfx_now_ns();
	void *gxp;
	SceUID fd;

	snprintf(path, sizeof(path), CACHE_DIR "/%016llx.%s",
		 (unsigned long long)hash64(src, strlen(src)),
		 fragment ? "fp" : "vp");
	gxp = file_read(path, &size);
	if (gxp) {
		if (sceGxmProgramCheck(gxp) >= 0)
			return gxp;
		free(gxp);
	}
	if (!cg_load())
		return NULL;
	g_cg_input.fileName = "<xi>";
	g_cg_input.text = src;
	g_cg_input.size = (SceUInt32)strlen(src);
	sceShaccCgInitializeCompileOptions(&opt);
	opt.mainSourceFile = g_cg_input.fileName;
	opt.targetProfile = fragment ? SCE_SHACCCG_PROFILE_FP :
				       SCE_SHACCCG_PROFILE_VP;
	opt.entryFunctionName = "main";
	opt.macroDefinitions = NULL;
	opt.useFx = 1;
	opt.locale = SCE_SHACCCG_ENGLISH;
	opt.warningLevel = 0;
	opt.optimizationLevel = 2;
	sceShaccCgInitializeCallbackList(&cb, SCE_SHACCCG_TRIVIAL);
	cb.openFile = cg_open;
	out = sceShaccCgCompileProgram(&opt, &cb, 0);
	if (!out || !out->programData) {
		g_failures++;
		LOG("a %s program did not compile:\n",
		    fragment ? "fragment" : "vertex");
		for (int i = 0; out && i < out->diagnosticCount; ++i) {
			const SceShaccCgDiagnosticMessage *d =
				&out->diagnostics[i];

			if (d->level != SCE_SHACCCG_DIAGNOSTIC_LEVEL_ERROR)
				continue;
			LOG("  line %d: %s\n",
			    d->location ? (int)d->location->lineNumber : -1,
			    d->message);
		}
		fprintf(stderr, "%s\n", src);
		fflush(stderr);
		if (out)
			sceShaccCgDestroyCompileOutput(out);
		return NULL;
	}
	size = out->programSize;
	gxp = malloc(size);
	if (!gxp)
		abort();
	memcpy(gxp, out->programData, size);
	sceShaccCgDestroyCompileOutput(out);
	fd = sceIoOpen(path, SCE_O_WRONLY | SCE_O_CREAT | SCE_O_TRUNC, 0666);
	if (fd >= 0) {
		sceIoWrite(fd, gxp, size);
		sceIoClose(fd);
	}
	g_prof.programs++;
	LOG("compiled a %s program, %u bytes, %.0f ms\n",
	    fragment ? "fragment" : "vertex", (unsigned int)size,
	    (double)(gfx_now_ns() - t0) * 1e-6);
	return gxp;
}

/* --- programs --- */
struct uset {
	const SceGxmProgramParameter *param;
	uint16_t offset, count;
};

struct shader {
	const SceGxmProgram *gxp;
	SceGxmShaderPatcherId id;
	struct uset u[80];
	int nu;
	int areg[GFX_NREGS]; /* vertex: each input's register, or -1 */
	int unit[8]; /* fragment: each stage's texture unit, or -1 */
};

struct vprog {
	SceGxmVertexProgram *prog;
	int nstreams;
	uint8_t d3d_stream[GFX_NSTREAMS];
};

static struct map g_vshaders, g_fshaders, g_vprogs, g_fprogs;

/* Registers a compiled program and finds what the draws set in it. */
static struct shader *shader_make(const char *src, int fragment)
{
	const struct gfx_cg_uniform *table;
	struct shader *s;
	const SceGxmProgram *gxp;
	char name[8];
	int n, err;

	gxp = src ? cg_program(src, fragment) : NULL;
	if (!gxp)
		return NULL;
	s = calloc(1, sizeof(*s));
	if (!s)
		abort();
	s->gxp = gxp;
	err = sceGxmShaderPatcherRegisterProgram(g_patcher, gxp, &s->id);
	if (err < 0) {
		LOG("sceGxmShaderPatcherRegisterProgram: 0x%x\n",
		    (unsigned int)err);
		g_failures++;
		free(s);
		return NULL;
	}
	table = gfx_cg_uniforms(&n);
	for (int i = 0; i < n; ++i) {
		const SceGxmProgramParameter *p =
			sceGxmProgramFindParameterByName(gxp, table[i].name);
		uint32_t count = table[i].count;

		if (!p || sceGxmProgramParameterGetCategory(p) !=
				  SCE_GXM_PARAMETER_CATEGORY_UNIFORM)
			continue;
		if (count > 16) {
			uint32_t have =
				sceGxmProgramParameterGetArraySize(p) * 4;

			if (count > have)
				count = have;
		}
		s->u[s->nu].param = p;
		s->u[s->nu].offset = table[i].offset;
		s->u[s->nu++].count = (uint16_t)count;
	}
	for (int r = 0; r < GFX_NREGS; ++r) {
		const SceGxmProgramParameter *p;

		snprintf(name, sizeof(name), "va%d", r);
		p = fragment ? NULL :
			       sceGxmProgramFindParameterByName(gxp, name);
		s->areg[r] =
			p && sceGxmProgramParameterGetCategory(
				     p) == SCE_GXM_PARAMETER_CATEGORY_ATTRIBUTE ?
				(int)sceGxmProgramParameterGetResourceIndex(p) :
				-1;
	}
	for (int i = 0; i < 8; ++i) {
		const SceGxmProgramParameter *p;

		snprintf(name, sizeof(name), "tex%d", i);
		p = fragment ? sceGxmProgramFindParameterByName(gxp, name) :
			       NULL;
		s->unit[i] =
			p && sceGxmProgramParameterGetCategory(
				     p) == SCE_GXM_PARAMETER_CATEGORY_SAMPLER ?
				(int)sceGxmProgramParameterGetResourceIndex(p) :
				-1;
	}
	return s;
}

static void log_missing(const char *what, uint32_t prog)
{
	static uint32_t seen[16];
	static int nseen;

	for (int i = 0; i < nseen; ++i)
		if (seen[i] == prog)
			return;
	if (nseen < 16)
		seen[nseen++] = prog;
	LOG("%s %08x could not be translated: its draws are skipped\n", what,
	    (unsigned int)prog);
}

static struct shader *vshader_get(const GfxDraw *d)
{
	GfxVsKey k = d->vs;
	struct map_ent *e;
	struct shader *s;
	char *src;

	k.pixel = k.shadow = k.water = k.flat = 0;
	e = map_find(&g_vshaders, &k, sizeof(k));
	if (e)
		return e->obj;
	src = gfx_cg_vs(&k, d->vs_tokens);
	if (!src && k.prog)
		log_missing("vertex shader", k.prog);
	s = shader_make(src, 0);
	free(src);
	map_put(&g_vshaders, &k, sizeof(k), s);
	return s;
}

struct fs_key {
	GfxFsKey fs;
	uint32_t ntex;
};

static struct shader *fshader_get(const GfxDraw *d)
{
	struct fs_key k;
	struct map_ent *e;
	struct shader *s;
	char *src;

	memset(&k, 0, sizeof(k));
	k.fs = d->fs;
	k.fs.water = k.fs.flat = 0;
	k.ntex = d->vs.ntex;
	e = map_find(&g_fshaders, &k, sizeof(k));
	if (e)
		return e->obj;
	src = gfx_cg_fs(&k.fs, (int)k.ntex, d->ps_tokens);
	if (!src && k.fs.prog)
		log_missing("pixel shader", k.fs.prog);
	s = shader_make(src, 1);
	free(src);
	map_put(&g_fshaders, &k, sizeof(k), s);
	return s;
}

struct vprog_key {
	struct shader *sh;
	uint16_t stride[GFX_NSTREAMS];
	uint16_t offset[GFX_NREGS];
	uint8_t el[GFX_NREGS][2]; /* stream, type */
	uint8_t index32, pad[3];
};

static struct vprog *vprog_get(struct shader *sh, const GfxDraw *d)
{
	SceGxmVertexAttribute attr[GFX_NREGS];
	SceGxmVertexStream stream[GFX_NSTREAMS];
	int8_t gxm_stream[GFX_NSTREAMS] = { -1, -1, -1, -1 };
	struct vprog_key k;
	struct map_ent *e;
	struct vprog *vp;
	int nattr = 0, err;

	memset(&k, 0, sizeof(k));
	k.sh = sh;
	k.index32 = d->indices && d->index_size == 4;
	for (int s = 0; s < GFX_NSTREAMS; ++s)
		k.stride[s] = (uint16_t)d->u.stride[s];
	for (int r = 0; r < GFX_NREGS; ++r) {
		if (!d->vs.el[r].used || sh->areg[r] < 0)
			continue;
		k.offset[r] = (uint16_t)d->u.offset[r];
		k.el[r][0] = d->vs.el[r].stream;
		k.el[r][1] = d->vs.el[r].type;
	}
	e = map_find(&g_vprogs, &k, sizeof(k));
	if (e)
		return e->obj;

	vp = calloc(1, sizeof(*vp));
	if (!vp)
		abort();
	for (int r = 0; r < GFX_NREGS; ++r) {
		const GfxElem *el = &d->vs.el[r];
		SceGxmVertexAttribute *a = &attr[nattr];
		int s = el->stream < GFX_NSTREAMS ? el->stream : 0;

		if (!el->used || sh->areg[r] < 0)
			continue;
		if (gxm_stream[s] < 0) {
			gxm_stream[s] = (int8_t)vp->nstreams;
			stream[vp->nstreams].stride = k.stride[s];
			stream[vp->nstreams].indexSource =
				k.index32 ? SCE_GXM_INDEX_SOURCE_INDEX_32BIT :
					    SCE_GXM_INDEX_SOURCE_INDEX_16BIT;
			vp->d3d_stream[vp->nstreams++] = (uint8_t)s;
		}
		a->streamIndex = (uint16_t)gxm_stream[s];
		a->offset = k.offset[r];
		a->regIndex = (uint16_t)sh->areg[r];
		a->format = SCE_GXM_ATTRIBUTE_FORMAT_F32;
		switch (el->type) {
		case GFX_FLOAT1:
			a->componentCount = 1;
			break;
		case GFX_FLOAT2:
			a->componentCount = 2;
			break;
		case GFX_FLOAT3:
			a->componentCount = 3;
			break;
		case GFX_D3DCOLOR:
			a->format = SCE_GXM_ATTRIBUTE_FORMAT_U8N;
			a->componentCount = 4;
			break;
		case GFX_UBYTE4:
			a->format = SCE_GXM_ATTRIBUTE_FORMAT_U8;
			a->componentCount = 4;
			break;
		case GFX_SHORT2:
			a->format = SCE_GXM_ATTRIBUTE_FORMAT_S16;
			a->componentCount = 2;
			break;
		case GFX_SHORT4:
			a->format = SCE_GXM_ATTRIBUTE_FORMAT_S16;
			a->componentCount = 4;
			break;
		default:
			a->componentCount = 4;
			break;
		}
		nattr++;
	}
	err = sceGxmShaderPatcherCreateVertexProgram(
		g_patcher, sh->id, attr, (unsigned int)nattr, stream,
		(unsigned int)vp->nstreams, &vp->prog);
	if (err < 0) {
		LOG("sceGxmShaderPatcherCreateVertexProgram: 0x%x\n",
		    (unsigned int)err);
		g_failures++;
		free(vp);
		vp = NULL;
	}
	map_put(&g_vprogs, &k, sizeof(k), vp);
	return vp;
}

static uint8_t blend_factor(uint32_t f, int x8, int alpha)
{
	switch (f) {
	case 1:
		return SCE_GXM_BLEND_FACTOR_ZERO;
	case 3: /* the alpha factors take no colors */
		return alpha ? SCE_GXM_BLEND_FACTOR_SRC_ALPHA :
			       SCE_GXM_BLEND_FACTOR_SRC_COLOR;
	case 4:
		return alpha ? SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA :
			       SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_COLOR;
	case 5:
		return SCE_GXM_BLEND_FACTOR_SRC_ALPHA;
	case 6:
		return SCE_GXM_BLEND_FACTOR_ONE_MINUS_SRC_ALPHA;
	case 7: /* a target without alpha reads 1 */
		return x8 ? SCE_GXM_BLEND_FACTOR_ONE :
			    SCE_GXM_BLEND_FACTOR_DST_ALPHA;
	case 8:
		return x8 ? SCE_GXM_BLEND_FACTOR_ZERO :
			    SCE_GXM_BLEND_FACTOR_ONE_MINUS_DST_ALPHA;
	case 9:
		return alpha ? SCE_GXM_BLEND_FACTOR_DST_ALPHA :
			       SCE_GXM_BLEND_FACTOR_DST_COLOR;
	case 10:
		return alpha ? SCE_GXM_BLEND_FACTOR_ONE_MINUS_DST_ALPHA :
			       SCE_GXM_BLEND_FACTOR_ONE_MINUS_DST_COLOR;
	case 11:
		return alpha ? SCE_GXM_BLEND_FACTOR_ONE :
			       SCE_GXM_BLEND_FACTOR_SRC_ALPHA_SATURATE;
	default:
		return SCE_GXM_BLEND_FACTOR_ONE;
	}
}

static uint8_t blend_func(uint32_t op)
{
	switch (op) {
	case 2:
		return SCE_GXM_BLEND_FUNC_SUBTRACT;
	case 3:
		return SCE_GXM_BLEND_FUNC_REVERSE_SUBTRACT;
	case 4:
		return SCE_GXM_BLEND_FUNC_MIN;
	case 5:
		return SCE_GXM_BLEND_FUNC_MAX;
	default:
		return SCE_GXM_BLEND_FUNC_ADD;
	}
}

struct fprog_key {
	struct shader *fs, *vs;
	GfxPipeKey pipe;
	uint32_t x8;
};

/* pipe NULL: no blending, every channel written. */
static SceGxmFragmentProgram *fprog_get(struct shader *fs, struct shader *vs,
					const GfxPipeKey *pipe, int x8)
{
	SceGxmFragmentProgram *fp = NULL;
	SceGxmBlendInfo bi;
	struct fprog_key k;
	struct map_ent *e;
	int err;

	memset(&k, 0, sizeof(k));
	k.fs = fs;
	k.vs = vs;
	k.x8 = (uint32_t)x8;
	if (pipe) {
		k.pipe = *pipe;
		memset(k.pipe.pad, 0, sizeof(k.pipe.pad));
		if (!k.pipe.blend)
			k.pipe.src = k.pipe.dst = k.pipe.op = 0;
	} else {
		k.pipe.write_mask = 15;
	}
	e = map_find(&g_fprogs, &k, sizeof(k));
	if (e)
		return e->obj;

	memset(&bi, 0, sizeof(bi));
	bi.colorMask = ((k.pipe.write_mask & 1) ? SCE_GXM_COLOR_MASK_R : 0) |
		       ((k.pipe.write_mask & 2) ? SCE_GXM_COLOR_MASK_G : 0) |
		       ((k.pipe.write_mask & 4) ? SCE_GXM_COLOR_MASK_B : 0) |
		       ((k.pipe.write_mask & 8) ? SCE_GXM_COLOR_MASK_A : 0);
	bi.colorFunc = bi.alphaFunc = SCE_GXM_BLEND_FUNC_ADD;
	bi.colorSrc = bi.alphaSrc = SCE_GXM_BLEND_FACTOR_ONE;
	bi.colorDst = bi.alphaDst = SCE_GXM_BLEND_FACTOR_ZERO;
	if (k.pipe.blend) {
		bi.colorFunc = bi.alphaFunc = blend_func(k.pipe.op);
		bi.colorSrc = blend_factor(k.pipe.src, x8, 0);
		bi.colorDst = blend_factor(k.pipe.dst, x8, 0);
		bi.alphaSrc = blend_factor(k.pipe.src, x8, 1);
		bi.alphaDst = blend_factor(k.pipe.dst, x8, 1);
	}
	err = sceGxmShaderPatcherCreateFragmentProgram(
		g_patcher, fs->id, SCE_GXM_OUTPUT_REGISTER_FORMAT_UCHAR4,
		SCE_GXM_MULTISAMPLE_NONE,
		k.pipe.blend || k.pipe.write_mask != 15 ? &bi : NULL, vs->gxp,
		&fp);
	if (err < 0) {
		LOG("sceGxmShaderPatcherCreateFragmentProgram: 0x%x\n",
		    (unsigned int)err);
		g_failures++;
		fp = NULL;
	}
	map_put(&g_fprogs, &k, sizeof(k), fp);
	return fp;
}

/* The device's own programs: clears and the present. */
static const char CLEAR_VS[] =
	"void main(float2 a0, uniform float4 u_rect, uniform float u_z,\n"
	"  out float4 o_pos : POSITION)\n{\n"
	"  o_pos = float4(lerp(u_rect.xy, u_rect.zw, a0), u_z, 1.0);\n}\n";
static const char CLEAR_FS[] =
	"float4 main(uniform float4 u_color) : COLOR\n{\n"
	"  return u_color;\n}\n";
static const char PRESENT_VS[] =
	"void main(float2 a0, out float4 o_pos : POSITION,\n"
	"  out float2 o_uv : TEXCOORD0)\n{\n"
	"  o_pos = float4(a0 * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);\n"
	"  o_uv = a0;\n}\n";
static const char PRESENT_FS[] =
	"uniform sampler2D tex0;\n"
	"float4 main(float2 uv : TEXCOORD0) : COLOR\n{\n"
	"  return float4(tex2D(tex0, uv).rgb, 1.0);\n}\n";

static struct shader *g_clear_vs, *g_clear_fs, *g_present_vs, *g_present_fs;
static SceGxmVertexProgram *g_clear_vp, *g_present_vp;
static SceGxmFragmentProgram *g_clear_fp, *g_present_fp;
static const SceGxmProgramParameter *g_clear_rect, *g_clear_z, *g_clear_color;
static float *g_quad; /* four corners, 0 to 1 */
static uint16_t *g_quad_idx;

static SceGxmVertexProgram *quad_vprog(struct shader *sh)
{
	const SceGxmProgramParameter *p =
		sceGxmProgramFindParameterByName(sh->gxp, "a0");
	SceGxmVertexAttribute a = { 0, 0, SCE_GXM_ATTRIBUTE_FORMAT_F32, 2, 0 };
	SceGxmVertexStream s = { 8, SCE_GXM_INDEX_SOURCE_INDEX_16BIT };
	SceGxmVertexProgram *vp = NULL;

	if (!p)
		return NULL;
	a.regIndex = (uint16_t)sceGxmProgramParameterGetResourceIndex(p);
	if (sceGxmShaderPatcherCreateVertexProgram(g_patcher, sh->id, &a, 1, &s,
						   1, &vp) < 0)
		return NULL;
	return vp;
}

static int make_util(void)
{
	static const float corners[8] = { 0, 0, 1, 0, 0, 1, 1, 1 };

	g_clear_vs = shader_make(CLEAR_VS, 0);
	g_clear_fs = shader_make(CLEAR_FS, 1);
	g_present_vs = shader_make(PRESENT_VS, 0);
	g_present_fs = shader_make(PRESENT_FS, 1);
	if (!g_clear_vs || !g_clear_fs || !g_present_vs || !g_present_fs)
		return 0;
	g_clear_vp = quad_vprog(g_clear_vs);
	g_present_vp = quad_vprog(g_present_vs);
	g_clear_fp = fprog_get(g_clear_fs, g_clear_vs, NULL, 0);
	g_present_fp = fprog_get(g_present_fs, g_present_vs, NULL, 0);
	g_clear_rect =
		sceGxmProgramFindParameterByName(g_clear_vs->gxp, "u_rect");
	g_clear_z = sceGxmProgramFindParameterByName(g_clear_vs->gxp, "u_z");
	g_clear_color =
		sceGxmProgramFindParameterByName(g_clear_fs->gxp, "u_color");
	g_quad = gmem_alloc(sizeof(corners));
	g_quad_idx = gmem_alloc(4 * sizeof(uint16_t));
	if (!g_clear_vp || !g_present_vp || !g_clear_fp || !g_present_fp ||
	    !g_clear_rect || !g_clear_z || !g_clear_color || !g_quad ||
	    !g_quad_idx)
		return 0;
	memcpy(g_quad, corners, sizeof(corners));
	for (int i = 0; i < 4; ++i)
		g_quad_idx[i] = (uint16_t)i;
	return 1;
}

/* --- buffers --- */
GfxBuf *gfx_buf_create(uint32_t size)
{
	GfxBuf *b = calloc(1, sizeof(*b));

	if (!b)
		return NULL;
	b->size = size;
	return b;
}

void gfx_buf_destroy(GfxBuf *b)
{
	if (!b)
		return;
	gmem_free_later(b->mem);
	free(b);
}

void gfx_buf_upload(GfxBuf *b, const void *data, uint32_t size)
{
	if (!b || !g_ready)
		return;
	if (size > b->size)
		size = b->size;
	/* The GPU may still read the old contents. */
	if (b->mem && b->used_frame && g_frame + 1 - b->used_frame < 3) {
		gmem_free_later(b->mem);
		b->mem = NULL;
	}
	if (!b->mem) {
		b->mem = gmem_alloc(b->size);
		b->used_frame = 0;
	}
	if (!b->mem)
		return;
	memcpy(b->mem, data, size);
	g_prof.bytes += size;
}

/* --- textures --- */
static uint32_t pow2_ceil(uint32_t v)
{
	uint32_t p = 1;

	while (p < v)
		p <<= 1;
	return p;
}

static uint32_t part1by1(uint32_t x)
{
	x &= 0x0000ffff;
	x = (x ^ (x << 8)) & 0x00ff00ff;
	x = (x ^ (x << 4)) & 0x0f0f0f0f;
	x = (x ^ (x << 2)) & 0x33333333;
	x = (x ^ (x << 1)) & 0x55555555;
	return x;
}

/*
 * Where element (x, y) is in a swizzled level of w by h elements (powers of
 * two). The bits interleave up to the shorter side, x above y. The longer
 * side's remaining bits follow.
 */
static uint32_t swizzle(uint32_t x, uint32_t y, uint32_t w, uint32_t h)
{
	uint32_t m = w < h ? w : h;

	return ((part1by1(x & (m - 1)) << 1) | part1by1(y & (m - 1))) +
	       (x / m + y / m) * m * m;
}

static void scene_end(void);

/* A target the GPU may still be drawing into. */
static int busy(const GfxTex *t)
{
	return t->drawn_frame && g_frame + 1 - t->drawn_frame < 3;
}

/* A level's size in elements: the real one, and the layout's. */
static void level_elems(const GfxTex *t, uint32_t level, uint32_t *w,
			uint32_t *h, uint32_t *pw, uint32_t *ph)
{
	uint32_t lw = t->w >> level, lh = t->h >> level;
	uint32_t lpw = t->pw >> level, lph = t->ph >> level;

	lw = lw ? lw : 1, lh = lh ? lh : 1;
	lpw = lpw ? lpw : 1, lph = lph ? lph : 1;
	if (t->dxt) {
		lw = (lw + 3) / 4, lh = (lh + 3) / 4;
		lpw = (lpw + 3) / 4, lph = (lph + 3) / 4;
	} else if (!t->swizzled && lpw < 8) {
		lpw = 8; /* a linear level's rows are at least 8 pixels */
	}
	*w = lw, *h = lh, *pw = lpw, *ph = lph;
}

GfxTex *gfx_tex_create(int type, uint32_t fmt, uint32_t w, uint32_t h,
		       uint32_t levels, int use)
{
	GfxTex *t;
	int color = -1, err = 0;
	uint32_t faces = type == GFX_TEX_CUBE ? 6 : 1, aw, ah;

	if (!g_ready || !w || !h)
		return NULL;
	t = calloc(1, sizeof(*t));
	if (!t)
		return NULL;
	t->type = type;
	t->use = use;
	t->fmt = fmt;
	t->w = w;
	t->h = h;
	t->levels = levels ? levels : 1;
	if (t->levels > 13)
		t->levels = 13;

	if (use == GFX_USE_DEPTH) {
		aw = ALIGN_UP(w, SCE_GXM_TILE_SIZEX);
		ah = ALIGN_UP(h, SCE_GXM_TILE_SIZEY);
		t->has_stencil = fmt == 75 || fmt == 73 || fmt == 79;
		t->mem = gmem_alloc(4 * aw * ah);
		t->stencil_mem = gmem_alloc(aw * ah);
		if (!t->mem || !t->stencil_mem)
			goto fail;
		memset(t->mem, 0x80, 4 * aw * ah);
		memset(t->stencil_mem, 0, aw * ah);
		err = sceGxmDepthStencilSurfaceInit(
			&t->ds, SCE_GXM_DEPTH_STENCIL_FORMAT_DF32M_S8,
			SCE_GXM_DEPTH_STENCIL_SURFACE_LINEAR, aw, t->mem,
			t->stencil_mem);
		if (err < 0)
			goto fail;
		sceGxmDepthStencilSurfaceSetForceStoreMode(
			&t->ds, SCE_GXM_DEPTH_STENCIL_FORCE_STORE_ENABLED);
		return t;
	}

	t->esize = 4;
	switch (fmt) {
	case 21:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_A8R8G8B8;
		color = SCE_GXM_COLOR_FORMAT_A8R8G8B8;
		break;
	case 22:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_X8U8U8U8_1RGB;
		color = SCE_GXM_COLOR_FORMAT_A8R8G8B8;
		t->x8 = 1;
		break;
	case 23:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_R5G6B5;
		color = SCE_GXM_COLOR_FORMAT_R5G6B5;
		t->esize = 2;
		t->x8 = 1;
		break;
	case 24:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_X1U5U5U5_1RGB;
		color = SCE_GXM_COLOR_FORMAT_A1R5G5B5;
		t->esize = 2;
		t->x8 = 1;
		break;
	case 25:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_A1R5G5B5;
		color = SCE_GXM_COLOR_FORMAT_A1R5G5B5;
		t->esize = 2;
		break;
	case 26:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_A4R4G4B4;
		color = SCE_GXM_COLOR_FORMAT_A4R4G4B4;
		t->esize = 2;
		break;
	case 28:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_A8;
		t->esize = 1;
		break;
	case 50:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_L8;
		t->esize = 1;
		break;
	case 51:
	case 60:
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_A8L8;
		t->esize = 2;
		break;
	case FOURCC('D', 'X', 'T', '1'):
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_UBC1_ABGR;
		t->esize = 8;
		t->dxt = 1;
		break;
	case FOURCC('D', 'X', 'T', '2'):
	case FOURCC('D', 'X', 'T', '3'):
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_UBC2_ABGR;
		t->esize = 16;
		t->dxt = 1;
		break;
	case FOURCC('D', 'X', 'T', '4'):
	case FOURCC('D', 'X', 'T', '5'):
		t->gfmt = SCE_GXM_TEXTURE_FORMAT_UBC3_ABGR;
		t->esize = 16;
		t->dxt = 1;
		break;
	default:
		LOG("texture format %u (0x%x) is not known: drawn white\n",
		    (unsigned int)fmt, (unsigned int)fmt);
		free(t);
		return NULL;
	}

	t->pow2 = !(w & (w - 1)) && !(h & (h - 1));
	t->swizzled = t->dxt || type == GFX_TEX_CUBE;
	t->pw = t->swizzled ? pow2_ceil(w) : ALIGN_UP(w, 8);
	t->ph = t->swizzled ? pow2_ceil(h) : h;
	if (!t->pow2 || use == GFX_USE_RT)
		t->levels = 1;
	for (uint32_t l = 0; l < t->levels; ++l) {
		uint32_t lw, lh, lpw, lph;

		level_elems(t, l, &lw, &lh, &lpw, &lph);
		t->off[l] = t->face_size;
		t->face_size += lpw * lph * t->esize;
	}
	t->face_size = ALIGN_UP(t->face_size, 4);
	t->mem = gmem_alloc(t->face_size * faces);
	if (!t->mem)
		goto fail;
	if (use == GFX_USE_RT)
		memset(t->mem, 0, t->face_size * faces);

	if (type == GFX_TEX_CUBE)
		err = sceGxmTextureInitCube(&t->tex, t->mem, t->gfmt, t->pw,
					    t->ph,
					    t->levels > 1 ? t->levels : 0);
	else if (t->swizzled && t->pow2)
		err = sceGxmTextureInitSwizzled(&t->tex, t->mem, t->gfmt, w, h,
						t->levels > 1 ? t->levels : 0);
	else if (t->swizzled)
		err = sceGxmTextureInitSwizzledArbitrary(&t->tex, t->mem,
							 t->gfmt, w, h, 0);
	else
		err = sceGxmTextureInitLinear(&t->tex, t->mem, t->gfmt, w, h,
					      t->levels > 1 ? t->levels : 0);
	if (err < 0)
		goto fail;

	if (use == GFX_USE_RT && type == GFX_TEX_2D && color >= 0) {
		err = sceGxmColorSurfaceInit(&t->surf, (SceGxmColorFormat)color,
					     SCE_GXM_COLOR_SURFACE_LINEAR,
					     SCE_GXM_COLOR_SURFACE_SCALE_NONE,
					     SCE_GXM_OUTPUT_REGISTER_SIZE_32BIT,
					     w, h, t->pw, t->mem);
		if (err < 0)
			goto fail;
		t->rt = rt_for(w, h);
	}
	return t;
fail:
	LOG("texture %ux%u format %u use %d failed (0x%x), %u of %u MB of pools used\n",
	    (unsigned int)w, (unsigned int)h, (unsigned int)fmt, use,
	    (unsigned int)err, (unsigned int)(g_pool_used / MB),
	    (unsigned int)(g_pool_bytes / MB));
	g_failures++;
	gmem_free(t->mem);
	gmem_free(t->stencil_mem);
	free(t);
	return NULL;
}

void gfx_tex_destroy(GfxTex *t)
{
	if (!t)
		return;
	if (t == g_color || t == g_depth) {
		scene_end();
		if (t == g_color)
			g_color = NULL;
		if (t == g_depth)
			g_depth = NULL;
	}
	gmem_free_later(t->mem);
	gmem_free_later(t->stencil_mem);
	free(t);
}

/*
 * Copies a rectangle of elements between D3D's layout (rows of pitch bytes)
 * and a level. out 0 writes the level, 1 reads it.
 */
static void level_copy(GfxTex *t, uint32_t face, uint32_t level, uint32_t x,
		       uint32_t y, uint32_t w, uint32_t h, uint8_t *d3d,
		       uint32_t pitch, int out)
{
	uint32_t lw, lh, lpw, lph, es = t->esize;
	uint8_t *base;

	if (!t->mem || level >= t->levels || face >= 6)
		return;
	level_elems(t, level, &lw, &lh, &lpw, &lph);
	if (x >= lw || y >= lh)
		return;
	if (w > lw - x)
		w = lw - x;
	if (h > lh - y)
		h = lh - y;
	base = t->mem + face * t->face_size + t->off[level];
	for (uint32_t j = 0; j < h; ++j) {
		uint8_t *row = d3d + (size_t)j * pitch;

		if (!t->swizzled) {
			uint8_t *m = base + ((size_t)(y + j) * lpw + x) * es;

			if (out)
				memcpy(row, m, (size_t)w * es);
			else
				memcpy(m, row, (size_t)w * es);
			continue;
		}
		for (uint32_t i = 0; i < w; ++i) {
			uint8_t *m =
				base +
				(size_t)swizzle(x + i, y + j, lpw, lph) * es;

			if (out)
				memcpy(row + (size_t)i * es, m, es);
			else
				memcpy(m, row + (size_t)i * es, es);
		}
	}
	if (!out)
		g_prof.bytes += (uint64_t)w * h * es;
}

void gfx_tex_upload_rect(GfxTex *t, uint32_t face, uint32_t level, uint32_t x,
			 uint32_t y, uint32_t w, uint32_t h, const void *src,
			 uint32_t pitch)
{
	if (!t || t->use == GFX_USE_DEPTH || !src)
		return;
	if (t->dxt)
		x /= 4, y /= 4, w = (w + 3) / 4, h = (h + 3) / 4;
	level_copy(t, face, level, x, y, w, h, (uint8_t *)(uintptr_t)src, pitch,
		   0);
}

void gfx_tex_upload(GfxTex *t, uint32_t face, uint32_t level, const void *src,
		    uint32_t pitch)
{
	if (!t || t->use == GFX_USE_DEPTH || !src)
		return;
	level_copy(t, face, level, 0, 0, ~0u, ~0u, (uint8_t *)(uintptr_t)src,
		   pitch, 0);
}

/* What the GPU has finished: the newest picture of a target, a frame old. */
void gfx_tex_read_async(GfxTex *t, uint32_t face, uint32_t level, void *dst,
			uint32_t pitch)
{
	if (!t || t->use == GFX_USE_DEPTH || !dst)
		return;
	level_copy(t, face, level, 0, 0, ~0u, ~0u, dst, pitch, 1);
}

void gfx_tex_read(GfxTex *t, uint32_t face, uint32_t level, void *dst,
		  uint32_t pitch)
{
	if (!t || !g_ready)
		return;
	if (busy(t)) {
		scene_end();
		gpu_finish();
	}
	gfx_tex_read_async(t, face, level, dst, pitch);
}

void gfx_copy(GfxTex *src, uint32_t sface, uint32_t slevel, uint32_t sx,
	      uint32_t sy, uint32_t w, uint32_t h, GfxTex *dst, uint32_t dface,
	      uint32_t dlevel, uint32_t dx, uint32_t dy)
{
	uint32_t lw, lh, lpw, lph, dw, dh, dpw, dph;
	uint8_t *s, *d;

	if (!src || !dst || !src->mem || !dst->mem || !g_ready)
		return;
	if (src->swizzled || dst->swizzled || src->esize != dst->esize ||
	    src->use == GFX_USE_DEPTH || dst->use == GFX_USE_DEPTH ||
	    slevel >= src->levels || dlevel >= dst->levels)
		return;
	/* The GPU must be done with both before the CPU copies. */
	if (busy(src) || busy(dst)) {
		scene_end();
		gpu_finish();
	}
	level_elems(src, slevel, &lw, &lh, &lpw, &lph);
	level_elems(dst, dlevel, &dw, &dh, &dpw, &dph);
	if (sx >= lw || sy >= lh || dx >= dw || dy >= dh)
		return;
	if (w > lw - sx)
		w = lw - sx;
	if (w > dw - dx)
		w = dw - dx;
	if (h > lh - sy)
		h = lh - sy;
	if (h > dh - dy)
		h = dh - dy;
	s = src->mem + sface * src->face_size + src->off[slevel];
	d = dst->mem + dface * dst->face_size + dst->off[dlevel];
	for (uint32_t j = 0; j < h; ++j)
		memmove(d + ((size_t)(dy + j) * dpw + dx) * dst->esize,
			s + ((size_t)(sy + j) * lpw + sx) * src->esize,
			(size_t)w * src->esize);
}

/* --- scenes --- */
/* What the context holds, to skip calls that change nothing. */
struct bound {
	int valid;
	int cull, fill, zbias;
	GfxDepthKey depth;
	uint32_t sref;
	float vp[6];
	uint32_t clip[4];
};
static struct bound g_b;

static void scene_end(void)
{
	uint64_t t0;

	if (!g_scene)
		return;
	t0 = gfx_now_ns();
	sceGxmEndScene(g_ctx, NULL, NULL);
	g_prof.scene_ns += gfx_now_ns() - t0;
	g_scene = 0;
	g_scene_ds = NULL;
}

static int scene_begin(void)
{
	SceGxmDepthStencilSurface *ds = &g_no_ds;
	GfxTex *c = g_color, *z = g_depth;
	uint64_t t0;
	int err;

	if (g_scene)
		return 1;
	if (!c || !c->rt)
		return 0;
	if (z && (z->w < c->w || z->h < c->h))
		z = NULL;
	if (z) {
		ds = &z->ds;
		if (z->bg_pending) {
			sceGxmDepthStencilSurfaceSetBackgroundDepth(ds,
								    z->bg_z);
			sceGxmDepthStencilSurfaceSetBackgroundStencil(
				ds, (unsigned char)z->bg_stencil);
		}
		sceGxmDepthStencilSurfaceSetForceLoadMode(
			ds, z->bg_pending ?
				    SCE_GXM_DEPTH_STENCIL_FORCE_LOAD_DISABLED :
				    SCE_GXM_DEPTH_STENCIL_FORCE_LOAD_ENABLED);
		z->bg_pending = 0;
		z->drawn_frame = g_frame + 1;
	}
	t0 = gfx_now_ns();
	err = sceGxmBeginScene(g_ctx, 0, c->rt, NULL, NULL, NULL, &c->surf, ds);
	g_prof.scene_ns += gfx_now_ns() - t0;
	if (err < 0) {
		static int logged;

		if (!logged++)
			LOG("sceGxmBeginScene: 0x%x\n", (unsigned int)err);
		g_failures++;
		return 0;
	}
	EARLY(6, "scene on %ux%u, depth %s\n", (unsigned int)c->w,
	      (unsigned int)c->h, z ? "yes" : "no");
	c->drawn_frame = g_frame + 1;
	g_scene = 1;
	g_scene_ds = z;
	g_b.valid = 0;
	g_prof.scenes++;
	prof_scene(c->w, c->h);
	return 1;
}

void gfx_set_targets(GfxTex *color, uint32_t face, uint32_t level,
		     GfxTex *depth)
{
	(void)face, (void)level;
	if (color == g_color && depth == g_depth)
		return;
	scene_end();
	g_color = color;
	g_depth = depth;
}

/* --- state --- */
static SceGxmDepthFunc depth_func(uint32_t f)
{
	switch (f) {
	case 1:
		return SCE_GXM_DEPTH_FUNC_NEVER;
	case 2:
		return SCE_GXM_DEPTH_FUNC_LESS;
	case 3:
		return SCE_GXM_DEPTH_FUNC_EQUAL;
	case 4:
		return SCE_GXM_DEPTH_FUNC_LESS_EQUAL;
	case 5:
		return SCE_GXM_DEPTH_FUNC_GREATER;
	case 6:
		return SCE_GXM_DEPTH_FUNC_NOT_EQUAL;
	case 7:
		return SCE_GXM_DEPTH_FUNC_GREATER_EQUAL;
	default:
		return SCE_GXM_DEPTH_FUNC_ALWAYS;
	}
}

static SceGxmStencilFunc stencil_func(uint32_t f)
{
	switch (f) {
	case 1:
		return SCE_GXM_STENCIL_FUNC_NEVER;
	case 2:
		return SCE_GXM_STENCIL_FUNC_LESS;
	case 3:
		return SCE_GXM_STENCIL_FUNC_EQUAL;
	case 4:
		return SCE_GXM_STENCIL_FUNC_LESS_EQUAL;
	case 5:
		return SCE_GXM_STENCIL_FUNC_GREATER;
	case 6:
		return SCE_GXM_STENCIL_FUNC_NOT_EQUAL;
	case 7:
		return SCE_GXM_STENCIL_FUNC_GREATER_EQUAL;
	default:
		return SCE_GXM_STENCIL_FUNC_ALWAYS;
	}
}

static SceGxmStencilOp stencil_op(uint32_t op)
{
	switch (op) {
	case 2:
		return SCE_GXM_STENCIL_OP_ZERO;
	case 3:
		return SCE_GXM_STENCIL_OP_REPLACE;
	case 4:
		return SCE_GXM_STENCIL_OP_INCR;
	case 5:
		return SCE_GXM_STENCIL_OP_DECR;
	case 6:
		return SCE_GXM_STENCIL_OP_INVERT;
	case 7:
		return SCE_GXM_STENCIL_OP_INCR_WRAP;
	case 8:
		return SCE_GXM_STENCIL_OP_DECR_WRAP;
	default:
		return SCE_GXM_STENCIL_OP_KEEP;
	}
}

static void set_depth(const GfxDepthKey *dk, uint32_t sref)
{
	if (g_b.valid && !memcmp(dk, &g_b.depth, sizeof(*dk)) &&
	    sref == g_b.sref)
		return;
	sceGxmSetFrontDepthFunc(g_ctx, dk->zenable ? depth_func(dk->zfunc) :
						     SCE_GXM_DEPTH_FUNC_ALWAYS);
	sceGxmSetFrontDepthWriteEnable(g_ctx,
				       dk->zenable && dk->zwrite ?
					       SCE_GXM_DEPTH_WRITE_ENABLED :
					       SCE_GXM_DEPTH_WRITE_DISABLED);
	if (dk->stencil)
		sceGxmSetFrontStencilFunc(g_ctx, stencil_func(dk->sfunc),
					  stencil_op(dk->sfail),
					  stencil_op(dk->szfail),
					  stencil_op(dk->spass), dk->sread,
					  dk->swrite);
	else
		sceGxmSetFrontStencilFunc(g_ctx, SCE_GXM_STENCIL_FUNC_ALWAYS,
					  SCE_GXM_STENCIL_OP_KEEP,
					  SCE_GXM_STENCIL_OP_KEEP,
					  SCE_GXM_STENCIL_OP_KEEP, 0xFF, 0xFF);
	sceGxmSetFrontStencilRef(g_ctx, sref);
	g_b.depth = *dk;
	g_b.sref = sref;
}

/*
 * D3D's front faces are clockwise on screen, and so are the faces GXM's
 * CULL_CW drops. D3DCULL_CW is 2, D3DCULL_CCW 3.
 */
static void set_raster(int cull, int fill, int zbias)
{
	if (g_b.valid && cull == g_b.cull && fill == g_b.fill &&
	    zbias == g_b.zbias)
		return;
	sceGxmSetCullMode(g_ctx, cull == 2 ? SCE_GXM_CULL_CW :
				 cull == 3 ? SCE_GXM_CULL_CCW :
					     SCE_GXM_CULL_NONE);
	sceGxmSetFrontPolygonMode(
		g_ctx, fill == 2 ? SCE_GXM_POLYGON_MODE_TRIANGLE_LINE :
				   SCE_GXM_POLYGON_MODE_TRIANGLE_FILL);
	sceGxmSetFrontDepthBias(g_ctx, -zbias, -zbias);
	g_b.cull = cull;
	g_b.fill = fill;
	g_b.zbias = zbias;
}

/* A D3D viewport, and the pixels draws may touch (x0, y0, x1, y1). */
static void set_viewport(float x, float y, float w, float h, float zmin,
			 float zmax, const uint32_t clip[4])
{
	float v[6] = { x, y, w, h, zmin, zmax };

	if (!g_b.valid || memcmp(v, g_b.vp, sizeof(v))) {
		sceGxmSetViewport(g_ctx, x + w * 0.5f, w * 0.5f, y + h * 0.5f,
				  -h * 0.5f, (zmax + zmin) * 0.5f,
				  (zmax - zmin) * 0.5f);
		memcpy(g_b.vp, v, sizeof(v));
	}
	if (!g_b.valid || memcmp(clip, g_b.clip, sizeof(g_b.clip))) {
		sceGxmSetRegionClip(g_ctx, SCE_GXM_REGION_CLIP_OUTSIDE, clip[0],
				    clip[1], clip[2] - 1, clip[3] - 1);
		memcpy(g_b.clip, clip, sizeof(g_b.clip));
	}
}

static SceGxmTextureAddrMode address(uint32_t a, int pow2)
{
	if (!pow2)
		return SCE_GXM_TEXTURE_ADDR_CLAMP;
	switch (a) {
	case 2:
		return SCE_GXM_TEXTURE_ADDR_MIRROR;
	case 3:
	case 4:
		return SCE_GXM_TEXTURE_ADDR_CLAMP;
	case 5:
		return SCE_GXM_TEXTURE_ADDR_MIRROR_CLAMP;
	default:
		return SCE_GXM_TEXTURE_ADDR_REPEAT;
	}
}

/* Texture unit `unit` samples t as the stage's sampler says. */
static void bind_texture(int unit, GfxTex *t, const GfxSampler *s)
{
	SceGxmTexture tex = t->tex;
	SceGxmTextureFilter mag = s && s->mag >= 2 ?
					  SCE_GXM_TEXTURE_FILTER_LINEAR :
					  SCE_GXM_TEXTURE_FILTER_POINT;
	SceGxmTextureFilter min = s && s->min >= 2 ?
					  SCE_GXM_TEXTURE_FILTER_LINEAR :
					  SCE_GXM_TEXTURE_FILTER_POINT;

	if (t->levels > 1 && !(s && s->mip))
		sceGxmTextureSetMipmapCount(&tex, 0);
	sceGxmTextureSetMagFilter(&tex, mag);
	sceGxmTextureSetMinFilter(&tex, min);
	sceGxmTextureSetMipFilter(&tex,
				  s && s->mip >= 2 && t->levels > 1 ?
					  SCE_GXM_TEXTURE_MIP_FILTER_ENABLED :
					  SCE_GXM_TEXTURE_MIP_FILTER_DISABLED);
	sceGxmTextureSetUAddrMode(&tex, address(s ? s->addr_u : 3, t->pow2));
	sceGxmTextureSetVAddrMode(&tex, address(s ? s->addr_v : 3, t->pow2));
	sceGxmSetFragmentTexture(g_ctx, (unsigned int)unit, &tex);
}

/* --- drawing --- */
static void set_uniforms(const struct shader *sh, const GfxU *u, int fragment)
{
	void *buf = NULL;
	int err;

	if (!sh->nu)
		return;
	err = fragment ?
		      sceGxmReserveFragmentDefaultUniformBuffer(g_ctx, &buf) :
		      sceGxmReserveVertexDefaultUniformBuffer(g_ctx, &buf);
	if (err < 0 || !buf) {
		static int logged;

		if (!logged++)
			LOG("no room for a draw's uniforms (0x%x)\n",
			    (unsigned int)err);
		return;
	}
	for (int i = 0; i < sh->nu; ++i)
		sceGxmSetUniformDataF(buf, sh->u[i].param, 0, sh->u[i].count,
				      (const float *)u + sh->u[i].offset);
}

/* Index count for a D3D primitive count. */
static uint32_t index_count(uint32_t prim, uint32_t n)
{
	switch (prim) {
	case GFX_POINTLIST:
		return n;
	case GFX_LINELIST:
		return n * 2;
	case GFX_LINESTRIP:
		return n + 1;
	case GFX_TRIANGLELIST:
		return n * 3;
	case GFX_TRIANGLESTRIP:
	case GFX_TRIANGLEFAN:
		return n + 2;
	default:
		return 0;
	}
}

static uint32_t index_at(const GfxDraw *d, uint32_t i)
{
	if (!d->indices)
		return d->vertex_start + i;
	if (d->index_size == 2)
		return ((const uint16_t *)d->indices)[i];
	return ((const uint32_t *)d->indices)[i];
}

static void draw_encode(const GfxDraw *d)
{
	struct shader *vs, *fs;
	struct vprog *vp;
	SceGxmFragmentProgram *fp;
	SceGxmPrimitiveType prim;
	GfxDepthKey dk;
	const void *idx;
	uint32_t n = index_count(d->prim, d->count), clip[4], tw, th;
	int wide = d->indices ? d->index_size == 4 : 0;
	int err;
	float x, y, w, h, zmin, zmax;

	if (!n || !scene_begin())
		return;
	vs = vshader_get(d);
	fs = fshader_get(d);
	if (!vs || !fs)
		return;
	vp = vprog_get(vs, d);
	fp = fprog_get(fs, vs, &d->pipe, g_color->x8);
	if (!vp || !fp)
		return;

	/* The viewport, and the scissor inside the target. */
	tw = g_color->w, th = g_color->h;
	memcpy(&zmin, &d->vp[4], 4);
	memcpy(&zmax, &d->vp[5], 4);
	x = (float)d->vp[0], y = (float)d->vp[1];
	w = (float)d->vp[2], h = (float)d->vp[3];
	clip[0] = clip[1] = 0, clip[2] = tw, clip[3] = th;
	if (d->scissor[2] > 0) {
		int32_t x1 = d->scissor[0] + d->scissor[2];
		int32_t y1 = d->scissor[1] + d->scissor[3];

		clip[0] = d->scissor[0] < 0 ? 0 : (uint32_t)d->scissor[0];
		clip[1] = d->scissor[1] < 0 ? 0 : (uint32_t)d->scissor[1];
		if (x1 < (int32_t)tw)
			clip[2] = x1 < 0 ? 0 : (uint32_t)x1;
		if (y1 < (int32_t)th)
			clip[3] = y1 < 0 ? 0 : (uint32_t)y1;
		if (clip[2] <= clip[0] || clip[3] <= clip[1])
			return;
	}

	/* Indices. Line strips become lists. */
	switch (d->prim) {
	case GFX_POINTLIST:
		prim = SCE_GXM_PRIMITIVE_POINTS;
		break;
	case GFX_LINELIST:
	case GFX_LINESTRIP:
		prim = SCE_GXM_PRIMITIVE_LINES;
		break;
	case GFX_TRIANGLESTRIP:
		prim = SCE_GXM_PRIMITIVE_TRIANGLE_STRIP;
		break;
	case GFX_TRIANGLEFAN:
		prim = SCE_GXM_PRIMITIVE_TRIANGLE_FAN;
		break;
	default:
		prim = SCE_GXM_PRIMITIVE_TRIANGLES;
		break;
	}
	if (d->prim == GFX_LINESTRIP) {
		void *p = ring_alloc(d->count * 2 * 4);

		if (!p || (!wide && !d->indices &&
			   d->vertex_start + d->count > 0xFFFF))
			return;
		for (uint32_t i = 0; i < d->count * 2; ++i) {
			uint32_t v = index_at(d, (i + 1) / 2);

			if (wide)
				((uint32_t *)p)[i] = v;
			else
				((uint16_t *)p)[i] = (uint16_t)v;
		}
		idx = p;
		n = d->count * 2;
	} else if (d->ibuf && d->ibuf->mem) {
		idx = d->ibuf->mem + d->ibuf_off;
		d->ibuf->used_frame = g_frame + 1;
	} else if (d->indices) {
		void *p = ring_alloc(n * d->index_size);

		if (!p)
			return;
		memcpy(p, d->indices, (size_t)n * d->index_size);
		idx = p;
	} else {
		uint16_t *p = ring_alloc(n * 2);

		if (!p || d->vertex_start + n > 0xFFFF)
			return;
		for (uint32_t i = 0; i < n; ++i)
			p[i] = (uint16_t)(d->vertex_start + i);
		idx = p;
	}
	EARLY(4, "draw: prim %u, %u indices, %d streams\n",
	      (unsigned int)d->prim, (unsigned int)n, vp->nstreams);
	sceGxmSetVertexProgram(g_ctx, vp->prog);
	sceGxmSetFragmentProgram(g_ctx, fp);

	memset(&dk, 0, sizeof(dk));
	if (g_scene_ds) {
		dk = d->depth;
		if (!g_scene_ds->has_stencil)
			dk.stencil = 0;
		if (!dk.stencil)
			dk.sfail = dk.szfail = dk.spass = dk.sfunc = dk.sread =
				dk.swrite = 0;
		memset(dk.pad, 0, sizeof(dk.pad));
	}
	set_depth(&dk, d->stencil_ref);
	set_raster(d->cull, d->fill == 2 ? 2 : 3, g_scene_ds ? d->zbias : 0);
	set_viewport(x, y, w, h, zmin, zmax, clip);
	g_b.valid = 1;

	set_uniforms(vs, &d->u, 0);
	set_uniforms(fs, &d->u, 1);

	for (int i = 0; i < 8; ++i) {
		GfxTex *t = d->tex[i];
		int want = d->fs.prog || i < d->fs.nstages ? d->fs.st[i].tex :
							     0;

		if (fs->unit[i] < 0)
			continue;
		/* None bound, the wrong kind, or the target itself: white. */
		if (!want || !t || !t->mem || t == g_color ||
		    t->use == GFX_USE_DEPTH ||
		    (want == 2) != (t->type == GFX_TEX_CUBE)) {
			bind_texture(fs->unit[i], g_white, NULL);
			continue;
		}
		bind_texture(fs->unit[i], t, &d->samp[i]);
	}

	for (int i = 0; i < vp->nstreams; ++i) {
		int s = vp->d3d_stream[i];
		const uint8_t *base = NULL;

		if (d->buf[s] && d->buf[s]->mem) {
			base = d->buf[s]->mem + d->buf_off[s];
			d->buf[s]->used_frame = g_frame + 1;
		} else if (d->data[s] && d->size[s]) {
			uint8_t *p = ring_alloc(d->size[s] + 16);

			if (!p)
				return;
			memcpy(p, d->data[s], d->size[s]);
			base = p;
		}
		if (!base)
			return;
		/* Index i is vertex (i + vofs) of the stream. */
		sceGxmSetVertexStream(g_ctx, (unsigned int)i,
				      base + (ptrdiff_t)d->u.vofs *
						      d->u.stride[s]);
	}

	err = sceGxmDraw(g_ctx, prim,
			 wide ? SCE_GXM_INDEX_FORMAT_U32 :
				SCE_GXM_INDEX_FORMAT_U16,
			 idx, n);
	if (err < 0) {
		EARLY(8, "sceGxmDraw: 0x%x\n", (unsigned int)err);
		g_failures++;
	}
}

void gfx_draw(const GfxDraw *d)
{
	uint64_t t0;

	if (!g_ready || !d->count)
		return;
	t0 = g_stats ? gfx_now_ns() : 0;
	draw_encode(d);
	g_prof.draws++;
	g_prof.by[g_prof.cur].draws++;
	if (g_stats)
		g_prof.draw_ns += gfx_now_ns() - t0;
}

/* --- characters (host/scene.c, FFXI_SCENE_CHARS=1) --- */
/*
 * The GPU skins each mesh from the game's bone palette, so the game's
 * thread does not. One pair of programs draws every character
 * (gfx_gxm_chars.h): two bones a vertex, the actor's four lights per
 * vertex, the game's two texture stages, its alpha test and fog. No
 * blending and no culling, depth test and write.
 *
 * A draw's state and its skeleton go in the vertex program's default
 * uniform buffer. It is filled again only when the state, the skeleton or
 * the mirror flag changes. Environment-mapped meshes stay the game's.
 */
struct chars {
	int state; /* 0 not made, 1 ready, -1 failed */
	struct shader *vs, *fs;
	SceGxmVertexProgram *vp[2]; /* 16-bit and 32-bit indices */
	const SceGxmProgramParameter *u_c, *u_f;
	uint32_t bones_at, bones_n; /* the palette now in u */
	float u[GXM_CH_FLOATS];
};
static struct chars g_ch;

static SceGxmVertexProgram *chars_vprog(int wide)
{
	static const struct {
		const char *name;
		uint8_t stream, offset, format, count;
	} el[] = {
		{ "a_pa", 0, offsetof(GfxCharVertex, a),
		  SCE_GXM_ATTRIBUTE_FORMAT_F32, 4 },
		{ "a_pb", 0, offsetof(GfxCharVertex, b),
		  SCE_GXM_ATTRIBUTE_FORMAT_F32, 4 },
		{ "a_na", 0, offsetof(GfxCharVertex, na),
		  SCE_GXM_ATTRIBUTE_FORMAT_F32, 3 },
		{ "a_nb", 0, offsetof(GfxCharVertex, nb),
		  SCE_GXM_ATTRIBUTE_FORMAT_F32, 3 },
		{ "a_bone", 0, offsetof(GfxCharVertex, bones),
		  SCE_GXM_ATTRIBUTE_FORMAT_U8, 4 },
		{ "a_mir", 0, offsetof(GfxCharVertex, mirror),
		  SCE_GXM_ATTRIBUTE_FORMAT_U8, 1 },
		{ "a_uv", 1, 0, SCE_GXM_ATTRIBUTE_FORMAT_F32, 2 },
	};
	SceGxmVertexAttribute attr[7];
	SceGxmVertexStream stream[2];
	SceGxmVertexProgram *vp = NULL;
	uint16_t source = wide ? SCE_GXM_INDEX_SOURCE_INDEX_32BIT :
				 SCE_GXM_INDEX_SOURCE_INDEX_16BIT;
	int err;

	for (int i = 0; i < 7; ++i) {
		const SceGxmProgramParameter *p =
			sceGxmProgramFindParameterByName(g_ch.vs->gxp,
							 el[i].name);

		if (!p) {
			LOG("characters: the vertex program has no %s\n",
			    el[i].name);
			return NULL;
		}
		attr[i].streamIndex = el[i].stream;
		attr[i].offset = el[i].offset;
		attr[i].format = el[i].format;
		attr[i].componentCount = el[i].count;
		attr[i].regIndex =
			(uint16_t)sceGxmProgramParameterGetResourceIndex(p);
	}
	stream[0].stride = sizeof(GfxCharVertex);
	stream[0].indexSource = source;
	stream[1].stride = 8;
	stream[1].indexSource = source;
	err = sceGxmShaderPatcherCreateVertexProgram(g_patcher, g_ch.vs->id,
						     attr, 7, stream, 2, &vp);
	if (err < 0) {
		LOG("characters: sceGxmShaderPatcherCreateVertexProgram: 0x%x\n",
		    (unsigned int)err);
		return NULL;
	}
	return vp;
}

/* Compiles the programs at the first batch, or reads them from the card. */
static int chars_ready(void)
{
	if (g_ch.state)
		return g_ch.state > 0;
	g_ch.state = -1;
	g_ch.vs = shader_make(GXM_CHARS_VS, 0);
	g_ch.fs = shader_make(GXM_CHARS_FS, 1);
	if (g_ch.vs && g_ch.fs) {
		g_ch.u_c =
			sceGxmProgramFindParameterByName(g_ch.vs->gxp, "u_c");
		g_ch.u_f =
			sceGxmProgramFindParameterByName(g_ch.fs->gxp, "u_f");
		g_ch.vp[0] = chars_vprog(0);
		g_ch.vp[1] = chars_vprog(1);
	}
	if (g_ch.u_c && g_ch.u_f && g_ch.vp[0] && g_ch.vp[1] &&
	    g_ch.fs->unit[0] >= 0 &&
	    sceGxmProgramParameterGetArraySize(g_ch.u_c) * 4 == GXM_CH_FLOATS) {
		g_ch.state = 1;
		LOG("characters: programs ready, the GPU skins them\n");
	} else {
		g_failures++;
		LOG("characters: the programs failed, so characters are not drawn. Take FFXI_SCENE_CHARS=1 out of run.args.\n");
	}
	return g_ch.state > 0;
}

/*
 * How many bones item i's skeleton has. Palettes follow each other in the
 * frame in item order, so the next one starts where this one ends.
 */
static uint32_t chars_bone_count(const GfxCharFrame *f, uint32_t i)
{
	uint32_t at = f->item[i].palette, n = f->nbones - at;

	for (uint32_t k = i + 1; k < f->nitem; ++k)
		if (f->item[k].palette != at) {
			if (f->item[k].palette > at &&
			    f->item[k].palette - at < n)
				n = f->item[k].palette - at;
			break;
		}
	return n < GXM_CH_BONES ? n : GXM_CH_BONES;
}

/* Fills both programs' uniforms for the draws that follow. */
static int chars_uniforms(const GfxCharFrame *f, const GfxCharItem *it,
			  uint32_t nbones, int mirrored)
{
	const GfxCharState *s = &f->state[it->state];
	uint32_t count = (GXM_CH_HEAD + 3 * nbones) * 4;
	float uf[12];
	void *vbuf = NULL, *fbuf = NULL;

	if (sceGxmReserveVertexDefaultUniformBuffer(g_ctx, &vbuf) < 0 ||
	    sceGxmReserveFragmentDefaultUniformBuffer(g_ctx, &fbuf) < 0 ||
	    !vbuf || !fbuf)
		return 0;
	gxm_ch_head(g_ch.u, s, f->pixel, mirrored);
	if (g_ch.bones_at != it->palette || g_ch.bones_n < nbones) {
		gxm_ch_bones(g_ch.u, f->palette + 16u * it->palette, nbones);
		g_ch.bones_at = it->palette;
		g_ch.bones_n = nbones;
	}
	sceGxmSetUniformDataF(vbuf, g_ch.u_c, 0, count, g_ch.u);
	gxm_ch_frag(uf, s, f->alpha_ref);
	sceGxmSetUniformDataF(fbuf, g_ch.u_f, 0, 12, uf);
	g_prof.ch_sets++;
	g_prof.ch_bytes += count * 4 + sizeof(uf);
	return 1;
}

static int chars_drawable(const GfxCharItem *it)
{
	uint32_t n = index_count(it->prim, it->count);

	return n && it->vb && it->vb->mem && it->uv && it->uv->mem && it->ib &&
	       it->ib->mem && it->tex && it->tex->mem &&
	       it->tex->type == GFX_TEX_2D && it->tex->use != GFX_USE_DEPTH &&
	       (it->index_size == 2 || it->index_size == 4) &&
	       (uint64_t)(it->first + n) * it->index_size <= it->ib->size;
}

static void chars_item(const GfxCharItem *it)
{
	int err;

	bind_texture(g_ch.fs->unit[0], it->tex == g_color ? g_white : it->tex,
		     &it->samp);
	sceGxmSetVertexStream(g_ctx, 0, it->vb->mem);
	sceGxmSetVertexStream(g_ctx, 1, it->uv->mem);
	it->vb->used_frame = it->uv->used_frame = it->ib->used_frame =
		g_frame + 1;
	err = sceGxmDraw(g_ctx,
			 it->prim == GFX_TRIANGLESTRIP ?
				 SCE_GXM_PRIMITIVE_TRIANGLE_STRIP :
				 SCE_GXM_PRIMITIVE_TRIANGLES,
			 it->index_size == 4 ? SCE_GXM_INDEX_FORMAT_U32 :
					       SCE_GXM_INDEX_FORMAT_U16,
			 it->ib->mem + (size_t)it->first * it->index_size,
			 index_count(it->prim, it->count));
	if (err < 0) {
		EARLY(8, "characters: sceGxmDraw: 0x%x\n", (unsigned int)err);
		g_failures++;
	}
	g_prof.ch_draws++;
}

/* Items i up to j share a state, a skeleton and an index width. */
static int chars_run(const GfxCharFrame *f, uint32_t i, uint32_t j)
{
	uint32_t nbones = chars_bone_count(f, i);

	/* The plain copies, then the mirrored ones: two uniform sets. */
	for (int mirrored = 0; mirrored < 2; ++mirrored) {
		int set = 0;

		for (uint32_t k = i; k < j; ++k) {
			const GfxCharItem *it = &f->item[k];

			if ((it->mirror != 0) != mirrored ||
			    !chars_drawable(it))
				continue;
			if (!set && !chars_uniforms(f, it, nbones, mirrored))
				return 0;
			set = 1;
			chars_item(it);
		}
	}
	return 1;
}

int gfx_chars_draw(const GfxCharFrame *f)
{
	SceGxmFragmentProgram *fp;
	GfxDepthKey dk;
	uint64_t t0;
	uint32_t clip[4], drawn0 = (uint32_t)g_prof.ch_draws;
	float zmin, zmax;
	int wide = -1;

	if (!g_ready || !f->nitem || !f->nbones || f->mask)
		return 0;
	t0 = gfx_now_ns();
	if (!chars_ready() || !scene_begin())
		return 0;
	fp = fprog_get(g_ch.fs, g_ch.vs, NULL, g_color->x8);
	if (!fp)
		return 0;
	sceGxmSetFragmentProgram(g_ctx, fp);

	memset(&dk, 0, sizeof(dk));
	if (g_scene_ds) {
		dk.zenable = dk.zwrite = 1;
		dk.zfunc = 4; /* D3DCMP_LESSEQUAL */
	}
	set_depth(&dk, 0);
	set_raster(1, 3, 0);
	memcpy(&zmin, &f->vp[4], 4);
	memcpy(&zmax, &f->vp[5], 4);
	clip[0] = clip[1] = 0;
	clip[2] = g_color->w;
	clip[3] = g_color->h;
	set_viewport((float)f->vp[0], (float)f->vp[1], (float)f->vp[2],
		     (float)f->vp[3], zmin, zmax, clip);
	g_b.valid = 1;

	g_ch.bones_at = ~0u;
	for (uint32_t i = 0, j; i < f->nitem; i = j) {
		const GfxCharItem *it = &f->item[i];
		int w = it->index_size == 4;

		for (j = i + 1; j < f->nitem; ++j)
			if (f->item[j].state != it->state ||
			    f->item[j].palette != it->palette ||
			    (f->item[j].index_size == 4) != w)
				break;
		if (it->state >= f->nstate || it->palette >= f->nbones)
			continue;
		/* Uniforms are reserved for the program that is set. */
		if (w != wide) {
			sceGxmSetVertexProgram(g_ctx, g_ch.vp[w]);
			wide = w;
		}
		if (!chars_run(f, i, j)) {
			EARLY(4,
			      "characters: no room for uniforms, %u of %u items left out\n",
			      (unsigned int)(f->nitem - i),
			      (unsigned int)f->nitem);
			g_failures++;
			break;
		}
	}
	g_prof.ch_items += f->nitem;
	g_prof.ch_ns += gfx_now_ns() - t0;
	return (uint32_t)g_prof.ch_draws != drawn0;
}

/* The game draws environment-mapped meshes itself. */
int gfx_chars_env(void)
{
	return 0;
}

/* --- clears --- */
/* A quad per rectangle, writing what flags say. */
static void clear_drawn(const int32_t *r, uint32_t n, uint32_t flags,
			const float color[4], float z, uint32_t stencil)
{
	float w = (float)g_color->w, h = (float)g_color->h;
	float gz = z * 2.0f - 1.0f;
	uint32_t whole[4] = { 0, 0, g_color->w, g_color->h };
	GfxDepthKey dk;

	sceGxmSetVertexProgram(g_ctx, g_clear_vp);
	sceGxmSetFragmentProgram(g_ctx, g_clear_fp);
	sceGxmSetVertexStream(g_ctx, 0, g_quad);
	g_b.valid = 0;
	set_viewport(0, 0, w, h, 0, 1, whole);
	set_raster(1, 3, 0);
	/* The depth test always passes; the stencil is replaced. */
	memset(&dk, 0, sizeof(dk));
	dk.zenable = 1;
	dk.zfunc = 8;
	dk.zwrite = (flags & 2) != 0;
	if (flags & 4) {
		dk.stencil = 1;
		dk.sfunc = 8;
		dk.sfail = dk.szfail = dk.spass = 3;
		dk.sread = dk.swrite = 0xFF;
	}
	set_depth(&dk, stencil);
	if (!(flags & 1))
		sceGxmSetFrontFragmentProgramEnable(
			g_ctx, SCE_GXM_FRAGMENT_PROGRAM_DISABLED);
	for (uint32_t i = 0; i < n; ++i) {
		float rect[4] = { (float)r[4 * i] / w * 2.0f - 1.0f,
				  1.0f - (float)r[4 * i + 1] / h * 2.0f,
				  (float)r[4 * i + 2] / w * 2.0f - 1.0f,
				  1.0f - (float)r[4 * i + 3] / h * 2.0f };
		void *vbuf = NULL, *fbuf = NULL;

		if (sceGxmReserveVertexDefaultUniformBuffer(g_ctx, &vbuf) < 0 ||
		    sceGxmReserveFragmentDefaultUniformBuffer(g_ctx, &fbuf) < 0)
			break;
		sceGxmSetUniformDataF(vbuf, g_clear_rect, 0, 4, rect);
		sceGxmSetUniformDataF(vbuf, g_clear_z, 0, 1, &gz);
		sceGxmSetUniformDataF(fbuf, g_clear_color, 0, 4, color);
		sceGxmDraw(g_ctx, SCE_GXM_PRIMITIVE_TRIANGLE_STRIP,
			   SCE_GXM_INDEX_FORMAT_U16, g_quad_idx, 4);
	}
	if (!(flags & 1))
		sceGxmSetFrontFragmentProgramEnable(
			g_ctx, SCE_GXM_FRAGMENT_PROGRAM_ENABLED);
	g_b.valid = 0;
}

void gfx_clear(uint32_t nrects, const int32_t *rects, uint32_t flags,
	       uint32_t color, float z, uint32_t stencil, const uint32_t vp[6])
{
	float c[4] = { ((color >> 16) & 255) / 255.0f,
		       ((color >> 8) & 255) / 255.0f, (color & 255) / 255.0f,
		       (color >> 24) / 255.0f };
	int32_t stack[16 * 4], *r = stack;
	int32_t vx0, vy0, vx1, vy1, w, h;
	GfxTex *ds = g_depth;
	uint32_t n = 0;
	int whole;

	if (!g_ready || !g_color || !g_color->rt)
		return;
	w = (int32_t)g_color->w, h = (int32_t)g_color->h;
	if (ds && (ds->w < g_color->w || ds->h < g_color->h))
		ds = NULL;
	if (!ds)
		flags &= 1;
	else if (!ds->has_stencil)
		flags &= ~4u;
	if (!flags)
		return;
	vx0 = (int32_t)vp[0], vy0 = (int32_t)vp[1];
	vx1 = vx0 + (int32_t)vp[2], vy1 = vy0 + (int32_t)vp[3];
	whole = !nrects && vx0 <= 0 && vy0 <= 0 && vx1 >= w && vy1 >= h;
	/*
	 * A whole depth clear before the scene's first draw: the surface
	 * starts from that value instead of loading what it held.
	 */
	if (whole && !g_scene && (flags & 2) &&
	    ((flags & 4) || !ds->has_stencil)) {
		ds->bg_pending = 1;
		ds->bg_z = z;
		ds->bg_stencil = stencil;
		flags &= 1;
		if (!flags)
			return;
	}
	if (!scene_begin())
		return;
	if (!nrects) {
		static int32_t all[4];

		all[0] = vx0, all[1] = vy0, all[2] = vx1, all[3] = vy1;
		rects = all, nrects = 1;
	}
	if (nrects > 16)
		r = malloc(sizeof(int32_t) * 4 * nrects);
	if (!r)
		return;
	for (uint32_t i = 0; i < nrects; ++i) {
		int32_t x0 = rects[4 * i] > vx0 ? rects[4 * i] : vx0;
		int32_t y0 = rects[4 * i + 1] > vy0 ? rects[4 * i + 1] : vy0;
		int32_t x1 = rects[4 * i + 2] < vx1 ? rects[4 * i + 2] : vx1;
		int32_t y1 = rects[4 * i + 3] < vy1 ? rects[4 * i + 3] : vy1;

		x1 = x1 < w ? x1 : w, y1 = y1 < h ? y1 : h;
		x0 = x0 > 0 ? x0 : 0, y0 = y0 > 0 ? y0 : 0;
		if (x1 <= x0 || y1 <= y0)
			continue;
		r[4 * n] = x0, r[4 * n + 1] = y0;
		r[4 * n + 2] = x1, r[4 * n + 3] = y1;
		n++;
	}
	if (n)
		clear_drawn(r, n, flags, c, z, stencil);
	if (r != stack)
		free(r);
}

/* --- present --- */
/*
 * The system keyboard (platforms/vita/vita_ime.c) draws itself over the
 * frame here. It needs a depth buffer of the screen's size, kept only
 * while the keyboard is up.
 */
static void dialog_draw(void)
{
	static void *depth;
	SceCommonDialogUpdateParam p;

	if (!vita_keyboard_shown()) {
		gmem_free_later(depth);
		depth = NULL;
		return;
	}
	if (!depth)
		depth = gmem_alloc(4 * ALIGN_UP(DISPLAY_W, SCE_GXM_TILE_SIZEX) *
				   ALIGN_UP(DISPLAY_H, SCE_GXM_TILE_SIZEY));
	if (!depth) {
		LOG("no memory to draw the keyboard\n");
		sceImeDialogAbort();
		return;
	}
	memset(&p, 0, sizeof(p));
	p.renderTarget.colorFormat = SCE_GXM_COLOR_FORMAT_A8B8G8R8;
	p.renderTarget.surfaceType = SCE_GXM_COLOR_SURFACE_LINEAR;
	p.renderTarget.width = DISPLAY_W;
	p.renderTarget.height = DISPLAY_H;
	p.renderTarget.strideInPixels = DISPLAY_STRIDE;
	p.renderTarget.colorSurfaceData = g_disp_mem[g_back];
	p.renderTarget.depthSurfaceData = depth;
	p.displaySyncObject = g_disp_sync[g_back];
	sceCommonDialogUpdate(&p);
}

void gfx_present(GfxTex *bb)
{
	uint64_t t0 = gfx_now_ns();
	struct display_data data;
	uint32_t whole[4] = { 0, 0, DISPLAY_W, DISPLAY_H };
	GfxDepthKey dk;

	if (!g_ready)
		return;
	scene_end();
	if (bb && bb->mem && bb->use != GFX_USE_DEPTH &&
	    sceGxmBeginScene(g_ctx, 0, g_disp_rt, NULL, NULL,
			     g_disp_sync[g_back], &g_disp_surf[g_back],
			     &g_no_ds) >= 0) {
		GfxSampler samp;

		memset(&samp, 0, sizeof(samp));
		samp.addr_u = samp.addr_v = 3;
		/* Stretched only when the game's buffer is another size. */
		samp.mag = samp.min =
			bb->w == DISPLAY_W && bb->h == DISPLAY_H ? 1 : 2;
		g_b.valid = 0;
		sceGxmSetVertexProgram(g_ctx, g_present_vp);
		sceGxmSetFragmentProgram(g_ctx, g_present_fp);
		sceGxmSetVertexStream(g_ctx, 0, g_quad);
		set_viewport(0, 0, (float)DISPLAY_W, (float)DISPLAY_H, 0, 1,
			     whole);
		set_raster(1, 3, 0);
		memset(&dk, 0, sizeof(dk));
		set_depth(&dk, 0);
		if (g_present_fs->unit[0] >= 0)
			bind_texture(g_present_fs->unit[0], bb, &samp);
		sceGxmDraw(g_ctx, SCE_GXM_PRIMITIVE_TRIANGLE_STRIP,
			   SCE_GXM_INDEX_FORMAT_U16, g_quad_idx, 4);
		sceGxmEndScene(g_ctx, NULL, NULL);
		g_b.valid = 0;
		g_prof.scenes++;
	}
	EARLY(3, "present %u, back buffer %ux%u\n", (unsigned int)g_frame,
	      bb ? (unsigned int)bb->w : 0, bb ? (unsigned int)bb->h : 0);
	dialog_draw();
	data.addr = g_disp_mem[g_back];
	sceGxmDisplayQueueAddEntry(g_disp_sync[g_front], g_disp_sync[g_back],
				   &data);
	EARLY(3, "presented\n");
	g_front = g_back;
	g_back ^= 1;
	g_frame++;
	g_ring_at = 0;
	trash_collect();
	if (g_stats)
		prof_frame(t0);
}

void gfx_finish(void)
{
	if (!g_ready)
		return;
	scene_end();
	sceGxmFinish(g_ctx);
}

void gfx_resize(uint32_t w, uint32_t h)
{
	(void)w, (void)h;
}

/* --- start-up --- */
uint64_t gfx_window_flags(void)
{
	return 0;
}

#define STEP(name) LOG("init: %s\n", name)

int gfx_init(void *sdl_window, int vsync)
{
	const char *prof = getenv("FFXI_PROFILE");
	SceGxmInitializeParams ip;
	SceGxmContextParams cp;
	SceGxmShaderPatcherParams pp;
	SceGxmRenderTargetParams rp;
	unsigned int usse_off = 0;
	int err;

	(void)sdl_window;
	if (g_ready)
		return 1;
	if (g_ctx)
		return 0;
	gfx_profiling = prof && prof[0] && prof[0] != '0';
	prof = getenv("FFXI_GXM_STATS");
	g_stats = gfx_profiling || (prof && prof[0] && prof[0] != '0');
	g_vsync = vsync;

	STEP("sceGxmInitialize");
	memset(&ip, 0, sizeof(ip));
	ip.displayQueueMaxPendingCount = 1;
	ip.displayQueueCallback = display_callback;
	ip.displayQueueCallbackDataSize = sizeof(struct display_data);
	ip.parameterBufferSize = SCE_GXM_DEFAULT_PARAMETER_BUFFER_SIZE;
	err = sceGxmInitialize(&ip);
	if (err < 0) {
		LOG("sceGxmInitialize: 0x%x\n", (unsigned int)err);
		return 0;
	}

	STEP("context");
	memset(&cp, 0, sizeof(cp));
	cp.hostMemSize = SCE_GXM_MINIMUM_CONTEXT_HOST_MEM_SIZE;
	cp.hostMem = malloc(cp.hostMemSize);
	cp.vdmRingBufferMemSize = 1 * MB;
	cp.vertexRingBufferMemSize = 4 * MB;
	cp.fragmentRingBufferMemSize = 2 * MB;
	cp.fragmentUsseRingBufferMemSize = 64 * 1024;
	cp.vdmRingBufferMem =
		block_alloc("xi_vdm", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
			    cp.vdmRingBufferMemSize);
	cp.vertexRingBufferMem = block_alloc(
		"xi_vring", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
		cp.vertexRingBufferMemSize);
	cp.fragmentRingBufferMem = block_alloc(
		"xi_fring", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
		cp.fragmentRingBufferMemSize);
	cp.fragmentUsseRingBufferMem = block_alloc(
		"xi_fusse", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
		cp.fragmentUsseRingBufferMemSize);
	if (!cp.hostMem || !cp.vdmRingBufferMem || !cp.vertexRingBufferMem ||
	    !cp.fragmentRingBufferMem || !cp.fragmentUsseRingBufferMem) {
		LOG("no memory for the context's buffers\n");
		return 0;
	}
	err = sceGxmMapMemory(cp.vdmRingBufferMem, cp.vdmRingBufferMemSize,
			      SCE_GXM_MEMORY_ATTRIB_READ);
	if (err >= 0)
		err = sceGxmMapMemory(cp.vertexRingBufferMem,
				      cp.vertexRingBufferMemSize,
				      SCE_GXM_MEMORY_ATTRIB_READ);
	if (err >= 0)
		err = sceGxmMapMemory(cp.fragmentRingBufferMem,
				      cp.fragmentRingBufferMemSize,
				      SCE_GXM_MEMORY_ATTRIB_READ);
	if (err >= 0)
		err = sceGxmMapFragmentUsseMemory(
			cp.fragmentUsseRingBufferMem,
			cp.fragmentUsseRingBufferMemSize, &usse_off);
	cp.fragmentUsseRingBufferOffset = usse_off;
	if (err >= 0)
		err = sceGxmCreateContext(&cp, &g_ctx);
	if (err < 0) {
		LOG("context: 0x%x\n", (unsigned int)err);
		g_ctx = NULL;
		return 0;
	}

	STEP("shader patcher");
	memset(&pp, 0, sizeof(pp));
	pp.hostAllocCallback = patcher_alloc;
	pp.hostFreeCallback = patcher_free;
	pp.bufferMemSize = 1 * MB;
	pp.vertexUsseMemSize = 1 * MB;
	pp.fragmentUsseMemSize = 2 * MB;
	pp.bufferMem = block_alloc("xi_patch",
				   SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
				   pp.bufferMemSize);
	pp.vertexUsseMem = block_alloc("xi_pvusse",
				       SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
				       pp.vertexUsseMemSize);
	pp.fragmentUsseMem = block_alloc(
		"xi_pfusse", SCE_KERNEL_MEMBLOCK_TYPE_USER_RW_UNCACHE,
		pp.fragmentUsseMemSize);
	if (!pp.bufferMem || !pp.vertexUsseMem || !pp.fragmentUsseMem) {
		LOG("no memory for the shader patcher\n");
		return 0;
	}
	err = sceGxmMapMemory(pp.bufferMem, pp.bufferMemSize,
			      SCE_GXM_MEMORY_ATTRIB_RW);
	if (err >= 0)
		err = sceGxmMapVertexUsseMemory(pp.vertexUsseMem,
						pp.vertexUsseMemSize,
						&pp.vertexUsseOffset);
	if (err >= 0)
		err = sceGxmMapFragmentUsseMemory(pp.fragmentUsseMem,
						  pp.fragmentUsseMemSize,
						  &pp.fragmentUsseOffset);
	if (err >= 0)
		err = sceGxmShaderPatcherCreate(&pp, &g_patcher);
	if (err < 0) {
		LOG("shader patcher: 0x%x\n", (unsigned int)err);
		return 0;
	}

	STEP("display buffers");
	memset(&rp, 0, sizeof(rp));
	rp.width = DISPLAY_W;
	rp.height = DISPLAY_H;
	rp.scenesPerFrame = 1;
	rp.multisampleMode = SCE_GXM_MULTISAMPLE_NONE;
	rp.driverMemBlock = -1;
	err = sceGxmCreateRenderTarget(&rp, &g_disp_rt);
	for (int i = 0; i < 2 && err >= 0; ++i) {
		uint32_t size = 4 * DISPLAY_STRIDE * DISPLAY_H;

		g_disp_mem[i] = block_alloc(
			"xi_display", SCE_KERNEL_MEMBLOCK_TYPE_USER_CDRAM_RW,
			size);
		if (!g_disp_mem[i]) {
			LOG("no memory for a display buffer\n");
			return 0;
		}
		memset(g_disp_mem[i], 0, size);
		err = sceGxmMapMemory(g_disp_mem[i],
				      ALIGN_UP(size, 256u * 1024u),
				      SCE_GXM_MEMORY_ATTRIB_RW);
		if (err >= 0)
			err = sceGxmColorSurfaceInit(
				&g_disp_surf[i], SCE_GXM_COLOR_FORMAT_A8B8G8R8,
				SCE_GXM_COLOR_SURFACE_LINEAR,
				SCE_GXM_COLOR_SURFACE_SCALE_NONE,
				SCE_GXM_OUTPUT_REGISTER_SIZE_32BIT, DISPLAY_W,
				DISPLAY_H, DISPLAY_STRIDE, g_disp_mem[i]);
		if (err >= 0)
			err = sceGxmSyncObjectCreate(&g_disp_sync[i]);
	}
	if (err >= 0)
		err = sceGxmDepthStencilSurfaceInitDisabled(&g_no_ds);
	if (err < 0) {
		LOG("display buffers: 0x%x\n", (unsigned int)err);
		return 0;
	}

	STEP("frame rings");
	g_ring[0] = gmem_alloc(RING_SIZE);
	g_ring[1] = gmem_alloc(RING_SIZE);
	if (!g_ring[0] || !g_ring[1])
		return 0;

	STEP("device programs");
	sceIoMkdir(CACHE_DIR, 0777);
	if (!make_util()) {
		LOG("the device's own programs failed: nothing is drawn\n");
		return 0;
	}

	STEP("white texture");
	g_ready = 1;
	g_white = gfx_tex_create(GFX_TEX_2D, 21, 8, 8, 1, GFX_USE_SAMPLE);
	if (!g_white) {
		g_ready = 0;
		return 0;
	}
	memset(g_white->mem, 255, g_white->face_size);

	LOG("ready: %ux%u, %u MB of pools\n", DISPLAY_W, DISPLAY_H,
	    (unsigned int)(g_pool_bytes / MB));
	return 1;
}

/* --- what this device does not have --- */
void gfx_scene_done(GfxTex *color, const GfxScene *s)
{
	(void)color, (void)s;
}

void gfx_fx_set(const char *key, float v)
{
	(void)key, (void)v;
}

void gfx_fx_default(const char *key, float v)
{
	(void)key, (void)v;
}

float gfx_fx_get(const char *key)
{
	return (void)key, 0.0f;
}

void gfx_set_focus(const float *pos)
{
	(void)pos;
}

void gfx_set_moghouse(int in)
{
	(void)in;
}

int gfx_sun_shadows_shown(void)
{
	return 0;
}

int gfx_sun_shadows_on(void)
{
	return 0;
}

void gfx_set_sun_shadows_unseen(int unseen)
{
	(void)unseen;
}

float gfx_sun_prime(float *center)
{
	(void)center;
	return 0.0f;
}

int gfx_rt_supported(void)
{
	return 0;
}

int gfx_sdf_supported(void)
{
	return 0;
}

int gfx_world_supported(void)
{
	return 0;
}

int gfx_world_draw(const GfxWorldFrame *f)
{
	(void)f;
	return 0;
}

void gfx_world_time(int pass)
{
	(void)pass;
}

void gfx_shadow_begin(const GfxShadowFrame *f)
{
	(void)f;
}

void gfx_gi_zone(const GfxGiZone *z)
{
	(void)z;
}

void gfx_gi_frame(const GfxGiFrame *f)
{
	(void)f;
}

void gfx_lamps(const GfxWorldLight *l, uint32_t n)
{
	(void)l, (void)n;
}

void gfx_set_fixed_light(int fixed)
{
	(void)fixed;
}

void gfx_set_weather(int weather)
{
	(void)weather;
}

void gfx_pass_timing(int on)
{
	(void)on;
}

int gfx_pass_report(char (*out)[96], int max)
{
	return (void)out, (void)max, 0;
}

void gfx_trace_dump(const char *path)
{
	(void)path;
}

uint32_t gfx_failures(void)
{
	return g_failures;
}

void gfx_set_sync_pipelines(int on)
{
	(void)on;
}

#if defined(GFX_QUEUE)
#define GFX_QUEUE_IMPL /* use the back end's own gfx_* names */
#include "gfx_queue.h"

void gfx_tex_read_then(GfxTex *t, uint32_t face, uint32_t level, void *dst,
		       uint32_t pitch, GfxqCall *call)
{
	gfx_tex_read(t, face, level, dst, pitch);
	gfxq_call_done(call);
}

void gfx_init_then(void *sdl_window, int vsync, GfxqCall *call)
{
	gfxq_call_result(call, gfx_init(sdl_window, vsync));
	gfxq_call_done(call);
}

void gfx_web_tick(void)
{
}
#endif
