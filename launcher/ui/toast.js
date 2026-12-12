// Toasts: short notes that drop in at the top of the window and leave on their own. Used by the
// desktop page (main.js, wizard.js) and the phone page (mobile.js).
//
// toast(text, { kind, key, title, ms }) shows one. kind is "error", "ok" or "info". A toast with the
// same key (by default its kind and text) is updated and nudged instead of shown twice. Errors stay
// longer, and a toast waits while the pointer is on it. toast.dismiss(key) takes one away.
// toast.texts() lists what is showing, oldest first, for tests.
(() => {
  const MAX = 4;
  const ICONS = {
    error: '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="7.5"/><path d="M10 6v4.6M10 13.6v.01"/></svg>',
    ok: '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="7.5"/><path d="M6.6 10.3l2.3 2.3 4.6-4.9"/></svg>',
    info: '<svg viewBox="0 0 20 20"><circle cx="10" cy="10" r="7.5"/><path d="M10 9v4.6M10 6.4v.01"/></svg>',
  };
  // Long text (a build log, say) shows its first lines, and the rest behind Details.
  const SHORT = 220;
  const live = new Map(); // key -> element

  let box = null;
  function host() {
    if (box) return box;
    box = document.createElement("div");
    box.id = "toasts";
    box.className = "toasts";
    document.body.append(box);
    return box;
  }

  const lasts = (kind, text) => (kind === "error" ? Math.min(20000, 7000 + text.length * 40) : 4200);

  function fill(el, text, title) {
    const long = text.length > SHORT || text.split("\n").length > 3;
    el.querySelector(".toast-title").textContent = title || "";
    el.querySelector(".toast-title").hidden = !title;
    el.querySelector(".toast-text").textContent = long ? text.slice(0, SHORT).split("\n").slice(0, 3).join("\n").trimEnd() + "…" : text;
    const more = el.querySelector(".toast-more");
    more.hidden = !long;
    more.textContent = "Details";
    el.querySelector(".toast-detail").textContent = long ? text : "";
    el.querySelector(".toast-detail").hidden = true;
    el.dataset.text = text;
  }

  // Restarts the timer bar. Its animation ending is what dismisses the toast.
  function arm(el, ms) {
    const bar = el.querySelector(".toast-timer");
    bar.style.animation = "none";
    void bar.offsetWidth;
    bar.style.animation = "";
    bar.style.setProperty("--ms", ms + "ms");
  }

  function nudge(el) {
    el.classList.remove("nudge");
    void el.offsetWidth;
    el.classList.add("nudge");
  }

  function leave(el) {
    if (!el.isConnected || el.classList.contains("leaving")) return;
    el.classList.add("leaving");
    if (live.get(el.dataset.key) === el) live.delete(el.dataset.key);
    // Collapse its height too, so the ones below slide up instead of jumping.
    const h = el.offsetHeight;
    const anim = el.animate?.(
      [
        { height: h + "px", opacity: 1, transform: "none" },
        { height: "0px", opacity: 0, transform: "translateY(-10px) scale(.96)" },
      ],
      { duration: matchMedia("(prefers-reduced-motion: reduce)").matches ? 1 : 260, easing: "cubic-bezier(.4, 0, .2, 1)" },
    );
    // A window that is not drawn never finishes the animation.
    const gone = () => el.remove();
    if (anim) anim.onfinish = gone;
    setTimeout(gone, anim ? 400 : 0);
  }

  function toast(text, opts = {}) {
    text = String(text ?? "").trim();
    if (!text) return null;
    const kind = ICONS[opts.kind] ? opts.kind : "info";
    const key = opts.key || kind + ":" + text;
    const ms = opts.ms || lasts(kind, text);
    let el = live.get(key);
    if (el) {
      el.className = "toast " + kind;
      el.querySelector(".toast-icon").innerHTML = ICONS[kind];
      fill(el, text, opts.title);
      arm(el, ms);
      nudge(el);
      return el;
    }
    el = document.createElement("div");
    el.className = "toast " + kind;
    el.dataset.key = key;
    el.setAttribute("role", kind === "error" ? "alert" : "status");
    el.innerHTML =
      '<div class="toast-card"><span class="toast-icon"></span><div class="toast-body"><b class="toast-title"></b>' +
      '<span class="toast-text"></span><button type="button" class="toast-more"></button><pre class="toast-detail"></pre></div>' +
      '<button type="button" class="toast-close" aria-label="Dismiss"><svg viewBox="0 0 10 10"><path d="M2 2l6 6M8 2l-6 6"/></svg></button>' +
      '<span class="toast-timer"></span></div>';
    el.querySelector(".toast-icon").innerHTML = ICONS[kind];
    fill(el, text, opts.title);
    el.querySelector(".toast-close").addEventListener("click", () => leave(el));
    el.querySelector(".toast-more").addEventListener("click", (e) => {
      const d = el.querySelector(".toast-detail");
      d.hidden = !d.hidden;
      e.target.textContent = d.hidden ? "Details" : "Less";
      el.querySelector(".toast-text").hidden = !d.hidden;
      // Reading the details keeps it up until it is closed.
      el.classList.add("held");
    });
    el.querySelector(".toast-timer").addEventListener("animationend", () => leave(el));
    live.set(key, el);
    const list = host();
    list.append(el);
    arm(el, ms);
    const shown = [...list.children].filter((t) => !t.classList.contains("leaving"));
    for (const old of shown.slice(0, Math.max(0, shown.length - MAX))) leave(old);
    return el;
  }

  toast.dismiss = (key) => {
    const el = live.get(key);
    if (el) leave(el);
  };
  toast.texts = () => [...(box?.children || [])].filter((t) => !t.classList.contains("leaving")).map((t) => t.dataset.text);
  window.toast = toast;
})();
