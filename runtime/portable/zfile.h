/*
 * Compressed game files. tools/vita_pack.py writes a DAT or sound file to
 * the memory card in 64 KB blocks, each deflated on its own, so the card
 * holds about half as much and a read touches only the blocks it needs.
 * plat_posix.c opens such a file as if it were the original.
 *
 * The file: "XIZFILE1", the original size, the block size, then for each
 * block the offset where its data ends, then for each block the Adler-32
 * of its original (all u32, little-endian), then the blocks. A block as
 * long as its original is stored as it was. A block whose sum does not
 * match fails the read: memory cards do damage files.
 */
#pragma once

#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#define ZF_MAGIC "XIZFILE1"
#define ZF_HEAD 16
#define ZF_MAX_BLOCK (1u << 20)
#define ZF_FAST 10

/*
 * A Huffman code: counts by length, symbols in code order, and a table
 * for codes of up to ZF_FAST bits (length << 9 | symbol, 0 if longer).
 */
struct zf_huff {
	uint16_t count[16];
	uint16_t sym[288];
	uint16_t fast[1 << ZF_FAST];
};

struct zf_bits {
	const uint8_t *in, *end;
	uint32_t bits;
	int n;
	int past; /* zero bytes read beyond the input */
};

static inline void zf_fill(struct zf_bits *b)
{
	while (b->n <= 24) {
		if (b->in < b->end)
			b->bits |= (uint32_t)*b->in++ << b->n;
		else
			b->past++;
		b->n += 8;
	}
}

static inline uint32_t zf_take(struct zf_bits *b, int n)
{
	uint32_t v;

	zf_fill(b);
	v = b->bits & ((1u << n) - 1);
	b->bits >>= n;
	b->n -= n;
	return v;
}

/*
 * Builds a code from its symbols' lengths. 0 if they ask for more codes
 * than there are.
 */
static int zf_build(struct zf_huff *h, const uint8_t *len, int n)
{
	uint16_t offs[16], next[16];
	int left = 1;
	int code = 0;

	memset(h->count, 0, sizeof(h->count));
	memset(h->fast, 0, sizeof(h->fast));
	for (int i = 0; i < n; i++)
		h->count[len[i]]++;
	h->count[0] = 0;
	for (int l = 1; l < 16; l++) {
		left = (left << 1) - h->count[l];
		if (left < 0)
			return 0;
	}
	offs[1] = 0;
	next[0] = 0;
	for (int l = 1; l < 16; l++) {
		if (l < 15)
			offs[l + 1] = offs[l] + h->count[l];
		code = (code + h->count[l - 1]) << 1;
		next[l] = (uint16_t)code;
	}
	for (int i = 0; i < n; i++) {
		int l = len[i];
		uint32_t c, rev = 0;

		if (!l)
			continue;
		h->sym[offs[l]++] = (uint16_t)i;
		c = next[l]++;
		if (l > ZF_FAST)
			continue;
		for (int k = 0; k < l; k++)
			rev |= ((c >> k) & 1) << (l - 1 - k);
		for (; rev < (1u << ZF_FAST); rev += 1u << l)
			h->fast[rev] = (uint16_t)(l << 9 | i);
	}
	return 1;
}

/* The next symbol, or -1 if the bits are no code. */
static inline int zf_sym(struct zf_bits *b, const struct zf_huff *h)
{
	int code = 0, first = 0, index = 0;
	uint32_t e;

	zf_fill(b);
	e = h->fast[b->bits & ((1u << ZF_FAST) - 1)];
	if (e) {
		b->bits >>= e >> 9;
		b->n -= e >> 9;
		return e & 511;
	}
	for (int l = 1; l < 16; l++) {
		int count = h->count[l];

		code |= b->bits & 1;
		b->bits >>= 1;
		b->n--;
		if (code - count < first)
			return h->sym[index + (code - first)];
		index += count;
		first = (first + count) << 1;
		code <<= 1;
	}
	return -1;
}

static const uint16_t zf_len_base[29] = { 3,   4,   5,	 6,   7,  8,  9,  10,
					  11,  13,  15,	 17,  19, 23, 27, 31,
					  35,  43,  51,	 59,  67, 83, 99, 115,
					  131, 163, 195, 227, 258 };
