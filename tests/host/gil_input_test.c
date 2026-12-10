/*
 * Unit tests for host/gil_input.h (numeric keyboard entry for the gil counter).
 * Run with: python3 tools/build_posix.py giltest
 */
#include <stdio.h>
#include <string.h>

#include "gil_input.h"

static int g_failed;

static void expect(const char *what, int got, int want)
{
	if (got != want) {
		printf("FAIL %s: got %d, want %d\n", what, got, want);
		g_failed = 1;
	}
}

static void expect32(const char *what, int32_t got, int32_t want)
{
	if (got != want) {
		printf("FAIL %s: got %d, want %d\n", what, (int)got, (int)want);
		g_failed = 1;
	}
}

static SDL_Event key_ev(uint32_t type, SDL_Scancode sc, SDL_Keymod mod,
			int repeat)
{
	SDL_Event e;

	memset(&e, 0, sizeof(e));
	e.type = type;
	e.key.scancode = sc;
	e.key.mod = mod;
	e.key.repeat = repeat != 0;
	e.key.down = type == SDL_EVENT_KEY_DOWN;
	return e;
}

static SDL_Event text_ev(const char *s)
{
	SDL_Event e;

	memset(&e, 0, sizeof(e));
	e.type = SDL_EVENT_TEXT_INPUT;
	e.text.text = s;
	return e;
}

static SDL_Event focus_lost_ev(void)
{
	SDL_Event e;

	memset(&e, 0, sizeof(e));
	e.type = SDL_EVENT_WINDOW_FOCUS_LOST;
	return e;
}

/* Simulates a normal key press: KEY_DOWN, optional TEXT_INPUT, KEY_UP. */
static int tap(struct gil_input *st, SDL_Scancode sc, SDL_Keymod mod,
	       SDL_Keycode resolved, const char *txt, uint32_t win, int blocked,
	       int chat, int32_t *val, int32_t *step, int32_t max,
	       int numpad_always, int *text_eaten, int *up_eaten)
{
	SDL_Event down = key_ev(SDL_EVENT_KEY_DOWN, sc, mod, 0);
	int d = gil_input_event(st, &down, win, blocked, chat, val, step, max,
				resolved, numpad_always);

	if (txt) {
		SDL_Event te = text_ev(txt);
		int t = gil_input_event(st, &te, win, blocked, chat, val, step,
					max, SDLK_UNKNOWN, numpad_always);

		if (text_eaten)
			*text_eaten = t;
	}
	SDL_Event up = key_ev(SDL_EVENT_KEY_UP, sc, mod, 0);
	int u = gil_input_event(st, &up, win, blocked, chat, val, step, max,
				SDLK_UNKNOWN, numpad_always);

	if (up_eaten)
		*up_eaten = u;
	return d;
}

static void test_basic_and_all_digits(void)
{
	struct gil_input st;
	int32_t val = 0, step = 100, max = 999999999;
	int te = 0, ue = 0;

	memset(&st, 0, sizeof(st));
	/* Leading zeros stay 0, then all 10 top-row digits work. */
	expect("leading 0 eaten",
	       tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val,
		   &step, max, 0, &te, &ue),
	       1);
	expect("leading 0 text eaten", te, 1);
	expect("leading 0 up eaten", ue, 1);
	expect32("val 0", val, 0);
	expect32("step reset to 1", step, 1);

	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("val still 0", val, 0);

	const SDL_Scancode top[10] = {
		SDL_SCANCODE_1, SDL_SCANCODE_2, SDL_SCANCODE_3, SDL_SCANCODE_4,
		SDL_SCANCODE_5, SDL_SCANCODE_6, SDL_SCANCODE_7, SDL_SCANCODE_8,
		SDL_SCANCODE_9, SDL_SCANCODE_0,
	};
	for (int i = 0; i < 9; ++i) {
		char s[2] = { (char)('1' + i), 0 };

		tap(&st, top[i], 0, (SDL_Keycode)('1' + i), s, 0x1000, 0, 0,
		    &val, &step, max, 0, &te, &ue);
		expect("top digit text eaten", te, 1);
		expect("top digit up eaten", ue, 1);
	}
	expect32("all top 1..9", val, 123456789);

	/* Backspace drops one digit, Delete clears to 0. */
	step = 1000;
	expect("backspace eaten",
	       tap(&st, SDL_SCANCODE_BACKSPACE, 0, SDLK_BACKSPACE, NULL, 0x1000,
		   0, 0, &val, &step, max, 0, NULL, &ue),
	       1);
	expect("backspace up eaten", ue, 1);
	expect32("val after backspace", val, 12345678);
	expect32("step after backspace", step, 1);

	expect("delete eaten",
	       tap(&st, SDL_SCANCODE_DELETE, 0, SDLK_DELETE, NULL, 0x1000, 0, 0,
		   &val, &step, max, 0, NULL, &ue),
	       1);
	expect32("val after delete", val, 0);

	/* All 10 numpad digits with NumLock on. */
	const SDL_Scancode kp[10] = {
		SDL_SCANCODE_KP_9, SDL_SCANCODE_KP_8, SDL_SCANCODE_KP_7,
		SDL_SCANCODE_KP_6, SDL_SCANCODE_KP_5, SDL_SCANCODE_KP_4,
		SDL_SCANCODE_KP_3, SDL_SCANCODE_KP_2, SDL_SCANCODE_KP_1,
		SDL_SCANCODE_KP_0,
	};
	for (int i = 0; i < 9; ++i) {
		char s[2] = { (char)('9' - i), 0 };

		tap(&st, kp[i], SDL_KMOD_NUM, SDLK_UNKNOWN, s, 0x1000, 0, 0,
		    &val, &step, max, 0, &te, &ue);
		expect("kp digit text eaten", te, 1);
	}
	expect32("kp 9..1", val, 987654321);
	tap(&st, SDL_SCANCODE_DELETE, 0, SDLK_DELETE, NULL, 0x1000, 0, 0, &val,
	    &step, max, 0, NULL, NULL);
	tap(&st, SDL_SCANCODE_KP_1, SDL_KMOD_NUM, SDLK_UNKNOWN, "1", 0x1000, 0,
	    0, &val, &step, max, 0, NULL, NULL);
	tap(&st, kp[9], SDL_KMOD_NUM, SDLK_UNKNOWN, "0", 0x1000, 0, 0, &val,
	    &step, max, 0, NULL, NULL);
	expect32("kp 10", val, 10);
}

