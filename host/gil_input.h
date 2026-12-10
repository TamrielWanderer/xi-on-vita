/*
 * Numeric keyboard input for the game's gil counter ("menu    moneyctr").
 *
 * The counter is shared by the Auction House (buy and sell), Bazaar pricing,
 * Trade and Delivery. Kept self-contained here so host/modern.c and unit tests
 * run the same state machine.
 */
#pragma once

#include <stdint.h>
#include <string.h>

#include <SDL3/SDL.h>

#define GIL_INPUT_MAX 999999999
#define GIL_STEP_MAX 100000000
#define GIL_EAT_TEXT_CAP 256

/* Modifiers that mean a shortcut or macro, never a typed digit. */
#define GIL_NONSHIFT_MODS \
	(SDL_KMOD_CTRL | SDL_KMOD_ALT | SDL_KMOD_GUI | SDL_KMOD_MODE)

/* All modifiers blocked for numpad, Backspace, Delete and scancode fallback. */
#define GIL_BLOCK_MODS (GIL_NONSHIFT_MODS | SDL_KMOD_SHIFT)

struct gil_input {
	uint32_t win; /* focused CTkMenuCtrlData*, 0 when closed */
	int32_t init_val; /* value when win first took focus */
	int dirty; /* 1 after first typed edit or arrow change in this open */
	int eat_text; /* paired SDL_EVENT_TEXT_INPUT digit chars to drop */
	uint8_t eaten[SDL_SCANCODE_COUNT]; /* keys whose KEY_UP we must drop */
};

static inline int gil_input_step_valid(int32_t step)
{
	for (int32_t p = 1;; p *= 10) {
		if (step == p)
			return 1;
		if (p == GIL_STEP_MAX)
			return 0;
	}
}

static inline int gil_input_fields_valid(int32_t val, int32_t step, int32_t max)
{
	return max >= 0 && max <= GIL_INPUT_MAX && val >= 0 && val <= max &&
	       gil_input_step_valid(step);
}

static inline int gil_input_numpad_always(void)
{
#if defined(__APPLE__) || defined(FFXI_UWP) || defined(__EMSCRIPTEN__) || \
	defined(__SWITCH__)
	/*
	 * Apple keyboards and these SDL shims do not expose NumLock state in
	 * SDL_KMOD_NUM (UWP already gates NumberPad keys on NumLock).
	 */
	return 1;
#else
	return 0;
#endif
}

/*
 * Returns 0..9 for a digit key, or -1 otherwise. When resolved_key is known
 * (SDL_GetKeyFromScancode), top-row digits follow the active keyboard layout
 * so layouts like AZERTY accept Shift+digit and pass unshifted symbols through.
 */
static inline int gil_input_digit(SDL_Scancode sc, SDL_Keymod mod,
				  SDL_Keycode resolved_key, int numpad_always)
{
	if (mod & GIL_NONSHIFT_MODS)
		return -1;
	if (sc >= SDL_SCANCODE_KP_1 && sc <= SDL_SCANCODE_KP_0) {
		if (mod & SDL_KMOD_SHIFT)
			return -1;
		if (!numpad_always && !(mod & SDL_KMOD_NUM))
			return -1;
		return sc == SDL_SCANCODE_KP_0 ?
			       0 :
			       (int)(sc - SDL_SCANCODE_KP_1) + 1;
	}
	if (resolved_key != SDLK_UNKNOWN) {
		if (resolved_key >= SDLK_0 && resolved_key <= SDLK_9)
			return (int)(resolved_key - SDLK_0);
		return -1;
	}
	if (mod & SDL_KMOD_SHIFT)
		return -1;
	if (sc >= SDL_SCANCODE_1 && sc <= SDL_SCANCODE_0)
		return sc == SDL_SCANCODE_0 ? 0 :
					      (int)(sc - SDL_SCANCODE_1) + 1;
	return -1;
}

/* Control keys emit no TEXT_INPUT, so pending async digits stay armed. */
static inline int gil_input_is_control_key(SDL_Scancode sc)
{
	switch (sc) {
	case SDL_SCANCODE_RETURN:
	case SDL_SCANCODE_KP_ENTER:
	case SDL_SCANCODE_ESCAPE:
	case SDL_SCANCODE_BACKSPACE:
	case SDL_SCANCODE_DELETE:
	case SDL_SCANCODE_UP:
	case SDL_SCANCODE_DOWN:
	case SDL_SCANCODE_LEFT:
	case SDL_SCANCODE_RIGHT:
	case SDL_SCANCODE_LCTRL:
	case SDL_SCANCODE_RCTRL:
	case SDL_SCANCODE_LSHIFT:
	case SDL_SCANCODE_RSHIFT:
	case SDL_SCANCODE_LALT:
	case SDL_SCANCODE_RALT:
	case SDL_SCANCODE_LGUI:
	case SDL_SCANCODE_RGUI:
	case SDL_SCANCODE_NUMLOCKCLEAR:
	case SDL_SCANCODE_CAPSLOCK:
		return 1;
	default:
		return 0;
	}
}

