/*
 * Compressed files read through plat_posix.c as their originals.
 * tests/tools/vita_pack_test.py makes the files with tools/vita_pack.py
 * and passes them in pairs: an original, then its written copy. A last
 * file alone is a damaged copy.
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "../../runtime/portable/plat.h"

static int g_bad;

static void check(int ok, const char *what, const char *path)
{
	if (!ok) {
		printf("FAIL %s: %s\n", what, path);
		g_bad++;
	}
}

static uint8_t *slurp(const char *path, long *size)
{
	FILE *f = fopen(path, "rb");
	uint8_t *p;

	if (!f)
		return NULL;
	fseek(f, 0, SEEK_END);
	*size = ftell(f);
	fseek(f, 0, SEEK_SET);
	p = malloc((size_t)*size + 1);
	if (fread(p, 1, (size_t)*size, f) != (size_t)*size)
		*size = -1;
	fclose(f);
	return p;
}

static uint32_t g_seed = 12345;

static uint32_t rnd(void)
{
	g_seed = g_seed * 1664525u + 1013904223u;
	return g_seed >> 8;
}

static void compare(const char *orig, const char *copy)
{
	long size;
	uint8_t *want = slurp(orig, &size);
	PlatFile *f = plat_file_open(copy, PLAT_READ);
	uint8_t *got = malloc((size_t)size + 70000);
	PlatStat st;
	int64_t n;

	check(want && size >= 0, "read the original", orig);
	check(f != NULL, "open", copy);
	if (!want || !f || size < 0)
		return;
	check(plat_file_size(f) == size, "size", copy);
	check(plat_stat(copy, &st) && st.size == (uint64_t)size, "stat", copy);
	check(plat_stat(copy, &st) && st.size == (uint64_t)size, "stat again",
	      copy);
	n = plat_file_read(f, got, (uint32_t)size + 100);
	check(n == size && !memcmp(got, want, (size_t)size), "whole read",
	      copy);
	check(plat_file_read(f, got, 10) == 0, "read at the end", copy);
	check(plat_file_seek(f, 0, 2) == size, "seek to the end", copy);
	check(plat_file_seek(f, -1, 0) < 0, "seek before the start", copy);
	for (int i = 0; i < 400 && size; i++) {
		uint32_t at = rnd() % (uint32_t)size;
		uint32_t len = rnd() % 70000;
		uint32_t left = (uint32_t)size - at;
		uint32_t expect = len < left ? len : left;

		if (i & 1) {
			check(plat_file_seek(f, at, 0) == at, "seek", copy);
		} else {
			plat_file_seek(f, 0, 0);
			check(plat_file_seek(f, at, 1) == at, "seek on", copy);
		}
		n = plat_file_read(f, got, len);
		check(n == expect && !memcmp(got, want + at, expect),
		      "read after a seek", copy);
	}
	plat_file_close(f);
	free(got);
	free(want);
}

int main(int argc, char **argv)
{
	for (int i = 1; i + 1 < argc; i += 2)
		compare(argv[i], argv[i + 1]);
	/* A damaged block fails the read. It does not return wrong bytes. */
	if (argc % 2 == 0) {
		PlatFile *f = plat_file_open(argv[argc - 1], PLAT_READ);
		static uint8_t buf[200000];
		int64_t n = f ? 1 : 0;

		while (n > 0)
			n = plat_file_read(f, buf, sizeof(buf));
		check(n < 0, "a damaged file fails", argv[argc - 1]);
		if (f)
			plat_file_close(f);
	}
	printf("%d pairs, %d failures\n", (argc - 1) / 2, g_bad);
	return g_bad != 0;
}
