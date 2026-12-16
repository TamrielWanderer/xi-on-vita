/*
 * The Vita's own keyboard, for the game's chat line and text fields
 * (docs/platforms/vita.md).
 *
 * vita_keyboard_frame runs once a frame on the game's thread:
 * - A tap of R opens the keyboard for chat. The text is typed into the
 *   chat line, which Space opens first, and Enter sends it.
 * - R held for half a second opens it for the text field in use. The text
 *   is typed and nothing else is pressed.
 * - The keyboard also opens when the game opens the chat line itself.
 *
 * The keyboard is a system dialog (sceImeDialog) that draws over the game,
 * which keeps running. gfx_gxm.c lets it draw while vita_keyboard_shown.
 * The game reads no pad and no touch until it is gone and every button is
 * up. Text and keys reach the game as SDL events, as a real keyboard's do.
 *
 * FFXI_VITA_KEYBOARD=0 in run.args turns it off and gives R back.
 */
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

#include <psp2/apputil.h>
#include <psp2/common_dialog.h>
#include <psp2/ctrl.h>
#include <psp2/ime_dialog.h>
#include <psp2/libime.h>
#include <psp2/system_param.h>

#include <SDL3/SDL.h>

#include "plat_vita.h"
#include "runtime.h"
#include "../../runtime/portable/winapi/d3d8.h"
#include "../../runtime/portable/winapi/input.h"
#include "../../runtime/portable/winapi/user32.h"

/* host/addons_none.c */
int xi_chat_typing(void);

#define MAX_CHARS 120u /* about what the chat line takes */
#define HOLD_NS 500000000ull /* R down this long is the text field's */
#define LINE_NS 1500000000ull /* the wait for Space to open the chat line */
#define KEY_FRAMES 2 /* a key stays down this many frames */
#define PIECE 32 /* an SDL text event carries 31 bytes */
#define ARRAY_SIZE(a) (sizeof(a) / sizeof((a)[0]))

enum {
	IDLE,
	PRESSED, /* R is down */
	SHOWN, /* the keyboard is up */
	LET_GO, /* waiting for every button to come up */
	SPACE_DOWN,
	LINE_WAIT, /* waiting for the chat line to open */
	ENTER_DOWN,
};

static int g_state;
static SDL_AtomicInt g_shown;
static int g_chat; /* the text is for the chat line */
static int g_accepted; /* closed with Enter, not Cancel */
static int g_typing; /* the chat line was open at the last frame */
static int g_frames; /* a key's frames left */
static uint64_t g_since;
static SceWChar16 g_title[16], g_initial[1];
static SceWChar16 g_text[MAX_CHARS + 1];
/* SDL text events point at these until the game's pump reads them. */
static char g_pieces[3 * MAX_CHARS / (PIECE - 4) + 2][PIECE];

int vita_keyboard_shown(void)
{
	return SDL_GetAtomicInt(&g_shown);
}

static uint32_t buttons(void)
{
	SceCtrlData pad;

	memset(&pad, 0, sizeof(pad));
	if (sceCtrlPeekBufferPositive(0, &pad, 1) < 0)
		return 0;
	return pad.buttons;
}

/* The game's pads at rest and no touch, or both given back. */
static void game_input(int on)
{
	static const uint32_t TYPES[] = {
		SDL_EVENT_MOUSE_MOTION,	   SDL_EVENT_MOUSE_BUTTON_DOWN,
		SDL_EVENT_MOUSE_BUTTON_UP, SDL_EVENT_FINGER_DOWN,
		SDL_EVENT_FINGER_UP,	   SDL_EVENT_FINGER_MOTION,
	};

	input_hold_pads(!on);
	for (size_t i = 0; i < ARRAY_SIZE(TYPES); ++i)
		SDL_SetEventEnabled(TYPES[i], on);
}

static void key(SDL_Scancode sc, int down)
{
	SDL_Window *win = user32_sdl_window(d3d8_window());
	SDL_Event e;

	memset(&e, 0, sizeof(e));
	e.type = down ? SDL_EVENT_KEY_DOWN : SDL_EVENT_KEY_UP;
	e.key.windowID = win ? SDL_GetWindowID(win) : 0;
	e.key.scancode = sc;
	e.key.key = SDL_GetKeyFromScancode(sc, SDL_KMOD_NONE, false);
	e.key.down = down;
	SDL_PushEvent(&e);
}

static void show(int chat)
{
	static const char CHAT[] = "Chat", FIELD[] = "Text";
	const char *title = chat ? CHAT : FIELD;
	SceImeDialogParam p;
	int err;

	for (size_t i = 0; i <= strlen(title); ++i)
		g_title[i] = (SceWChar16)title[i];
	memset(g_text, 0, sizeof(g_text));
	sceImeDialogParamInit(&p);
	p.type = SCE_IME_TYPE_DEFAULT;
	p.dialogMode = SCE_IME_DIALOG_DIALOG_MODE_WITH_CANCEL;
	p.textBoxMode = SCE_IME_DIALOG_TEXTBOX_MODE_WITH_CLEAR;
	p.title = g_title;
	p.maxTextLength = MAX_CHARS;
	p.initialText = g_initial;
	p.inputTextBuffer = g_text;
	p.enterLabel = chat ? SCE_IME_ENTER_LABEL_SEND :
			      SCE_IME_ENTER_LABEL_DEFAULT;
	err = sceImeDialogInit(&p);
	if (err < 0) {
		rt_log("[vita] keyboard: did not open (0x%x)\n",
		       (unsigned int)err);
		g_state = IDLE;
		return;
	}
	rt_log("[vita] keyboard: open for %s\n",
	       chat ? "chat" : "a text field");
	g_chat = chat;
	game_input(0);
	SDL_SetAtomicInt(&g_shown, 1);
	g_state = SHOWN;
}

