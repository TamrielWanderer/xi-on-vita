// The window with a controller (deck.rs sends its buttons as `pad` events): the d-pad or stick moves
// the focus to the nearest control that way, A presses it (a text field gets Steam's on-screen
// keyboard), B goes back (closes the browser, the sheet, the provider's panel), LB and RB step through
// the title row's buttons, Start plays. The arrow keys move the same way when no text field has the
// focus. On a Steam Deck in Game Mode the window is the whole screen and folders are picked with
// the browser here (pickFolder), not the system's dialog.
(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const html = document.documentElement;
  const FOCUSABLE = 'button, input, select, textarea, [tabindex]:not([tabindex="-1"])';
  let deck = false;

  invoke("platform_info").then((p) => {
    html.classList.add("os-" + p.os);
    deck = p.deck;
    if (deck) html.classList.add("deck", "pad");
  });

  const shown = (el) => {
    if (el.disabled || el.closest("[hidden]")) return false;
    // a closed <details> keeps its contents laid out, out of sight
    const closed = el.closest("details:not([open])");
    if (closed && !el.closest("summary")) return false;
    if (el.checkVisibility && !el.checkVisibility({ checkVisibilityCSS: true })) return false;
    const r = el.getBoundingClientRect();
    if (r.width < 1 || r.height < 1) return false;
    const st = getComputedStyle(el);
    return st.visibility !== "hidden" && st.display !== "none" && st.pointerEvents !== "none";
  };
  // the layer on top: the folder browser, a sheet, else the whole window
  const layer = () => {
    const b = document.getElementById("browser");
    if (b && !b.hidden) return b;
    const sheet = document.getElementById("sheet");
    if (sheet && !sheet.hidden) return sheet;
    return document.body;
  };
  const targets = () => [...layer().querySelectorAll(FOCUSABLE)].filter(shown);
  const typing = (el) => el && (el.tagName === "TEXTAREA" || (el.tagName === "INPUT" && !["checkbox", "radio", "range", "button", "submit"].includes(el.type)));

  // the focus, marked with a class too: :focus does not match while the window is in the background
  let marked = null;
  function focus(el) {
    if (!el) return;
    if (marked) marked.classList.remove("pad-focus");
    (marked = el).classList.add("pad-focus");
    el.focus({ preventScroll: true });
    el.scrollIntoView({ block: "nearest", inline: "nearest" });
  }

  // the nearest control the way dir goes: the gap to it that way, plus four times the gap across (none
  // when the two overlap across), so a wide field straight below beats a small box off to the side
  function move(dir) {
    const all = targets();
    const cur = document.activeElement;
    if (!cur || cur === document.body || !all.includes(cur)) {
      const play = document.getElementById("play");
      focus(all.includes(play) ? play : all[0]);
      return;
    }
    const a = cur.getBoundingClientRect();
    const vertical = dir === "up" || dir === "down";
    let best = null, score = Infinity;
    for (const el of all) {
      if (el === cur) continue;
      const b = el.getBoundingClientRect();
      // that way: it starts past this one's middle (a wide field above is not "to the right")
      const midx = a.left + a.width / 2, midy = a.top + a.height / 2;
      const that = dir === "down" ? b.top > midy : dir === "up" ? b.bottom < midy : dir === "right" ? b.left > midx : b.right < midx;
      if (!that) continue;
      const along = Math.max(0, dir === "down" ? b.top - a.bottom : dir === "up" ? a.top - b.bottom : dir === "right" ? b.left - a.right : a.left - b.right);
      const across = vertical ? Math.max(0, b.left - a.right, a.left - b.right) : Math.max(0, b.top - a.bottom, a.top - b.bottom);
      const off = vertical ? Math.abs(b.left - a.left) : Math.abs(b.top - a.top);
      const s = along + 4 * across + 0.05 * off;
      if (s < score) (score = s), (best = el);
    }
    if (best) focus(best);
  }

  function press() {
    const el = document.activeElement;
    if (!el || el === document.body) return move("down");
    if (typing(el)) {
      el.focus();
      invoke("show_keyboard");
      return;
    }
    if (el.tagName === "SELECT") {
      // a step through its options: the system's list is awkward with a controller
      const n = el.options.length;
      if (n) {
        el.selectedIndex = (el.selectedIndex + 1) % n;
        el.dispatchEvent(new Event("change", { bubbles: true }));
      }
      return;
    }
    if (el.tagName === "INPUT" && (el.type === "checkbox" || el.type === "radio")) {
      el.click();
      return;
    }
    el.click();
  }

  function back() {
    const b = document.getElementById("browser");
    if (b && !b.hidden) return closeBrowser(null);
    const sheet = document.getElementById("sheet");
    if (sheet && !sheet.hidden) {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
      return;
    }
    if (typeof PROV !== "undefined") PROV.hooks.padBack?.();
  }

  // LB / RB: the title row's buttons in turn
  function pills(step) {
    const ps = [...document.querySelectorAll(".pills .pill")].filter(shown);
    if (!ps.length || layer() !== document.body) return;
    const at = ps.indexOf(document.activeElement);
    const next = ps[(at + step + ps.length) % ps.length];
    focus(next);
  }

  function handle(button) {
    html.classList.add("pad");
    switch (button) {
      case "up": case "down": case "left": case "right": return move(button);
      case "a": return press();
      case "b": return back();
      case "lb": return pills(-1);
      case "rb": return pills(1);
      case "start": {
        const play = document.getElementById("play");
        if (layer() === document.body && play && shown(play)) play.click();
        return;
      }
      case "y": {
        if (typeof PROV !== "undefined") PROV.hooks.padY?.();
        return;
      }
    }
  }

  listen("pad", (e) => {
    // the game has the controller while the launcher is hidden
    if (document.hidden || !document.hasFocus()) return;
    handle(e.payload.button);
  });
  document.addEventListener("keydown", (e) => {
    if (typing(document.activeElement)) return;
    const dir = { ArrowUp: "up", ArrowDown: "down", ArrowLeft: "left", ArrowRight: "right" }[e.key];
    if (dir) {
      e.preventDefault();
      html.classList.add("pad");
      move(dir);
    }
  });
  document.addEventListener("mousemove", () => html.classList.remove("pad"));

  /* --- the folder browser --------------------------------------------------------------------------- */
  let resolveBrowser = null;
  let found = null; // find_games' answer, once

  function closeBrowser(path) {
    const b = document.getElementById("browser");
    if (b) b.hidden = true;
    const r = resolveBrowser;
    resolveBrowser = null;
    if (r) r(path);
  }

  function row(label, cls, onClick) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "browser-row " + (cls || "");
    btn.textContent = label;
    btn.addEventListener("click", onClick);
    return btn;
  }

  async function show(path) {
    const b = document.getElementById("browser");
    const list = b.querySelector(".browser-list");
    let at;
    try {
      at = await invoke("list_dirs", { path });
    } catch (err) {
      b.querySelector(".browser-path").textContent = String(err);
      return;
    }
    b.querySelector(".browser-path").textContent = at.path;
    b.querySelector(".browser-note").textContent = at.game ? "FINAL FANTASY XI is in this folder." : "";
    const use = b.querySelector(".browser-use");
    use.onclick = () => closeBrowser(at.path);
    list.innerHTML = "";
    if (path === "" && found && found.length) {
      const h = document.createElement("div");
      h.className = "browser-head";
      h.textContent = "Found";
      list.append(h);
      for (const g of found) list.append(row(g, "found", () => closeBrowser(g)));
      const h2 = document.createElement("div");
      h2.className = "browser-head";
      h2.textContent = at.path;
      list.append(h2);
    }
    if (at.parent) list.append(row("↑ Up", "up", () => show(at.parent)));
    for (const d of at.dirs) list.append(row(d, "", () => show(at.path.replace(/\/$/, "") + "/" + d)));
    focus(targets()[0]);
  }

  function ensureBrowser() {
    if (document.getElementById("browser")) return;
    const b = document.createElement("div");
    b.id = "browser";
    b.className = "browser glass";
    b.hidden = true;
    b.innerHTML =
      '<div class="browser-top"><span class="browser-title">Choose a folder</span><span class="browser-path mono dim small"></span></div>' +
      '<p class="browser-note dim small"></p><div class="browser-list"></div>' +
      '<div class="browser-foot"><button type="button" class="button browser-cancel">Cancel</button>' +
      '<button type="button" class="button strong browser-use">Use this folder</button></div>';
    document.body.append(b);
    b.querySelector(".browser-cancel").addEventListener("click", () => closeBrowser(null));
  }

  // A folder: the browser here on a Deck (or with a controller in hand), else the system's dialog.
  window.pickFolder = async function pickFolder() {
    if (!deck && !html.classList.contains("pad")) {
      return window.__TAURI__.dialog.open({ directory: true, multiple: false });
    }
    ensureBrowser();
    document.getElementById("browser").hidden = false;
    if (found == null) {
      document.querySelector("#browser .browser-note").textContent = "Looking for FINAL FANTASY XI…";
      found = await invoke("find_games").catch(() => []);
    }
    await show("");
    return new Promise((r) => (resolveBrowser = r));
  };
})();