static void test_overflow_and_max(void)
{
	struct gil_input st;
	int32_t val = 0, step = 1, max = 1000;
	int te = 0, ue = 0;

	memset(&st, 0, sizeof(st));
	tap(&st, SDL_SCANCODE_5, 0, SDLK_5, "5", 0x1000, 0, 0, &val, &step, max,
	    0, &te, &ue);
	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, &te, &ue);
	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, &te, &ue);
	expect32("val 500", val, 500);

	/* 5000 > 1000: rejected, value stays 500, key still consumed. */
	expect("overflow key eaten",
	       tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val,
		   &step, max, 0, &te, &ue),
	       1);
	expect("overflow text eaten", te, 1);
	expect32("val unchanged on overflow", val, 500);

	/* 999,999,999 max: no 32-bit overflow when typing a 10th digit. */
	max = 999999999;
	val = 999999999;
	gil_input_sync(&st, 0x2000, val);
	st.dirty = 1;
	tap(&st, SDL_SCANCODE_9, 0, SDLK_9, "9", 0x2000, 0, 0, &val, &step, max,
	    0, &te, &ue);
	expect32("val stays 999999999", val, 999999999);

	/* Zero-gil player: max=0 rejects digits > 0. */
	val = 0;
	max = 0;
	gil_input_sync(&st, 0x3000, val);
	expect("max=0 key eaten",
	       tap(&st, SDL_SCANCODE_5, 0, SDLK_5, "5", 0x3000, 0, 0, &val,
		   &step, max, 0, &te, &ue),
	       1);
	expect32("val stays 0 when max=0", val, 0);
}