/* Sends the keyboard's text to the game as SDL text events. */
static void type_text(void)
{
	SDL_Window *win = user32_sdl_window(d3d8_window());
	char *out = g_pieces[0];
	size_t piece = 0, n = 0;

	for (size_t i = 0; i <= MAX_CHARS; ++i) {
		uint32_t c = g_text[i];
		SDL_Event e;

		if (c >= 0xD800 && c < 0xE000)
			c = '?';
		if (c < 0x20 && c)
			c = ' ';
		if (c && c < 0x80) {
			out[n++] = (char)c;
		} else if (c && c < 0x800) {
			out[n++] = (char)(0xC0 | (c >> 6));
			out[n++] = (char)(0x80 | (c & 0x3F));
		} else if (c) {
			out[n++] = (char)(0xE0 | (c >> 12));
			out[n++] = (char)(0x80 | ((c >> 6) & 0x3F));
			out[n++] = (char)(0x80 | (c & 0x3F));
		}
		if (c && n < PIECE - 4)
			continue;
		out[n] = 0;
		if (n) {
			memset(&e, 0, sizeof(e));
			e.type = SDL_EVENT_TEXT_INPUT;
			e.text.windowID = win ? SDL_GetWindowID(win) : 0;
			e.text.text = out;
			SDL_PushEvent(&e);
		}
		if (!c)
			break;
		out = g_pieces[++piece];
		n = 0;
	}
}

/* Types the text. For chat, Enter then sends it. */
static void deliver(void)
{
	type_text();
	if (!g_chat) {
		g_state = IDLE;
		return;
	}
	key(SDL_SCANCODE_RETURN, 1);
	g_frames = KEY_FRAMES;
	g_state = ENTER_DOWN;
}

static void closed(void)
{
	SceImeDialogResult r;
	size_t n = 0;

	memset(&r, 0, sizeof(r));
	sceImeDialogGetResult(&r);
	sceImeDialogTerm();
	SDL_SetAtomicInt(&g_shown, 0);
	g_text[MAX_CHARS] = 0;
	while (g_text[n])
		++n;
	g_accepted = r.button == SCE_IME_DIALOG_BUTTON_ENTER && n;
	if (g_accepted)
		rt_log("[vita] keyboard: %u characters\n", (unsigned int)n);
	else
		rt_log("[vita] keyboard: no text\n");
	g_state = LET_GO;
}

static int start(void)
{
	const char *e = getenv("FFXI_VITA_KEYBOARD");
	SceAppUtilInitParam init;
	SceAppUtilBootParam boot;
	SceCommonDialogConfigParam config;

	if (e && *e == '0') {
		rt_log("[vita] keyboard: off (FFXI_VITA_KEYBOARD=0)\n");
		return 0;
	}
	/* SDL may have started SceAppUtil. Then this fails and that is fine. */
	memset(&init, 0, sizeof(init));
	memset(&boot, 0, sizeof(boot));
	sceAppUtilInit(&init, &boot);
	sceCommonDialogConfigParamInit(&config);
	sceAppUtilSystemParamGetInt(SCE_SYSTEM_PARAM_ID_LANG,
				    (int *)&config.language);
	sceAppUtilSystemParamGetInt(SCE_SYSTEM_PARAM_ID_ENTER_BUTTON,
				    (int *)&config.enterButtonAssign);
	sceCommonDialogSetConfigParam(&config);
	/* R is the game's soft keyboard button. The game no longer sees it. */
	input_keep_buttons(1u << SDL_GAMEPAD_BUTTON_RIGHT_SHOULDER);
	rt_log("[vita] keyboard: tap R for chat, hold R for a text field\n");
	return 1;
}

void vita_keyboard_frame(void)
{
	static int on = -1;
	uint64_t now = rt_monotonic_ns();
	int typing, was = g_typing, r;

	if (!on || !d3d8_window())
		return;
	if (on < 0) {
		on = start();
		if (!on)
			return;
	}
	typing = xi_chat_typing();
	g_typing = typing;
	switch (g_state) {
	case IDLE:
		r = (buttons() & SCE_CTRL_RTRIGGER) != 0;
		if (typing && !was) {
			show(1);
		} else if (r) {
			g_since = now;
			g_state = PRESSED;
		}
		break;
	case PRESSED:
		r = (buttons() & SCE_CTRL_RTRIGGER) != 0;
		if (!r)
			show(1);
		else if (now - g_since >= HOLD_NS)
			show(0);
		break;
	case SHOWN:
		if (sceImeDialogGetStatus() != SCE_COMMON_DIALOG_STATUS_RUNNING)
			closed();
		break;
	case LET_GO:
		if (buttons())
			break;
		game_input(1);
		if (!g_accepted) {
			g_state = IDLE;
		} else if (g_chat && !typing) {
			key(SDL_SCANCODE_SPACE, 1);
			g_frames = KEY_FRAMES;
			g_state = SPACE_DOWN;
		} else {
			deliver();
		}
		break;
	case SPACE_DOWN:
		if (--g_frames > 0)
			break;
		key(SDL_SCANCODE_SPACE, 0);
		g_since = now;
		g_state = LINE_WAIT;
		break;
	case LINE_WAIT:
		if (typing) {
			deliver();
		} else if (now - g_since >= LINE_NS) {
			rt_log("[vita] keyboard: the chat line did not open, the text is dropped\n");
			g_state = IDLE;
		}
		break;
	case ENTER_DOWN:
		if (--g_frames > 0)
			break;
		key(SDL_SCANCODE_RETURN, 0);
		g_state = IDLE;
		break;
	}
}
