/*
 * Fewer triangles in the zone's collision tests (FFXI_COLL_PRUNE). Included
 * by ps2vita.inc.
 *
 * The game's two tests (a segment, and a drop to the ground) walk a block
 * of the zone's grid cells. For each mesh listed in a cell they try every
 * triangle, with only a height check first. Near shops that is a quarter of
 * the Vita's frame.
 *
 * The hooks sit where a test has picked a cell's next mesh. The segment is
 * moved into the mesh's space, as the game does, and compared with a box
 * around the mesh's triangles. A mesh the segment's box misses is skipped
 * by clearing the game's mesh pointer, which the game reads as an empty
 * entry. A hit needs a point of the segment in a triangle, give or take
 * the game's edge tolerance, so the box is grown by that.
 *
 *   FFXI_COLL_PRUNE=1  skip
 *   FFXI_COLL_PRUNE=2  skip nothing, and count hits in meshes that 1
 *                      would have skipped. It must stay 0.
 */
#if defined(FFXI_HOOK_COLL_RAY_MESH) && defined(FFXI_HOOK_COLL_RAY_HIT) && \
	defined(FFXI_HOOK_COLL_RAY_HIT2) &&                                \
	defined(FFXI_HOOK_COLL_DOWN_MESH) &&                               \
	defined(FFXI_HOOK_COLL_DOWN_HIT) && defined(FFXI_COLL_EDGE_MIN)
#define HAVE_COLLPRUNE 1
extern GuestFn rt_hook_coll_ray_mesh, rt_hook_coll_ray_hit;
extern GuestFn rt_hook_coll_ray_hit2;
extern GuestFn rt_hook_coll_down_mesh, rt_hook_coll_down_hit;

#define CP_SLOTS 1024
#define CP_PROBES 8
/* A box grown by more than this is not worth keeping: about a grid cell. */
#define CP_GROW_MAX 4.0f

static struct CpMesh {
	uint32_t mesh, verts, norms, tris, sum;
	int32_t count;
	int never;
	float lo[3], hi[3];
} g_cp_mesh[CP_SLOTS];
static int g_cp_mode;
/* The grid the boxes were made for. Another grid is another zone. */
static uint32_t g_cp_world[5];
/* Check mode: the mesh being tried is one the skip would drop. */
static int g_cp_pending;
static uint32_t g_cp_seen, g_cp_skip, g_cp_never, g_cp_bad;
static uint32_t g_cp_boxed, g_cp_unboxed;

static void cp_vec(uint32_t at, float v[3])
{
	v[0] = rdf32(at);
	v[1] = rdf32(at + 4u);
	v[2] = rdf32(at + 8u);
}

static uint32_t cp_sum(const struct CpMesh *m)
{
	uint32_t last = m->tris + 8u * (uint32_t)(m->count - 1);

	return rd32(m->tris) ^ rd32(m->tris + 4u) * 31u ^ rd32(last) * 131u ^
	       rd32(last + 4u) * 521u ^ rd32(m->verts) * 8191u ^
	       rd32(m->verts + 4u) * 131071u;
}

/*
 * How far outside triangle a, b, c the game's edge test can still pass,
 * or a negative number when no bound holds. An edge passes a point up to
 * tol / (length * the normal's largest squared part) outside it, and that
 * part is at least a third. Where two edges meet at angle t the passed
 * region reaches the edge's reach / sin(t / 2) past the corner.
 */
