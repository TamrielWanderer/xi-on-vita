/*
 * vfs.c's guest paths on a POSIX host.
 * - A mounted install whose file names differ from the game's only in case
 *   (a private-server install's "ROM/119/50.dat" for the game's
 *   "ROM\119\50.DAT") is found as Windows would find it.
 * - A path that is not there in any case keeps the game's name.
 * - A mounted folder is a host path and is used as it is, whatever its name
 *   (a USER folder under "Jürgen"). Only the rest of the path is the game's,
 *   in code page 1252.
 *
 *   python3 tools/build_posix.py vfstest
 */
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

#include "plat.h"
#include "vfs.h"

static int g_failed;

static void touch(const char *path)
{
	FILE *f = fopen(path, "w");
	if (f)
		fclose(f);
}

static void expect(const char *guest, const char *root, const char *want)
{
	char host[1400], full[1400];
	snprintf(full, sizeof full, "%s%s", root, want);
	if (!vfs_host_path(guest, host, sizeof host) || strcmp(host, full)) {
		printf("FAIL %s: %s, not %s\n", guest, host, full);
		g_failed = 1;
	}
}

int main(void)
{
	char root[] = "/tmp/vfs_test.XXXXXX", path[512];
	if (!mkdtemp(root))
		return 1;
	const char *dirs[] = { "/ROM", "/ROM/119", "/Rom2", "/Rom2/7",
			       "/J\xC3\xBCrgen" };
	for (size_t i = 0; i < sizeof dirs / sizeof dirs[0]; ++i)
		snprintf(path, sizeof path, "%s%s", root, dirs[i]),
			mkdir(path, 0700);
	const char *files[] = { "/ROM/119/50.dat", "/ROM/119/51.DAT",
				"/Rom2/7/12.dat",
				"/J\xC3\xBCrgen/Caf\xC3\xA9.dat" };
	for (size_t i = 0; i < sizeof files / sizeof files[0]; ++i)
		snprintf(path, sizeof path, "%s%s", root, files[i]),
			touch(path);

	vfs_mount("C:\\Game", root);
	expect("C:\\Game\\ROM\\119\\51.DAT", root,
	       "/ROM/119/51.DAT"); /* as the game names it */
	expect("C:\\Game\\ROM\\119\\50.DAT", root,
	       "/ROM/119/50.dat"); /* the file in another case */
	expect("C:\\Game\\ROM2\\7\\12.DAT", root,
	       "/Rom2/7/12.dat"); /* a folder in another case too */
	expect("C:\\Game\\rom\\119\\NEW.DAT", root,
	       "/ROM/119/NEW.DAT"); /* not there: the game's name */
	expect("C:\\Game\\ROM\\9\\1.DAT", root,
	       "/ROM/9/1.DAT"); /* no such folder in any case */

	/* the game's USER folder in a folder named "Jürgen" (host64 --user-dir): the folder as it was
     * given, and the game's "Café.dat" (E9 in its code page) in UTF-8 */
	snprintf(path, sizeof path, "%s/J\xC3\xBCrgen", root);
	vfs_mount("C:\\Game\\USER", path);
	expect("C:\\Game\\USER\\Caf\xE9.dat", root,
	       "/J\xC3\xBCrgen/Caf\xC3\xA9.dat");

	/* host64 on Windows mounts the install at its own UTF-8 path, so the guest prefix holds UTF-8
     * bytes. They match as they are and are not read as code page 1252. The viewer's mount names
     * its folder through "..". */
	vfs_mount("C:\\Users\\J\xC3\xBCrgen\\FFXI", root);
	expect("C:\\Users\\J\xC3\xBCrgen\\FFXI\\ROM\\119\\51.DAT", root,
	       "/ROM/119/51.DAT");
	vfs_mount("C:\\Users\\J\xC3\xBCrgen\\FFXI\\..\\Viewer", path);
	expect("C:\\Users\\J\xC3\xBCrgen\\Viewer\\Caf\xE9.dat", root,
	       "/J\xC3\xBCrgen/Caf\xC3\xA9.dat");

	/* vfs_map_path skips disk I/O; vfs_match_case resolves case */
	char mapped[1400], raw[1400], want[1400];
	int r = vfs_map_path("C:\\Game\\ROM2\\7\\12.DAT", mapped,
			     sizeof(mapped));

	snprintf(raw, sizeof(raw), "%s/ROM2/7/12.DAT", root);
	snprintf(want, sizeof(want), "%s/Rom2/7/12.dat", root);
	if (r != 1 || strcmp(mapped, raw)) {
		printf("FAIL vfs_map_path: r=%d %s, not %s\n", r, mapped, raw);
		g_failed = 1;
	}
	vfs_match_case(mapped);
	if (strcmp(mapped, want)) {
		printf("FAIL vfs_match_case: %s, not %s\n", mapped, want);
		g_failed = 1;
	}
	if (vfs_map_path("Z:\\Unmapped\\x", mapped, sizeof(mapped)) != 0) {
		printf("FAIL vfs_map_path unmapped\n");
		g_failed = 1;
	}
	/* empty path must not overread */
	char empty[4] = "";

	vfs_match_case(empty);
	/* overlay hit returns 2 from vfs_map_path and 1 from vfs_host_path */
	char ov_root[] = "/tmp/vfs_ov.XXXXXX";

	if (!mkdtemp(ov_root)) {
		printf("FAIL mkdtemp overlay\n");
		g_failed = 1;
	} else {
		char ov_rom[512], ov_sub[512], ov_file[512];
		unsigned int added;

		snprintf(ov_rom, sizeof(ov_rom), "%s/ROM", ov_root);
		snprintf(ov_sub, sizeof(ov_sub), "%s/ROM/119", ov_root);
		snprintf(ov_file, sizeof(ov_file), "%s/ROM/119/50.dat",
			 ov_root);
		mkdir(ov_rom, 0700);
		mkdir(ov_sub, 0700);
		touch(ov_file);
		added = vfs_add_overlay(ov_root, NULL);
		mapped[0] = 0;
		r = vfs_map_path("C:\\Game\\ROM\\119\\50.DAT", mapped,
				 sizeof(mapped));
		if (added != 1 || r != 2 || strcmp(mapped, ov_file)) {
			printf("FAIL vfs_map_path overlay: added=%u r=%d %s, not %s\n",
			       added, r, mapped, ov_file);
			g_failed = 1;
		}
		mapped[0] = 0;
		r = vfs_host_path("C:\\Game\\ROM\\119\\50.DAT", mapped,
				  sizeof(mapped));
		if (r != 1 || strcmp(mapped, ov_file)) {
			printf("FAIL vfs_host_path overlay: r=%d %s, not %s\n",
			       r, mapped, ov_file);
			g_failed = 1;
		}
		unlink(ov_file);
		rmdir(ov_sub);
		rmdir(ov_rom);
		rmdir(ov_root);
	}

	/* a host folder too long to keep is refused, not cut short */
	char long_host[VFS_MOUNT_HOST + 8];
	memset(long_host, 'a', sizeof long_host - 1);
	long_host[0] = '/', long_host[sizeof long_host - 1] = 0;
	if (vfs_mount("C:\\Long", long_host) ||
	    vfs_host_path("C:\\Long\\x", path, sizeof path)) {
		printf("FAIL: a host folder longer than VFS_MOUNT_HOST was mounted\n");
		g_failed = 1;
	}

	for (size_t i = 0; i < sizeof files / sizeof files[0]; ++i)
		snprintf(path, sizeof path, "%s%s", root, files[i]),
			unlink(path);
	for (size_t i = sizeof dirs / sizeof dirs[0]; i-- > 0;)
		snprintf(path, sizeof path, "%s%s", root, dirs[i]), rmdir(path);
	rmdir(root);
	puts(g_failed ? "vfs_test: FAILED" : "vfs_test: ok");
	return g_failed;
}
