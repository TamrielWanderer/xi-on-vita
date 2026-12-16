/*
 * The PS Vita's parts of the platform layer (plat_posix.c's __vita__
 * branches): the guest window, and waiting on an address.
 */
#pragma once

#include <stddef.h>
#include <stdint.h>

void *vita_reserve(size_t size);
int vita_commit(void *p, size_t size);
void vita_decommit(void *p, size_t size);
void vita_release(void);

/*
 * Commits leave 8 MB of main memory free for the C heap and thread stacks.
 * Between vita_commit_headroom(1) and (0) a commit may use that too.
 */
void vita_commit_headroom(int use);
/*
 * The guest window's real memory in MB, and how much of it holds committed
 * pages. The difference is lost to pages scattered over the units.
 */
void vita_window_use(unsigned int *units_mb, unsigned int *pages_mb);
/* The size of one unit of the guest window, in KB. */
unsigned int vita_unit_kb(void);
/* Main memory free, in MB. */
unsigned int vita_free_mb(void);

/* ms ~0u: no timeout. May return early. */
void vita_wait32(volatile uint32_t *addr, uint32_t expected, uint32_t ms);
void vita_wake_all32(volatile uint32_t *addr);
/* Asks for the fourth core once, from the main thread, and logs the answer. */
void vita_cores_init(void);
/* Lets the calling thread use the fourth core if vita_cores_init got it. */
void vita_thread_cores(void);
/*
 * The system keyboard (vita_ime.c). Called once a frame on the game's
 * thread.
 */
void vita_keyboard_frame(void);
/* Whether the keyboard is up. The renderer then lets it draw. Any thread. */
int vita_keyboard_shown(void);
/* Waits that ended on a recheck with the value changed and no wake seen. */
extern volatile uint32_t vita_wait_missed;