static float cp_reach(const float a[3], const float b[3], const float c[3],
		      const float n[3], float tol)
{
	const float *p[3] = { a, b, c };
	float e[3][3], len[3], g[3];
	float nlen = sqrtf(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]);
	float shortest, sharpest = 1.0f;

	for (int i = 0; i < 3; ++i) {
		const float *u = p[i], *v = p[(i + 1) % 3];

		e[i][0] = v[0] - u[0];
		e[i][1] = v[1] - u[1];
		e[i][2] = v[2] - u[2];
		len[i] = sqrtf(e[i][0] * e[i][0] + e[i][1] * e[i][1] +
			       e[i][2] * e[i][2]);
	}
	shortest = fminf(len[0], fminf(len[1], len[2]));
	g[0] = e[0][1] * e[1][2] - e[0][2] * e[1][1];
	g[1] = e[0][2] * e[1][0] - e[0][0] * e[1][2];
	g[2] = e[0][0] * e[1][1] - e[0][1] * e[1][0];
	float glen = sqrtf(g[0] * g[0] + g[1] * g[1] + g[2] * g[2]);

	if (!(shortest > 1e-5f) || !(nlen > 1e-5f) || !(glen > 1e-9f))
		return -1.0f;
	/* The stored normal must be the triangle's own. */
	float along = (g[0] * n[0] + g[1] * n[1] + g[2] * n[2]) / (glen * nlen);

	if (!(fabsf(along) >= 0.9999f))
		return -1.0f;
	for (int i = 0; i < 3; ++i) {
		const float *u = e[i], *v = e[(i + 2) % 3];
		/* The corner's edges leave it along u and against v. */
		float cs = -(u[0] * v[0] + u[1] * v[1] + u[2] * v[2]) /
			   (len[i] * len[(i + 2) % 3]);
		float half = sqrtf(fmaxf(0.0f, (1.0f - cs) * 0.5f));

		sharpest = fminf(sharpest, half);
	}
	if (!(sharpest > 1e-4f))
		return -1.0f;
	/* Four times over, for the test's own rounding. */
	return 4.0f * (3.0f * tol / (shortest * nlen)) / sharpest + 0.02f;
}

static void cp_build(struct CpMesh *m)
{
	float thr = rdf32(FFXI_COLL_EDGE_MIN + RD);
	float tol = thr < 0.0f ? -thr : 0.0f;

	m->never = 1;
	m->sum = cp_sum(m);
	for (int k = 0; k < 3; ++k) {
		m->lo[k] = INFINITY;
		m->hi[k] = -INFINITY;
	}
	if (!isfinite(thr))
		return;
	for (int32_t i = 0; i < m->count; ++i) {
		uint32_t t = m->tris + 8u * (uint32_t)i;
		float v[3][3], n[3];

		cp_vec(m->verts + 12u * (rd16(t) & 0x7fffu), v[0]);
		cp_vec(m->verts + 12u * (rd16(t + 2u) & 0x3fffu), v[1]);
		cp_vec(m->verts + 12u * (rd16(t + 4u) & 0x3fffu), v[2]);
		cp_vec(m->norms + 12u * (rd16(t + 6u) & 0x7fffu), n);
		float r = cp_reach(v[0], v[1], v[2], n, tol);

		/* Also false for a reach that is not a number. */
		if (!(r >= 0.0f && r <= CP_GROW_MAX))
			return;
		for (int j = 0; j < 3; ++j) {
			for (int k = 0; k < 3; ++k) {
				m->lo[k] = fminf(m->lo[k], v[j][k] - r);
				m->hi[k] = fmaxf(m->hi[k], v[j][k] + r);
			}
		}
	}
	for (int k = 0; k < 3; ++k) {
		if (!isfinite(m->lo[k]) || !isfinite(m->hi[k]))
			return;
	}
	m->never = 0;
}

/* The mesh's box, made on first sight and again when its data changes. */
static struct CpMesh *cp_mesh(uint32_t mesh)
{
	uint32_t at = (mesh * 2654435761u) >> 22;
	struct CpMesh *m = NULL;
	struct CpMesh now = { .mesh = mesh,
			      .verts = rd32(mesh),
			      .norms = rd32(mesh + 4u),
			      .tris = rd32(mesh + 8u),
			      .count = (int16_t)rd16(mesh + 0xcu) };

	if (now.count <= 0)
		return NULL;
	for (int i = 0; i < CP_PROBES; ++i) {
		struct CpMesh *s = &g_cp_mesh[(at + (uint32_t)i) % CP_SLOTS];

		if (s->mesh == mesh || !s->mesh) {
			m = s;
			break;
		}
	}
	if (!m)
		m = &g_cp_mesh[at];
	if (m->mesh == mesh && m->verts == now.verts && m->norms == now.norms &&
	    m->tris == now.tris && m->count == now.count && m->sum == cp_sum(m))
		return m;
	*m = now;
	cp_build(m);
	if (m->never)
		g_cp_unboxed++;
	else
		g_cp_boxed++;
	return m;
}