static const uint8_t zf_len_extra[29] = { 0, 0, 0, 0, 0, 0, 0, 0, 1, 1,
					  1, 1, 2, 2, 2, 2, 3, 3, 3, 3,
					  4, 4, 4, 4, 5, 5, 5, 5, 0 };
static const uint16_t zf_dist_base[30] = {
	1,    2,    3,	  4,	5,    7,    9,	  13,	 17,	25,
	33,   49,   65,	  97,	129,  193,  257,  385,	 513,	769,
	1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577
};
static const uint8_t zf_dist_extra[30] = {
	0, 0, 0, 0, 1, 1, 2, 2,	 3,  3,	 4,  4,	 5,  5,	 6,
	6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13
};

/* Reads a dynamic block's two codes. */
static int zf_dynamic(struct zf_bits *b, struct zf_huff *lit,
		      struct zf_huff *dist)
{
	static const uint8_t order[19] = { 16, 17, 18, 0, 8,  7, 9,  6, 10, 5,
					   11, 4,  12, 3, 13, 2, 14, 1, 15 };
	uint8_t len[320];
	int nlit = (int)zf_take(b, 5) + 257;
	int ndist = (int)zf_take(b, 5) + 1;
	int ncode = (int)zf_take(b, 4) + 4;
	int i = 0;

	if (nlit > 286 || ndist > 30)
		return 0;
	memset(len, 0, 19);
	for (int k = 0; k < ncode; k++)
		len[order[k]] = (uint8_t)zf_take(b, 3);
	if (!zf_build(lit, len, 19))
		return 0;
	while (i < nlit + ndist) {
		int s = zf_sym(b, lit);
		int rep, v = 0;

		if (s < 0)
			return 0;
		if (s < 16) {
			len[i++] = (uint8_t)s;
			continue;
		}
		if (s == 16) {
			if (!i)
				return 0;
			v = len[i - 1];
			rep = 3 + (int)zf_take(b, 2);
		} else if (s == 17) {
			rep = 3 + (int)zf_take(b, 3);
		} else {
			rep = 11 + (int)zf_take(b, 7);
		}
		if (i + rep > nlit + ndist)
			return 0;
		while (rep--)
			len[i++] = (uint8_t)v;
	}
	if (!len[256])
		return 0;
	return zf_build(lit, len, nlit) && zf_build(dist, len + nlit, ndist);
}

static void zf_fixed(struct zf_huff *lit, struct zf_huff *dist)
{
	uint8_t len[288];

	memset(len, 8, 144);
	memset(len + 144, 9, 112);
	memset(len + 256, 7, 24);
	memset(len + 280, 8, 8);
	zf_build(lit, len, 288);
	memset(len, 5, 30);
	zf_build(dist, len, 30);
}

/*
 * Inflates raw deflate data (RFC 1951) from memory to memory. Returns the
 * bytes written, or -1 if the data is damaged or does not fit.
 */
static long zf_inflate(const uint8_t *in, size_t in_len, uint8_t *out,
		       size_t out_len, struct zf_huff *lit,
		       struct zf_huff *dist)
{
	struct zf_bits b = { in, in + in_len, 0, 0, 0 };
	size_t at = 0;
	int last;

	do {
		uint32_t type;

		last = (int)zf_take(&b, 1);
		type = zf_take(&b, 2);
		if (type == 0) {
			uint32_t n, inv;

			zf_take(&b, b.n & 7);
			n = zf_take(&b, 16);
			inv = zf_take(&b, 16);
			if ((n ^ inv) != 0xffff || at + n > out_len)
				return -1;
			while (n--)
				out[at++] = (uint8_t)zf_take(&b, 8);
			continue;
		}
		if (type == 3)
			return -1;
		if (type == 1)
			zf_fixed(lit, dist);
		else if (!zf_dynamic(&b, lit, dist))
			return -1;
		for (;;) {
			int s = zf_sym(&b, lit);
			uint32_t len, d;

			if (s < 0 || b.past > 4)
				return -1;
			if (s < 256) {
				if (at >= out_len)
					return -1;
				out[at++] = (uint8_t)s;
				continue;
			}
			if (s == 256)
				break;
			s -= 257;
			if (s >= 29)
				return -1;
			len = zf_len_base[s] + zf_take(&b, zf_len_extra[s]);
			s = zf_sym(&b, dist);
			if (s < 0 || s >= 30)
				return -1;
			d = zf_dist_base[s] + zf_take(&b, zf_dist_extra[s]);
			if (d > at || at + len > out_len)
				return -1;
			for (; len; len--, at++)
				out[at] = out[at - d];
		}
	} while (!last);
	return b.past > 4 ? -1 : (long)at;
}