static void test_prefilled_reopen_and_blocked(void)
{
	struct gil_input st;
	int32_t val = 50000, step = 1, max = 99999999;
	int te = 0;

	/* Bazaar pre-filled price: first typed digit replaces it. */
	memset(&st, 0, sizeof(st));
	gil_input_sync(&st, 0x1000, val);
	tap(&st, SDL_SCANCODE_7, 0, SDLK_7, "7", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("replace prefilled", val, 7);
	tap(&st, SDL_SCANCODE_5, 0, SDLK_5, "5", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("append after replace", val, 75);

	/* Temporary block (e.g. expanded chat log) preserves dirty. */
	expect("blocked digit passes",
	       tap(&st, SDL_SCANCODE_9, 0, SDLK_9, "9", 0x1000, 1, 0, &val,
		   &step, max, 0, &te, NULL),
	       0);
	expect("blocked text passes", te, 0);
	expect32("val untouched while blocked", val, 75);
	gil_input_sync(&st, 0x1000, val);
	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("append after unblock keeps dirty", val, 750);

	/* Closing and reopening at the same address resets dirty. */
	gil_input_sync(&st, 0, 0);
	val = 25000;
	gil_input_sync(&st, 0x1000, val);
	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("0 replaces prefilled after reopen", val, 0);

	/* Pre-filled + Backspace trims the pre-filled value. */
	gil_input_sync(&st, 0, 0);
	val = 50000;
	gil_input_sync(&st, 0x1000, val);
	tap(&st, SDL_SCANCODE_BACKSPACE, 0, SDLK_BACKSPACE, NULL, 0x1000, 0, 0,
	    &val, &step, max, 0, NULL, NULL);
	expect32("backspace on prefilled", val, 5000);

	/* Pre-filled edited with arrows before typing appends instead. */
	gil_input_sync(&st, 0, 0);
	val = 50000;
	gil_input_sync(&st, 0x1000, val);
	val = 50001; /* arrow Up */
	gil_input_sync(&st, 0x1000, val);
	tap(&st, SDL_SCANCODE_0, 0, SDLK_0, "0", 0x1000, 0, 0, &val, &step, max,
	    0, NULL, NULL);
	expect32("append after arrow edit", val, 500010);
}

static void test_layouts_numpad_and_modifiers(void)
{
	struct gil_input st;
	int32_t val = 0, step = 1, max = 999999999;
	int te = 0, ue = 0;

	memset(&st, 0, sizeof(st));
	/* Numpad with NumLock off passes through on PC. */
	expect("kp8 numlock off passes",
	       tap(&st, SDL_SCANCODE_KP_8, 0, SDLK_KP_8, NULL, 0x1000, 0, 0,
		   &val, &step, max, 0, NULL, &ue),
	       0);
	expect("kp8 numlock off up passes", ue, 0);
	expect32("val unchanged kp8 off", val, 0);

	/* Numpad with NumLock on types digits. */
	expect("kp8 numlock on eaten",
	       tap(&st, SDL_SCANCODE_KP_8, SDL_KMOD_NUM, SDLK_KP_8, "8", 0x1000,
		   0, 0, &val, &step, max, 0, &te, &ue),
	       1);
	expect("kp8 text eaten", te, 1);
	expect32("val 8", val, 8);

	/* Apple/UWP/Web/Switch (numpad_always=1) accepts numpad without NUM. */
	expect("kp0 numpad_always eaten",
	       tap(&st, SDL_SCANCODE_KP_0, 0, SDLK_UNKNOWN, "0", 0x1000, 0, 0,
		   &val, &step, max, 1, &te, &ue),
	       1);
	expect32("val 80", val, 80);

	/* French AZERTY: unshifted '&' passes; Shift+1 ('1') types digit 1. */
	expect("azerty unshifted & passes",
	       tap(&st, SDL_SCANCODE_1, 0, '&', "&", 0x1000, 0, 0, &val, &step,
		   max, 0, &te, &ue),
	       0);
	expect("azerty & text passes", te, 0);
	expect("azerty shift+1 eaten",
	       tap(&st, SDL_SCANCODE_1, SDL_KMOD_LSHIFT, SDLK_1, "1", 0x1000, 0,
		   0, &val, &step, max, 0, &te, &ue),
	       1);
	expect("azerty shift+1 text eaten", te, 1);
	expect32("val 801", val, 801);

	/* QWERTY Shift+1 ('!'): passes through. */
	expect("qwerty shift+1 passes",
	       tap(&st, SDL_SCANCODE_1, SDL_KMOD_LSHIFT, '!', "!", 0x1000, 0, 0,
		   &val, &step, max, 0, &te, &ue),
	       0);
	expect("qwerty ! text passes", te, 0);

	/* Fallback (SDLK_UNKNOWN): Shift+5 blocked, plain 5 accepted. */
	expect("fallback shift+5 passes",
	       tap(&st, SDL_SCANCODE_5, SDL_KMOD_LSHIFT, SDLK_UNKNOWN, "%",
		   0x1000, 0, 0, &val, &step, max, 0, &te, NULL),
	       0);
	expect("fallback 5 eaten",
	       tap(&st, SDL_SCANCODE_5, 0, SDLK_UNKNOWN, "5", 0x1000, 0, 0,
		   &val, &step, max, 0, &te, NULL),
	       1);
	expect32("val 8015", val, 8015);

	/* Ctrl/Alt/Gui/AltGr modifiers pass through (macros/shortcuts). */
	expect("ctrl+5 passes",
	       tap(&st, SDL_SCANCODE_5, SDL_KMOD_LCTRL, SDLK_5, NULL, 0x1000, 0,
		   0, &val, &step, max, 0, NULL, NULL),
	       0);
	expect("alt+5 passes",
	       tap(&st, SDL_SCANCODE_5, SDL_KMOD_LALT, SDLK_5, NULL, 0x1000, 0,
		   0, &val, &step, max, 0, NULL, NULL),
	       0);
	expect("gui+5 passes",
	       tap(&st, SDL_SCANCODE_5, SDL_KMOD_LGUI, SDLK_5, NULL, 0x1000, 0,
		   0, &val, &step, max, 0, NULL, NULL),
	       0);
	expect("altgr+5 passes",
	       tap(&st, SDL_SCANCODE_5, SDL_KMOD_MODE, SDLK_5, NULL, 0x1000, 0,
		   0, &val, &step, max, 0, NULL, NULL),
	       0);
	expect32("val still 8015", val, 8015);

	/* Full-width CJK IME digit paired with eaten key is dropped. */
	expect("fullwidth digit text eaten",
	       tap(&st, SDL_SCANCODE_2, 0, SDLK_2, "\xef\xbc\x92", 0x1000, 0, 0,
		   &val, &step, max, 0, &te, &ue),
	       1);
	expect("fullwidth text consumed", te, 1);
	expect32("val 80152", val, 80152);
}

static void test_repeats_and_no_stuck_keys(void)
{
	struct gil_input st;
	int32_t val = 0, step = 1, max = 999999999;

	memset(&st, 0, sizeof(st));
	/* Eaten digit repeats while active and stays eaten after close. */
	SDL_Event d8 =
		key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_KP_8, SDL_KMOD_NUM, 0);
	SDL_Event r8 =
		key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_KP_8, SDL_KMOD_NUM, 1);
	SDL_Event r8_off = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_KP_8, 0, 1);
	SDL_Event u8 = key_ev(SDL_EVENT_KEY_UP, SDL_SCANCODE_KP_8, 0, 0);

	expect("kp8 down eaten",
	       gil_input_event(&st, &d8, 0x1000, 0, 0, &val, &step, max,
			       SDLK_KP_8, 0),
	       1);
	expect("kp8 active repeat eaten",
	       gil_input_event(&st, &r8, 0x1000, 0, 0, &val, &step, max,
			       SDLK_KP_8, 0),
	       1);
	expect32("val 88 after active repeat", val, 88);

	/* NumLock toggled off mid-hold: repeat still eaten (never latches). */
	expect("kp8 repeat numlock off eaten",
	       gil_input_event(&st, &r8_off, 0x1000, 0, 0, &val, &step, max,
			       SDLK_KP_8, 0),
	       1);
	expect32("val still 88", val, 88);

	/* Menu closes mid-hold: repeat STILL eaten, then KEY_UP eaten. */
	expect("kp8 repeat after close eaten",
	       gil_input_event(&st, &r8, 0, 0, 0, NULL, NULL, 0, SDLK_KP_8, 0),
	       1);
	expect("kp8 up after close eaten",
	       gil_input_event(&st, &u8, 0, 0, 0, NULL, NULL, 0, SDLK_UNKNOWN,
			       0),
	       1);
	/* Next press after release passes through cleanly. */
	expect("kp8 fresh press after close passes",
	       gil_input_event(&st, &d8, 0, 0, 0, NULL, NULL, 0, SDLK_KP_8, 0),
	       0);

	/* Backspace repeat works while active and stays eaten if chat opens. */
	val = 1234;
	gil_input_sync(&st, 0x2000, val);
	SDL_Event dbs =
		key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_BACKSPACE, 0, 0);
	SDL_Event rbs =
		key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_BACKSPACE, 0, 1);
	SDL_Event ubs = key_ev(SDL_EVENT_KEY_UP, SDL_SCANCODE_BACKSPACE, 0, 0);

	expect("bs down eaten",
	       gil_input_event(&st, &dbs, 0x2000, 0, 0, &val, &step, max,
			       SDLK_BACKSPACE, 0),
	       1);
	expect("bs repeat eaten",
	       gil_input_event(&st, &rbs, 0x2000, 0, 0, &val, &step, max,
			       SDLK_BACKSPACE, 0),
	       1);
	expect32("val 12 after two backspaces", val, 12);
	expect("bs repeat during chat stays eaten",
	       gil_input_event(&st, &rbs, 0x2000, 0, 1, &val, &step, max,
			       SDLK_BACKSPACE, 0),
	       1);
	expect("bs up eaten",
	       gil_input_event(&st, &ubs, 0x2000, 0, 1, &val, &step, max,
			       SDLK_UNKNOWN, 0),
	       1);

	/* Pre-held key repeat passes through AND clears stale eat_text. */
	st.eat_text = 1;
	SDL_Event rep3 = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_3, 0, 1);

	expect("pre-held repeat passes",
	       gil_input_event(&st, &rep3, 0x2000, 0, 0, &val, &step, max,
			       SDLK_3, 0),
	       0);
	expect("pre-held repeat clears eat_text", st.eat_text, 0);
}