/* Whether the segment p0..p1, in the instance's space, misses the box. */
static int cp_misses(uint32_t inst, const struct CpMesh *m, uint32_t p0,
		     uint32_t p1)
{
	float a[3], b[3];

	cp_vec(p0, a);
	cp_vec(p1, b);
	for (uint32_t k = 0; k < 3; ++k) {
		float x = rdf32(inst + 0x40u + 4u * k);
		float y = rdf32(inst + 0x50u + 4u * k);
		float z = rdf32(inst + 0x60u + 4u * k);
		float w = rdf32(inst + 0x70u + 4u * k);
		float s = x * a[0] + y * a[1] + z * a[2] + w;
		float t = x * b[0] + y * b[1] + z * b[2] + w;
		float slack = 0.01f + 1e-4f * (fabsf(s) + fabsf(t));

		if (!isfinite(s) || !isfinite(t))
			return 0;
		if (fmaxf(s, t) + slack < m->lo[k] ||
		    fminf(s, t) - slack > m->hi[k])
			return 1;
	}
	return 0;
}

static void cp_log(void)
{
	fprintf(stderr,
		"[collprune] %u meshes tried: %u %s, %u with no box; boxes made %u, refused %u",
		g_cp_seen, g_cp_skip,
		g_cp_mode == 2 ? "would be skipped" : "skipped", g_cp_never,
		g_cp_boxed, g_cp_unboxed);
	if (g_cp_mode == 2)
		fprintf(stderr, "; hits in a skipped mesh %u (must be 0)",
			g_cp_bad);
	fprintf(stderr, "\n");
	g_cp_seen = 0;
	g_cp_skip = 0;
	g_cp_never = 0;
	g_cp_boxed = 0;
	g_cp_unboxed = 0;
	g_cp_bad = 0;
}

/* Returns 1 when the test should skip this entry's mesh. */
static int cp_entry(uint32_t self, uint32_t entry, uint32_t mesh, uint32_t p0,
		    uint32_t p1)
{
	uint32_t world[5] = { self, rd32(self + 0x60u), rd32(self + 0x48u),
			      rd32(self + 0x4cu), rd32(self + 0x40u) };

	g_cp_pending = 0;
	if (!mesh)
		return 0;
	if (memcmp(world, g_cp_world, sizeof(world))) {
		memcpy(g_cp_world, world, sizeof(world));
		memset(g_cp_mesh, 0, sizeof(g_cp_mesh));
	}
	if (++g_cp_seen >= 200000u)
		cp_log();
	struct CpMesh *m = cp_mesh(mesh);

	if (!m || m->never) {
		g_cp_never++;
		return 0;
	}
	if (!cp_misses(rd32(entry), m, p0, p1))
		return 0;
	g_cp_skip++;
	if (g_cp_mode == 2) {
		g_cp_pending = 1;
		return 0;
	}
	return 1;
}

/* The segment test has loaded an entry's mesh into ecx. */
static void cp_ray_mesh(Guest *g)
{
	if (cp_entry(g->edi, g->edx, g->ecx, rd32(g->esp + 0xe4u),
		     rd32(g->esp + 0xe8u)))
		g->ecx = 0;
}

/* The drop test has loaded an entry's mesh into ebp. */
static void cp_down_mesh(Guest *g)
{
	if (cp_entry(rd32(g->esp + 0x1cu), g->esi, g->ebp, rd32(g->esp + 0xccu),
		     rd32(g->esp + 0xd0u)))
		g->ebp = 0;
}

/* Check mode: a triangle of the mesh being tried was hit. */
static void cp_hit(Guest *g)
{
	(void)g;
	if (g_cp_pending) {
		g_cp_pending = 0;
		g_cp_bad++;
	}
}

static void collprune_setup(void)
{
	const char *e = getenv("FFXI_COLL_PRUNE");

	g_cp_mode = e && (e[0] == '1' || e[0] == '2') ? e[0] - '0' : 0;
	if (!g_cp_mode)
		return;
	rt_hook_coll_ray_mesh = cp_ray_mesh;
	rt_hook_coll_down_mesh = cp_down_mesh;
	if (g_cp_mode == 2) {
		rt_hook_coll_ray_hit = cp_hit;
		rt_hook_coll_ray_hit2 = cp_hit;
		rt_hook_coll_down_hit = cp_hit;
	}
	fprintf(stderr,
		"[collprune] collision tests %s meshes their segment cannot reach (FFXI_COLL_PRUNE)\n",
		g_cp_mode == 2 ? "count" : "skip");
}
#else
static void collprune_setup(void)
{
	if (getenv("FFXI_COLL_PRUNE"))
		fprintf(stderr,
			"[collprune] build %s has no collision hooks: FFXI_COLL_PRUNE does nothing\n",
			FFXI_BUILD);
}
#endif