/* Counts digits in a TEXT_INPUT string (ASCII 0-9 or UTF-8 full-width 0-9). */
static inline size_t gil_input_count_digits(const char *t)
{
	size_t n = 0;
	const unsigned char *p = (const unsigned char *)t;

	while (*p) {
		if (*p >= '0' && *p <= '9') {
			p++;
			n++;
		} else if (p[0] == 0xEF && p[1] == 0xBC && p[2] >= 0x90 &&
			   p[2] <= 0x99) {
			p += 3;
			n++;
		} else {
			return 0;
		}
	}
	return n;
}

static inline void gil_input_sync(struct gil_input *st, uint32_t win,
				  int32_t val)
{
	if (win != st->win) {
		st->win = win;
		st->init_val = val;
		st->dirty = 0;
		if (win)
			st->eat_text = 0;
	} else if (win && !st->dirty && val != st->init_val) {
		/* The player changed a pre-filled value with arrow keys. */
		st->dirty = 1;
	}
}

/*
 * Handles one SDL event while the game has focus. Returns 1 to consume the
 * event before DirectInput and WM_KEYDOWN/WM_CHAR see it.
 *
 * blocked is 1 when moneyctr cannot accept input right now (chat typing,
 * expanded chat log, menu lockout, or hidden/cancel-only window state).
 * Keeping win non-zero while temporarily blocked preserves dirty state.
 */
static inline int gil_input_event(struct gil_input *st, const SDL_Event *e,
				  uint32_t win, int blocked, int chat_typing,
				  int32_t *val, int32_t *step, int32_t max,
				  SDL_Keycode resolved_key, int numpad_always)
{
	if (e->type == SDL_EVENT_WINDOW_FOCUS_LOST) {
		memset(st->eaten, 0, sizeof(st->eaten));
		st->eat_text = 0;
		return 0;
	}
	if (e->type == SDL_EVENT_KEY_UP) {
		SDL_Scancode sc = e->key.scancode;

		if ((unsigned int)sc < SDL_SCANCODE_COUNT && st->eaten[sc]) {
			st->eaten[sc] = 0;
			return 1;
		}
		return 0;
	}
	if (e->type == SDL_EVENT_TEXT_INPUT) {
		const char *t = e->text.text;

		if (chat_typing || !st->eat_text || !t || !*t) {
			if (chat_typing)
				st->eat_text = 0;
			return 0;
		}
		size_t n = gil_input_count_digits(t);

		if (!n || n > (size_t)st->eat_text) {
			st->eat_text = 0;
			return 0;
		}
		st->eat_text -= (int)n;
		return 1;
	}
	if (e->type != SDL_EVENT_KEY_DOWN)
		return 0;
	SDL_Scancode sc = e->key.scancode;

	if ((unsigned int)sc >= SDL_SCANCODE_COUNT) {
		st->eat_text = 0;
		return 0;
	}
	/* A key held down before moneyctr opened passes through untouched. */
	if (e->key.repeat && !st->eaten[sc]) {
		st->eat_text = 0;
		return 0;
	}
	if (!win)
		gil_input_sync(st, 0, 0);
	int can_edit = win && !blocked && !chat_typing && val && step &&
		       gil_input_fields_valid(*val, *step, max);

	if (can_edit)
		gil_input_sync(st, win, *val);

	/*
	 * A key whose initial press was eaten must keep consuming repeats until
	 * released, otherwise DirectInput latches the repeat and loses KEY_UP.
	 */
	int was_eaten_repeat = e->key.repeat && st->eaten[sc];

	if (!can_edit) {
		if (was_eaten_repeat) {
			if (!chat_typing && sc != SDL_SCANCODE_BACKSPACE &&
			    sc != SDL_SCANCODE_DELETE &&
			    st->eat_text < GIL_EAT_TEXT_CAP)
				st->eat_text++;
			return 1;
		}
		if (chat_typing || !gil_input_is_control_key(sc))
			st->eat_text = 0;
		return 0;
	}
	if (sc == SDL_SCANCODE_BACKSPACE && !(e->key.mod & GIL_BLOCK_MODS)) {
		*val /= 10;
		*step = 1;
		st->dirty = 1;
		st->eaten[sc] = 1;
		return 1;
	}
	if (sc == SDL_SCANCODE_DELETE && !(e->key.mod & GIL_BLOCK_MODS)) {
		*val = 0;
		*step = 1;
		st->dirty = 1;
		st->eaten[sc] = 1;
		return 1;
	}
	int d = gil_input_digit(sc, e->key.mod, resolved_key, numpad_always);

	if (d < 0) {
		if (was_eaten_repeat) {
			if (st->eat_text < GIL_EAT_TEXT_CAP)
				st->eat_text++;
			return 1;
		}
		if (!gil_input_is_control_key(sc))
			st->eat_text = 0;
		return 0;
	}
	uint64_t next = st->dirty ? (uint64_t)*val * 10u + (uint64_t)d :
				    (uint64_t)d;

	if (next <= (uint64_t)max) {
		*val = (int32_t)next;
		*step = 1;
		st->dirty = 1;
	}
	st->eaten[sc] = 1;
	if (st->eat_text < GIL_EAT_TEXT_CAP)
		st->eat_text++;
	return 1;
}