struct zfile {
	int fd;
	uint32_t size, block, count;
	uint32_t *ends, *sums;
	int64_t pos;
	uint8_t *buf; /* the block last inflated */
	uint32_t held; /* its number, or count if none */
	pthread_mutex_t lock;
};

static uint32_t zf_u32(const uint8_t *p)
{
	return p[0] | (uint32_t)p[1] << 8 | (uint32_t)p[2] << 16 |
	       (uint32_t)p[3] << 24;
}

static uint32_t zf_adler(const uint8_t *p, uint32_t n)
{
	uint32_t a = 1, b = 0;

	while (n) {
		/* 5552 bytes is the most that cannot overflow b. */
		uint32_t run = n < 5552 ? n : 5552;

		n -= run;
		while (run--) {
			a += *p++;
			b += a;
		}
		a %= 65521;
		b %= 65521;
	}
	return b << 16 | a;
}

static int zf_read_at(int fd, uint32_t off, void *buf, size_t n)
{
	uint8_t *p = buf;

	if (lseek(fd, (off_t)off, SEEK_SET) < 0)
		return 0;
	while (n) {
		ssize_t r = read(fd, p, n);

		if (r <= 0)
			return 0;
		p += r;
		n -= (size_t)r;
	}
	return 1;
}

/*
 * A reader for fd if it holds a compressed file, else NULL with fd at its
 * start. The reader does not own fd.
 */
static struct zfile *zf_open(int fd)
{
	uint8_t head[ZF_HEAD];
	struct zfile *z = NULL;
	uint8_t *raw = NULL;
	ssize_t got = read(fd, head, sizeof(head));

	if (got != (ssize_t)sizeof(head) || memcmp(head, ZF_MAGIC, 8))
		goto plain;
	z = calloc(1, sizeof(*z));
	if (!z)
		goto plain;
	z->fd = fd;
	z->size = zf_u32(head + 8);
	z->block = zf_u32(head + 12);
	if (!z->block || z->block > ZF_MAX_BLOCK)
		goto plain;
	z->count = z->size / z->block + (z->size % z->block != 0);
	z->held = z->count;
	z->ends = malloc(8 * (size_t)z->count + 4);
	raw = malloc(8 * (size_t)z->count + 4);
	if (!z->ends || !raw || !zf_read_at(fd, ZF_HEAD, raw, 8 * z->count))
		goto plain;
	z->sums = z->ends + z->count;
	for (uint32_t i = 0; i < 2 * z->count; i++)
		z->ends[i] = zf_u32(raw + 4 * i);
	free(raw);
	pthread_mutex_init(&z->lock, NULL);
	return z;
plain:
	free(raw);
	if (z)
		free(z->ends);
	free(z);
	lseek(fd, 0, SEEK_SET);
	return NULL;
}

/* Inflates block i to out, which holds a block. 0 if it is damaged. */
static int zf_block(struct zfile *z, uint32_t i, uint8_t *out)
{
	uint32_t start = i ? z->ends[i - 1] : ZF_HEAD + 8 * z->count;
	uint32_t end = z->ends[i];
	uint32_t want = i + 1 < z->count ? z->block : z->size - i * z->block;
	struct zf_huff *codes;
	uint8_t *in;
	int ok;

	if (end < start || end - start > want)
		return 0;
	if (end - start == want)
		return zf_read_at(z->fd, start, out, want) &&
		       zf_adler(out, want) == z->sums[i];
	in = malloc(end - start + 8 + 2 * sizeof(*codes));
	if (!in)
		return 0;
	codes = (struct zf_huff *)(void *)(in + ((end - start + 7) & ~7u));
	ok = zf_read_at(z->fd, start, in, end - start) &&
	     zf_inflate(in, end - start, out, want, &codes[0], &codes[1]) ==
		     (long)want &&
	     zf_adler(out, want) == z->sums[i];
	free(in);
	return ok;
}

