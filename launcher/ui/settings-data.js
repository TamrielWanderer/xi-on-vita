// The launcher's settings as data, for the desktop window (main.js) and the phone's (mobile.js): each
// section's rows, the three stores they live in, and the helpers that read a row's value, its default
// and whether it has changed. The pages draw them each in their own way. Loaded before either page's
// script: the helpers read its `cfg` and `gameDefaults` and this file's `adv` when they are called.
// Settings, a section at a time; each row says its default and has its own reset. Three stores:
// - the game's own settings (config.rs GameSettings: settings.reg at each Play), rows with `key`/`keys`;
// - fx.txt, the renderer's (src "fx"), and modern.cfg, host64's (src "modern"): the files the game's
//   Config > Advanced writes too (advanced.rs), and its Config's volume sliders. A row there is at its
//   default when its line is absent, and a reset takes the line out. fx.txt and the volumes reach a
//   running game as well.
// - launcher.json (src "launcher"): what the launcher passes host64 at Play, such as the graphics
//   back end (gfx.rs). The phone's page leaves these out.
const IS_WIN = /Windows/.test(navigator.userAgent);
const SET_MAC = /Mac/.test(navigator.userAgent) && !/Android|iPhone|iPad/.test(navigator.userAgent);
const SIZES = [[1280, 720], [1366, 768], [1600, 900], [1920, 1080], [2560, 1080], [2560, 1440], [3440, 1440], [3840, 2160]];
const MENU_SIZES = [[0, 0, "Same as the window (smallest menus)"], [1280, 720, "1280 × 720"], [960, 540, "960 × 540"], [640, 360, "640 × 360 (largest menus)"]];
const opts = (...labels) => labels.map((l, i) => [i, l]);
const ON_OFF = [[1, "On"], [0, "Off"]];
// a renderer setting (fx.txt) and a host64 one (modern.cfg): label, key, default, the rest
const fx = (label, key, def, more) => ({ src: "fx", label, key, def, ...more });
const mc = (label, key, def, more) => ({ src: "modern", label, key, def, ...more });
const slider = (lo, hi) => ({ type: "range", min: lo, max: hi, step: "any" }); // any: a default between the game's 20 steps shows as it is
const opt = (...o) => ({ type: "select", options: o });
const hide = (label, bit, hint) => ({ src: "modern", type: "hidebit", key: "hide", bit, label, hint, def: 0 });
// Overall Quality: the keys each level sets (host/modern.c QUALITY), Low, Medium, Max, Classic
const QUALITY_KEYS = ["scene", "scene_hdr", "tonemap", "scene_shadows", "shadow_softness", "shadow_soft_q", "scene_shadow_size", "scene_lamps",
  "scene_lamp_shadows", "scene_gi", "scene_gi_q", "scene_ao", "scene_ao_q", "scene_spec", "post_shafts", "post_bloom", "post_dof", "fog_modern",
  "light", "sun", "ao", "gi", "shadow", "rays", "bloom"];
