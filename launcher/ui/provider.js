// The account provider's part of the window (docs/provider.md). The provider ships a style sheet,
// HTML templates and a script. This file loads them and gives the script `window.xi`; the launcher's
// own scripts ask the provider's hooks (`PROV`) for anything that depends on an account's kind.
// Without a provider, `PROV.kind` is null and every account is a LandSandBoat one.
const PROV = {
  manifest: null,
  kind: null,
  label: "",
  hooks: {},
  listeners: {},
  ready: null,
};

// whether an account belongs to the provider
const isProv = (a) => !!a && a.kind !== "lsb";
// a hook's answer for an account of the provider's, else `fallback`
const hook = (name, a, fallback, ...rest) => {
  const h = PROV.hooks[name];
  return h && isProv(a) ? (h(a, ...rest) ?? fallback) : fallback;
};
// a hook that every account hears about
const notify = (name, ...args) => {
  try {
    PROV.hooks[name]?.(...args);
  } catch (err) {
    console.error(`provider hook ${name}:`, err);
  }
};

window.xi = {
  invoke: (method, args) => window.__TAURI__.core.invoke("provider_call", { method, args: args ?? {} }),
  on(event, fn) {
    (PROV.listeners[event] ||= []).push(fn);
  },
  toast: (msg, opts) => window.toast?.(msg, opts),
  setHooks(h) {
    Object.assign(PROV.hooks, h);
  },
  // the launcher's own state, read-only for the provider
  accounts: () => cfg?.accounts ?? [],
  selected: () => (typeof account === "function" ? account() : null),
  phase: () => phase,
  // saves one account the provider changed (a portrait it took from the server, say)
  async saveAccount(a) {
    const i = cfg.accounts.findIndex((x) => x.id === a.id);
    if (i >= 0) cfg.accounts[i] = a;
    await save();
    render();
  },
  render: () => render(),
  $: (s) => document.querySelector(s),
};

// the provider's window code runs from a custom scheme: the page allows no inline scripts
const PROVIDER_ORIGIN = /Windows/.test(navigator.userAgent) ? "http://provider.localhost/" : "provider://localhost/";

PROV.ready = (async () => {
  let m = null;
  try {
    m = await window.__TAURI__.core.invoke("provider_manifest");
  } catch {}
  if (!m) return;
  PROV.manifest = m;
  PROV.kind = m.kind;
  PROV.label = m.label || m.kind;
  window.__TAURI__.event.listen("provider-event", ({ payload }) => {
    for (const fn of PROV.listeners[payload.event] || []) fn(payload.data);
  });
  const ui = m.ui || {};
  if (ui.css) {
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.href = PROVIDER_ORIGIN + "ui.css";
    document.head.append(link);
  }
  if (ui.html) {
    const holder = document.createElement("div");
    holder.id = "xi-provider-root";
    holder.innerHTML = ui.html;
    document.body.append(holder);
  }
  if (ui.js) {
    await new Promise((resolve) => {
      const s = document.createElement("script");
      s.src = PROVIDER_ORIGIN + "ui.js";
      s.onload = s.onerror = resolve;
      document.body.append(s);
    });
  }
})();