/* Reads n bytes at the position. Returns the bytes read, or -1. */
static int64_t zf_read(struct zfile *z, void *buf, uint32_t n)
{
	uint8_t *out = buf;
	int64_t done = 0;

	pthread_mutex_lock(&z->lock);
	if (z->pos >= z->size)
		n = 0;
	else if (n > z->size - z->pos)
		n = (uint32_t)(z->size - z->pos);
	while (n) {
		uint32_t i = (uint32_t)(z->pos / z->block);
		uint32_t off = (uint32_t)(z->pos % z->block);
		uint32_t len = i + 1 < z->count ? z->block :
						  z->size - i * z->block;
		uint32_t take = len - off < n ? len - off : n;

		if (!off && take == len && i != z->held) {
			/* A whole block goes straight to the caller. */
			if (!zf_block(z, i, out))
				goto failed;
		} else {
			if (!z->buf)
				z->buf = malloc(z->block);
			if (!z->buf)
				goto failed;
			if (i != z->held) {
				z->held = z->count;
				if (!zf_block(z, i, z->buf))
					goto failed;
				z->held = i;
			}
			memcpy(out, z->buf + off, take);
		}
		out += take;
		n -= take;
		done += take;
		z->pos += take;
	}
	pthread_mutex_unlock(&z->lock);
	return done;
failed:
	pthread_mutex_unlock(&z->lock);
	return -1;
}

/*
 * Moves the position: whence 0 from the start, 1 from here, 2 from the
 * end. Returns the new position, or -1.
 */
static int64_t zf_seek(struct zfile *z, int64_t offset, int whence)
{
	int64_t at;

	pthread_mutex_lock(&z->lock);
	at = (whence == 1 ? z->pos :
	      whence == 2 ? (int64_t)z->size :
			    0) +
	     offset;
	if (at >= 0)
		z->pos = at;
	pthread_mutex_unlock(&z->lock);
	return at < 0 ? -1 : at;
}

static void zf_close(struct zfile *z)
{
	pthread_mutex_destroy(&z->lock);
	free(z->buf);
	free(z->ends);
	free(z);
}

/*
 * The original size of the file at path, whose size on disk is given.
 * The game asks FindFirstFile for a DAT's size before it reads it, so a
 * compressed file must answer with its original's. Only the kinds of
 * file vita_pack.py compresses are opened, and the answers are kept.
 */
static uint64_t zf_path_size(const char *path, uint64_t disk)
{
	static struct {
		uint32_t hash, disk, size;
	} kept[512];
	static pthread_mutex_t lock = PTHREAD_MUTEX_INITIALIZER;
	size_t n = strlen(path);
	const char *ext = n > 4 ? path + n - 4 : "";
	uint8_t head[ZF_HEAD];
	uint32_t hash = 2166136261u;
	uint32_t size = (uint32_t)disk;
	unsigned int slot;
	int fd;

	if (disk < ZF_HEAD || disk > 0xffffffffu || ext[0] != '.')
		return disk;
	if (((ext[1] | 32) != 'd' || (ext[2] | 32) != 'a' ||
	     (ext[3] | 32) != 't') &&
	    ((ext[1] | 32) != 'b' || (ext[2] | 32) != 'g' ||
	     (ext[3] | 32) != 'w') &&
	    ((ext[1] | 32) != 's' || (ext[2] | 32) != 'p' ||
	     (ext[3] | 32) != 'w'))
		return disk;
	for (const char *c = path; *c; c++)
		hash = (hash ^ (uint8_t)*c) * 16777619u;
	hash |= 1;
	slot = hash % 512;
	pthread_mutex_lock(&lock);
	if (kept[slot].hash == hash && kept[slot].disk == (uint32_t)disk) {
		size = kept[slot].size;
		pthread_mutex_unlock(&lock);
		return size;
	}
	pthread_mutex_unlock(&lock);
	fd = open(path, O_RDONLY);
	if (fd < 0)
		return disk;
	if (read(fd, head, sizeof(head)) == (ssize_t)sizeof(head) &&
	    !memcmp(head, ZF_MAGIC, 8))
		size = zf_u32(head + 8);
	close(fd);
	pthread_mutex_lock(&lock);
	kept[slot].hash = hash;
	kept[slot].disk = (uint32_t)disk;
	kept[slot].size = size;
	pthread_mutex_unlock(&lock);
	return size;
}