static void test_async_text_multichar_and_invalid(void)
{
	struct gil_input st;
	int32_t val = 0, step = 1, max = 999999999;
	int te = 0;

	memset(&st, 0, sizeof(st));
	/* Async TEXT_INPUT arriving after Enter and close is still dropped. */
	SDL_Event d5 = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_5, 0, 0);
	SDL_Event dret = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_RETURN, 0, 0);
	SDL_Event t5 = text_ev("5");

	expect("d5 eaten",
	       gil_input_event(&st, &d5, 0x1000, 0, 0, &val, &step, max, SDLK_5,
			       0),
	       1);
	expect("enter passes",
	       gil_input_event(&st, &dret, 0x1000, 0, 0, &val, &step, max,
			       SDLK_RETURN, 0),
	       0);
	expect("eat_text kept across enter", st.eat_text, 1);
	gil_input_sync(&st, 0, 0);
	expect("async text eaten after close",
	       gil_input_event(&st, &t5, 0, 0, 0, NULL, NULL, 0, SDLK_UNKNOWN,
			       0),
	       1);
	expect("eat_text now 0", st.eat_text, 0);

	/* Multi-char paste > eat_text is NOT dropped. */
	st.eat_text = 1;
	SDL_Event paste = text_ev("12345");

	expect("multichar paste passes",
	       gil_input_event(&st, &paste, 0x1000, 0, 0, &val, &step, max,
			       SDLK_UNKNOWN, 0),
	       0);
	expect("paste clears eat_text", st.eat_text, 0);

	/* Non-control printable key after close clears stale eat_text. */
	st.eat_text = 1;
	SDL_Event d3 = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_3, 0, 0);

	expect("closed d3 passes",
	       gil_input_event(&st, &d3, 0, 0, 0, NULL, NULL, 0, SDLK_3, 0), 0);
	expect("closed d3 clears eat_text", st.eat_text, 0);

	/* Focus loss clears eaten keys and eat_text. */
	SDL_Event d4 = key_ev(SDL_EVENT_KEY_DOWN, SDL_SCANCODE_4, 0, 0);
	SDL_Event fl = focus_lost_ev();
	SDL_Event u4 = key_ev(SDL_EVENT_KEY_UP, SDL_SCANCODE_4, 0, 0);

	gil_input_event(&st, &d4, 0x1000, 0, 0, &val, &step, max, SDLK_4, 0);
	expect("focus lost passes",
	       gil_input_event(&st, &fl, 0x1000, 0, 0, &val, &step, max,
			       SDLK_UNKNOWN, 0),
	       0);
	expect("u4 after focus lost passes",
	       gil_input_event(&st, &u4, 0x1000, 0, 0, &val, &step, max,
			       SDLK_UNKNOWN, 0),
	       0);

	/* Invalid fields / out-of-range scancodes fail safe. */
	int32_t bad_cases[7][3] = {
		{ 0, 7, 100 },	      { 0, 0, 100 },   { 0, 1000000000, 100 },
		{ -1, 1, 100 },	      { 101, 1, 100 }, { 0, 1, -1 },
		{ 0, 1, 1000000000 },
	};
	for (size_t i = 0; i < 7; ++i) {
		int32_t bv = bad_cases[i][0], bs = bad_cases[i][1],
			bm = bad_cases[i][2];

		expect("invalid fields pass",
		       tap(&st, SDL_SCANCODE_1, 0, SDLK_1, "1", 0x1000, 0, 0,
			   &bv, &bs, bm, 0, &te, NULL),
		       0);
		expect32("invalid val untouched", bv, bad_cases[i][0]);
	}
	SDL_Event bad_sc = key_ev(SDL_EVENT_KEY_DOWN,
				  (SDL_Scancode)SDL_SCANCODE_COUNT, 0, 0);

	expect("oob scancode passes",
	       gil_input_event(&st, &bad_sc, 0x1000, 0, 0, &val, &step, max,
			       SDLK_UNKNOWN, 0),
	       0);
}

int main(void)
{
	test_basic_and_all_digits();
	test_overflow_and_max();
	test_prefilled_reopen_and_blocked();
	test_layouts_numpad_and_modifiers();
	test_repeats_and_no_stuck_keys();
	test_async_text_multichar_and_invalid();
	if (g_failed)
		return 1;
	puts("gil_input_test: ok");
	return 0;
}