const QUALITY = [
  [1, 0, 0, 0, 0, 1, 2048, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
  [2, 1, 1, 1, 1, 0, 1536, 1, 2, 0, 2, 1, 1, 1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0],
  [2, 1, 1, 1, 1, 2, 2048, 1, 4, 1, 2, 1, 2, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0],
  [0, 0, 0, 0, 1, 2, 2048, 0, 4, 0, 2, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
];
const CLASSIC = 3;
// added effects outside the levels' keys (host/modern.c CLASSIC_OFF): Classic turns them off, and the
// other levels put back the ones that are on by default
const CLASSIC_OFF = { sharpen: 0.3, grade: 1, aa: 1, water: 1, fog_volume: 1, grass: 0, scene_lamp_glow: 0, upscale: 0 };
// Medium as clients before 0.2.71 saved it; the game loads it as today's Medium
const OLD_MEDIUM = [2, 1, 1, 1, 1, 1, 2048, 1, 2, 0, 2, 1, 1, 1, 1, 1, 0, 1, 0, 0, 0, 0, 0, 0, 0];
// keys a level sets with no row of their own, not compared for Custom (host/modern.c TUNING): the
// shadow cascades, character layers, cascade blend, redraw schedule and its step, occlusion size,
// bounce light rate and temporal AA at full size. The redraw schedule is Metal's only.
const TUNING_KEYS = ["scene_shadow_cascades", "scene_shadow_chars", "scene_shadow_band", "scene_shadow_roll", "scene_shadow_fine",
  "scene_ao_res", "scene_gi_rate", "upscale_native"];
const TUNING = [
  [4, 1, 1, 0, 0.004, 2, 0, 0],
  [3, 0, 0, SET_MAC ? 3 : 0, 0.008, 2, 0, 0],
  [4, 1, 1, SET_MAC ? 3 : 0, 0.004, 2, 0, 0],
  [4, 1, 1, 0, 0.004, 2, 0, 0],
];
// the defaults of fx.txt's keys the levels set but no row shows (runtime/portable/gfx_fx.c)
const FX_DEFAULTS = { scene: 0, scene_hdr: 0, tonemap: 0, scene_shadows: 0, shadow_softness: 1, shadow_soft_q: 2, scene_shadow_size: 2048, scene_lamps: 0,
  scene_lamp_shadows: 4, scene_gi: 0, scene_gi_q: 2, scene_ao: 0, scene_ao_q: 1, scene_spec: 0, post_shafts: 0, post_bloom: 0, post_dof: 0, fog_modern: 0,
  light: 0, sun: 0, ao: 0, gi: 0, shadow: 0, rays: 0, bloom: 0, scene_shadow_cascades: 4, scene_shadow_chars: 1, scene_shadow_band: 1,
  scene_shadow_roll: SET_MAC ? 3 : 0, scene_shadow_fine: 0.004, scene_ao_res: 2, scene_gi_rate: 0, upscale_native: 0 };
const UPSCALE = SET_MAC ? [[0, "Off"], [1, "Spatial (MetalFX)"], [2, "Temporal (MetalFX, beta)"]]
  : IS_WIN ? [[0, "Off"], [1, "FSR 1"], [2, "FSR 4 / 3.1"]] : [[0, "Off"], [1, "FSR 1"]];
const MODERN = "The modern renderer's: read by a running game too.";
// the game's Config volumes, kept by host64 in modern.cfg for every character; unset, each keeps its own
const VOLUME = "For every character. Moving the slider in the game's Config moves this one too.";
const volume = { type: "range", min: 0, max: 100, step: 1, unset: "Character's" };

const SECTIONS = [
  { id: "display", title: "Display", rows: [
    { key: "window_mode", label: "Window mode", type: "select",
      options: [[1, "Window"], [2, "Borderless window"], [0, "Full screen"], [3, "Borderless full screen"]] },
    { keys: ["window_width", "window_height"], label: "Resolution", hint: "The window's size, or the screen mode in full screen.", type: "size", sizes: SIZES },
    { keys: ["menu_width", "menu_height"], label: "Menu size", hint: "The game's UI Scale: the menus are drawn at this size and scaled to the window, so smaller is larger on screen.", type: "size", sizes: MENU_SIZES },
    fx("Render scale", "render_scale", 1, { hint: SET_MAC ? "How many pixels the world is drawn with, against the window. Lower is faster. The menus stay sharp." : "How many pixels the world is drawn with, against the window. Lower is faster. The menus stay sharp. From the next start.",
      ...opt([0.5, "50%"], [0.67, "67%"], [0.85, "85%"], [1, "100%"], [1.5, "150%"]) }),
    mc("Interface shape", "ui_aspect", 0, { hint: "Keeps the menus in a box of this shape on a wide screen.", ...opt([0, "Full"], [16 / 9, "16:9"], [4 / 3, "4:3"]) }),
    { src: "modern", type: "fps", label: "Frame rate", hint: "In the world; the title and lobby stay at 30. 120, 144 and Uncapped only on clients that can run them (others stay at 60).", def: 60,
      options: [[30, "30 fps (as shipped)"], [60, "60 fps"], [120, "120 fps"], [144, "144 fps"], [0, "Uncapped"]] },
    fx("FPS counter", "fps", 1, { hint: "The frame rate in the screen's top left corner.", type: "toggle" }),
  ] },
  { id: "quality", title: "Quality", rows: [
    { src: "fx", type: "quality", label: "Overall quality", hint: "Sets the renderer, shadows, lighting and post effects at once. Classic is the game as it shipped, with nothing added. Low is lightest; Max has everything on.",
      options: [[CLASSIC, "Classic"], [0, "Low"], [1, "Medium"], [2, "Max"]] },
    fx("Renderer", "scene", 0, { norm: (x) => (x >= 0.5 ? 2 : 0), hint: "The game's own draws, as it shipped, or the modern renderer, lit per pixel.", ...opt([0, "Original"], [2, "Deferred (modern)"]) }),
    fx("Anti-aliasing", "aa", 1, { hint: "Smooths the world's jagged edges. Skipped while Temporal upscaling runs; it anti-aliases itself.", ...opt([0, "Off"], [1, "FXAA"]) }),
    fx("Texture filtering", "aniso", 16, { hint: "Sharper ground and walls at an angle.", ...opt([1, "Off"], [4, "4x"], [8, "8x"], [16, "16x"]) }),
    fx("Sharpening", "sharpen", 0.3, { hint: "Crisper detail over the whole screen.", ...slider(0, 1) }),
    fx("PS2 accuracy", "fix_ps2", 1, { hint: "Draws what the PC version got wrong as the PS2 does: metal's shine, summons' halos, Port Bastok's sea, menu buttons.", type: "toggle" }),
    fx("Draw distance", "draw", 0, { hint: "How far out the world is drawn.", unset: "Game's", ...slider(1, 6) }),
    fx("Character distance", "draw_entities", 0, { hint: "How far out characters are drawn.", unset: "Game's", ...slider(1, 4) }),
  ] },
  { id: "upscaling", title: "Upscaling", note: MODERN, rows: [
    fx("Upscaling", "upscale", 0, { hint: SET_MAC ? "Draws the world at fewer pixels and fills in the rest with MetalFX. Works when Render scale is under 100%. Temporal is sharper but new: thin posts can show dark specks." : "Draws the world at fewer pixels and makes it up to the window's, with Render scale under 100%. From the next start.", ...opt(...UPSCALE) }),
    fx("Upscale sharpening", "upscale_sharpen", 0.25, { hint: "Crisper detail after upscaling.", ...slider(0, 1) }),
  ] },
  { id: "color", title: "Color", note: MODERN, rows: [
    fx("High dynamic range", "scene_hdr", 0, { hint: "Bright lights keep their brightness past white, then roll off. Modern renderer.", type: "toggle" }),
    fx("Tone mapping", "tonemap", 0, { hint: "How the brightest parts roll off to white, with High dynamic range.", ...opt([0, "Neutral"], [1, "Soft"], [2, "Film"]) }),
    fx("Exposure", "exposure", 1, { hint: "How bright the whole scene is, with High dynamic range.", ...slider(0.5, 2) }),
    fx("Color grading", "grade", 1, { hint: "Richer color and contrast.", ...slider(0, 1) }),
    fx("Saturation", "sat", 1.25, { hint: "How strong the colors are, with Color grading.", ...slider(0.5, 1.5) }),
    fx("Contrast", "contrast", 0.4, { hint: "Darker darks and brighter lights, with Color grading.", ...slider(0, 0.5) }),
  ] },
  { id: "shadows", title: "Shadows", note: MODERN, rows: [
    { head: "Sun and moon" },
    fx("Shadows", "scene_shadows", 0, { hint: "How dark the sun's and moon's shadows are. Off at the left.", ...slider(0, 1) }),
    fx("Softness", "shadow_softness", 1, { hint: "Sharp where things meet the ground, softer farther out.", ...slider(0, 3) }),
    fx("Sun size", "sun_size", 2, { hint: "A larger sun softens shadows more.", ...slider(0.5, 6) }),
    fx("Soft quality", "shadow_soft_q", 2, { hint: "How many samples a soft edge takes. Hard takes one and is lightest on the GPU.", ...opt([0, "Hard"], [1, "Low"], [2, "High"]) }),
    fx("Detail", "scene_shadow_size", 2048, { hint: "Sharper shadows close up; more video memory.", ...opt([1024, "Low"], [1536, "Medium"], [2048, "Normal"], [4096, "High"], [8192, "Ultra"]) }),
    { head: "Night and lamps" },
    fx("Moon shadows", "moon_shadow", 0.7, { hint: "How dark the moon's shadows are next to the sun's.", ...slider(0, 1) }),
    fx("Lamp fill", "shadow_fill", 0.5, { hint: "How much a lamp's light fills the shadows round it.", ...slider(0, 2) }),
    fx("Lamp shadows", "scene_lamp_shadows", 4, { hint: "How many of the nearest lamps cast characters' shadows.", ...opt([0, "Off"], [1, "1"], [2, "2"], [4, "4"]) }),
    fx("Walls cast", "scene_lamp_zone", 1, { hint: "Walls and props cast lamp shadows too.", type: "toggle" }),
  ] },
  { id: "lighting", title: "Lighting", note: MODERN, rows: [
    { head: "Lamps and night" },
    fx("Lamp light", "scene_lamps", 0, { hint: "Every lit lamp and torch lights the world round it.", ...slider(0, 2) }),
    fx("Night brightness", "night_exposure", 0.6, { hint: "The moon and sky light at midnight. At the right: as the game has it.", ...slider(0.3, 1) }),
    fx("Night tint", "night_tint", 0.35, { hint: "A cool, grey moonlight at night.", ...slider(0, 1) }),
    { head: "Bounce light and occlusion" },
    fx("Bounce light", "scene_gi", 0, { hint: "Sunlit ground and walls light what stands near them.", ...slider(0, 2) }),
    fx("Bounce quality", "scene_gi_q", 2, opt([1, "Low"], [2, "High"], [3, "Per pixel"])),
    fx("Ambient occlusion", "scene_ao", 0, { hint: "Soft shade where surfaces meet.", ...slider(0, 1.5) }),
    fx("Occlusion quality", "scene_ao_q", 1, opt([1, "Low"], [2, "High"])),
    fx("Occlusion radius", "scene_ao_radius", 1, slider(0.25, 3)),
    { head: "Highlights" },
    fx("Highlights", "scene_spec", 0, { hint: "The sun's, moon's and lamps' glint on stone and armor.", ...slider(0, 2) }),
    fx("Wetness", "scene_spec_wet", 0, { hint: "Surfaces as if after rain.", ...slider(0, 1) }),
  ] },
  { id: "fog", title: "Fog", note: MODERN, rows: [
    fx("Modern fog", "fog_modern", 0, { hint: "Haze that scatters light instead of fading to grey. Off: the game's fog.", type: "toggle" }),
    fx("Density", "fog_density", 1, { hint: "How thick the haze is next to the game's fog distance.", ...slider(0.25, 3) }),
    fx("Ground fog", "fog_thin", 0.03, { hint: "How fast the haze thins as the ground rises.", ...slider(0, 0.15) }),
    fx("Lamp halos", "fog_lamps", 1.5, { hint: "Lamplight glowing in the haze.", ...slider(0, 3) }),
    fx("Volume", "fog_volume", 1, { hint: "Light shafts through the mist, shadowed by the world. Off is lighter on the GPU.", type: "toggle" }),
    fx("Drifting mist", "fog_ground", 0.5, { hint: "Patches of mist low over the ground, with Volume.", ...slider(0, 2) }),
  ] },
  { id: "post", title: "Post effects", note: MODERN, rows: [
    fx("Sun shafts", "post_shafts", 0, { hint: "Shafts of sunlight through the air.", ...slider(0, 2) }),
    fx("Shafts quality", "shafts_q", 2, opt([1, "Low"], [2, "High"])),
    fx("Bloom", "post_bloom", 0, { hint: "A glow round bright lights and the sky.", ...slider(0, 2) }),
    fx("Effect glow", "bloom_emissive_fx", 1.2, { hint: "How strongly spells and effects glow.", ...slider(0, 4) }),
    fx("Lamp glow", "bloom_emissive_lights", 1.5, { hint: "How strongly lamps and lanterns glow.", ...slider(0, 4) }),
    fx("Depth of field", "post_dof", 0, { hint: "Softens the far distance, keeping you sharp.", ...slider(0, 2) }),
    fx("Sharp distance", "dof_range", 50, { hint: "How far behind you the world stays sharp.", ...slider(10, 150) }),
  ] },
  { id: "water", title: "Nature", note: MODERN, rows: [
    fx("Modern water", "water", 1, { hint: "Water that bends and reflects the world, with foam at its edges.", type: "toggle" }),
    fx("Reflection", "water_reflect", 0.6, { hint: "How much of the sky the water mirrors.", ...slider(0, 1) }),
    fx("Sun highlight", "water_spec", 2, { hint: "The sun's glint on the water.", ...slider(0, 4) }),
    fx("Foam", "water_foam", 0.6, { hint: "Foam where the water meets the shore.", ...slider(0, 1) }),
    fx("Surface lift", "water_lift", 0.15, { hint: "Raises the water over shallow ground it would sink into.", ...slider(0, 0.5) }),
    fx("Grass", "grass", 0, { hint: "Tufts of grass on grassy ground around you.", type: "toggle" }),
    fx("Grass density", "grass_density", 4, { hint: "Tufts to a square yalm near you.", ...slider(1, 16) }),
    fx("Grass distance", "grass_radius", 40, { hint: "How far from you the grass grows, in yalms.", ...slider(10, 100) }),
    fx("Grass height", "grass_height", 0.5, { hint: "How tall the grass grows, in yalms.", ...slider(0.2, 1.5) }),
    fx("Grass wind", "grass_wind", 0.15, { hint: "How far the wind bends the grass. Still at the left.", ...slider(0, 0.5) }),
  ] },
  { id: "graphics", title: "Game graphics", rows: [
    { src: "launcher", type: "gfx", key: "gfx", label: "Graphics API", def: "",
      hint: "What the game draws with. Automatic is the client's own pick. From the next start." },
    { key: "mip_mapping", label: "Mip mapping", hint: "Smooths distant textures.", type: "select", options: [[0, "Off"], [1, "1"], [2, "2"], [3, "3"], [4, "4"], [5, "5"], [6, "6 (best)"]] },
    { key: "environment_animation", label: "Environment animation", hint: "Water, foliage and other moving scenery.", type: "select", options: opts("Off", "Normal", "Smooth") },
    { key: "bump_mapping", label: "Bump mapping", type: "toggle" },
    { key: "graphics_stabilization", label: "Graphics stabilization", hint: "Steadier picture on some cards, at some speed.", type: "toggle" },
    { key: "gpu_probe", label: "Exact sun occlusion", hint: "The sun's lens flare hides behind walls and hills; costs a few ms a frame.", type: "toggle" },
  ] },
  { id: "textures", title: "Textures", rows: [
    { key: "texture_compression", label: "Textures", hint: "The world's and the characters' textures; less compression looks sharper.", type: "select", options: opts("High compression", "Low compression", "Uncompressed") },
    { key: "map_compression", label: "Maps", hint: "The map menu's pictures.", type: "select", options: opts("Compressed", "Uncompressed") },
    { key: "font", label: "Fonts", hint: "The menus' and the chat log's text.", type: "select", options: opts("Compressed", "Uncompressed", "High quality") },
  ] },
  { id: "audio", title: "Audio", rows: [
    { key: "sound", label: "Sound", type: "toggle" },
    { key: "sound_in_background", label: "Play in the background", hint: "Keep the sound on while another window is in front.", type: "toggle" },
    { key: "max_sounds", label: "Simultaneous sounds", hint: "How many sound effects play at once.", type: "range", min: 12, max: 20, step: 1 },
    mc("Music volume", "music_volume", -1, { hint: VOLUME, ...volume }),
    mc("Sound effects volume", "effects_volume", -1, { hint: VOLUME, ...volume }),
  ] },
  { id: "interface", title: "Interface", rows: [
    { key: "hardware_mouse", label: "Hardware mouse cursor", hint: "The system's cursor, drawn without the game's frame of lag.", type: "toggle" },
    { key: "simplified_ccs", label: "Simplified character creation", hint: "Lighter scenery behind character creation.", type: "toggle" },
    mc("Nameplate shape", "nameplates", 1, { hint: "Fixed keeps names over heads their 4:3 shape in a wide window; Stretched widens them as the game does.", ...opt([1, "Fixed"], [0, "Stretched"]) }),
    mc("Nameplate size", "nameplate_scale", 1, { hint: "How large the names over heads are.", pair: true, ...slider(0.5, 2) }),
    mc("High res glyphs", "hires_glyphs", 1, { hint: "The menus' and nameplates' letters redrawn to stay sharp at any menu size. Off: the game's own.", ...opt([1, "On"], [0, "Off"]) }),
    mc("Addon scale", "addon_scale", 1, { hint: "How large addons draw, apart from the menu size.", ...slider(0.5, 3) }),
    ...(SET_MAC ? [mc("Command key", "cmd_ctrl", 0, { hint: "Ctrl makes Command the game's Ctrl key, for keyboards without a right Ctrl.", ...opt([0, "Command"], [1, "Ctrl"]) })] : []),
  ] },
  { id: "menus", title: "Menus", note: "Items of the game's own menus, shown or hidden.", rows: [
    hide("Trust", 0, "In the combat menu and the main menu's Magic."),
    hide("Mounts", 7, "Mount in Abilities, the combat menu and the main menu."),
    hide("Geomancy", 1, "In the main menu's Magic."),
    hide("Master Levels", 3, "In the main menu's Status."),
    hide("Unity", 4, "In the main menu's Status."),
    hide("Job Points", 5, "In the main menu's Status."),
    hide("Alter Ego Points", 6, "In the main menu's Status."),
  ] },
  { id: "advanced", title: "Advanced", rows: [] },
];
let settingsSection = "display";
let adv = { fx: {}, modern: {} }; // fx.txt's and modern.cfg's lines (advanced_read)
let gfx = { backends: [], default: "", reported: false }; // gfx_backends: the Graphics API row's choices
const gfxTitle = (id) => gfx.backends.find((b) => b.id === id)?.title ?? id;

const sizeLabel = (s) => s[2] ?? `${s[0]} × ${s[1]}`;
const near = (a, b) => Math.abs(a - b) <= 1e-3 * Math.max(1, Math.abs(b));
const fxNum = (k) => (k in adv.fx ? parseFloat(adv.fx[k]) : FX_DEFAULTS[k] ?? 0);
// a file row's value: its line's, else its default; fps: 30 / 60 / the cap / 0 uncapped
function fileValue(r) {
  if (r.src === "launcher") return cfg[r.key] ?? r.def;
  const m = adv.modern;
  if (r.type === "fps") {
    const d = "fps_divisor" in m ? parseInt(m.fps_divisor, 10) : 1;
    return d === 2 ? 30 : d === 0 ? parseInt(m.fps_limit ?? "0", 10) || 0 : 60;
  }
  if (r.type === "hidebit") return (parseInt(m.hide ?? "0", 10) >> r.bit) & 1;
  if (r.type === "quality") {
    const is = (q) => QUALITY_KEYS.every((k, i) => near(fxNum(k), q[i]));
    const off = (k) => (k in adv.fx ? parseFloat(adv.fx[k]) : CLASSIC_OFF[k]) === 0;
    const q = QUALITY.findIndex((v, i) => is(v) && (i !== CLASSIC || Object.keys(CLASSIC_OFF).every(off)));
    return q < 0 && is(OLD_MEDIUM) ? 1 : q;
  }
  // render_scale's old name, which the game still reads with upscaling on
  if (r.key === "render_scale" && !("render_scale" in adv.fx) && "upscale_scale" in adv.fx && fxNum("upscale") >= 0.5)
    return parseFloat(adv.fx.upscale_scale);
  const line = adv[r.src][r.key];
  const x = line === undefined ? r.def : parseFloat(line); // nameplate_scale's "1.2x1.2": its first
  return r.norm ? r.norm(x) : x;
}
const rowKeys = (r) => r.keys ?? [r.key];
const rowUnset = (r, v) => r.unset && near(v, r.def); // draw distance, the volumes: the game's own until moved
function rowChanged(r) {
  if (r.head || r.type === "quality") return false;
  if (r.src === "launcher") return fileValue(r) !== r.def;
  if (r.src) return r.type === "fps" ? fileValue(r) !== 60 : r.type === "hidebit" ? fileValue(r) !== 0 : !near(fileValue(r), r.def);
  return rowKeys(r).some((k) => cfg.game[k] !== gameDefaults[k]);
}
function defaultText(r) {
  const d = r.src ? { [r.key]: r.def } : gameDefaults;
  if (r.type === "fps") return "60 fps";
  if (r.type === "gfx") return gfx.default ? `Automatic (${gfxTitle(gfx.default)})` : "Automatic";
  if (r.type === "hidebit") return "Shown";
  if (r.type === "toggle") return d[r.key] ? "On" : "Off";
  if (r.type === "select") return r.options.find((o) => near(o[0], d[r.key]))?.[1] ?? d[r.key];
  if (r.type === "size") return sizeLabel(r.sizes.find((s) => s[0] === d[r.keys[0]] && s[1] === d[r.keys[1]]) ?? [d[r.keys[0]], d[r.keys[1]]]);
  if (r.unset) return `the ${r.unset.toLowerCase()} own`;
  return String(d[r.key]);
}

