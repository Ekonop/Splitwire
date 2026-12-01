// The tray panel. WARP is the hero (its switch connects and disconnects Cloudflare WARP), the
// bypass (ByeDPI) a smaller card under it, then the test sites, collapsed by default.
// State events arrive every few seconds (WARP polling), so everything is diffed: the DOM
// only changes, and motion only plays, when what is shown really changed.
"use strict";

const $ = (id) => document.getElementById(id);
const REDUCED = window.matchMedia("(prefers-reduced-motion: reduce)");
const still = () => document.documentElement.classList.contains("still") || REDUCED.matches;

let S = null;            // last State from the backend
let lastHeight = 0;
let lockHeight = 0;      // while the sites card animates: the window keeps the larger height
let lastRows = "";
let sitesOpen = false;
let sitesAnim = 0;       // generation of the sites card animation; an older one's end is ignored

// ---------- Derived state ----------

const kind = (s) => s.phase.kind;
const bypassOn = (s) => kind(s) === "on" || kind(s) === "starting";
const passCount = (s) => s.results.filter((r) => r.verdict === "pass").length;
const warpConnected = (s) => !s.warp.busy && s.warp.status === "Connected";

/** The WARP switch is on while connected, trying to connect, or one of our connects runs. */
function warpOn(s) {
  const w = s.warp;
  if (w.stopping || w.job === "disconnect") return false;
  if (w.job) return true;
  return w.status === "Connected" || w.status === "Connecting";
}

/** The hero: orb look, headline, subline, switch. */
function warpView(s) {
  const w = s.warp, st = w.status;
  if (!w.installed) {
    const sub = w.get === "downloading" ? "Downloading Cloudflare's installer to your Downloads folder. It starts when it's done."
      : w.get === "installing" ? "Finish Cloudflare's installer (Windows asks for permission), then accept WARP's terms in its app. Splitwire picks it up from there."
      : "Get the free Cloudflare WARP app to send all traffic through Cloudflare. The bypass works without it.";
    return { orb: "missing", icon: ICON.cloudSlash, head: "WARP isn't installed", sub, sw: null };
  }
  if (w.stopping) return { orb: "busy", icon: ICON.cloud, head: "Turning off…", sub: "Stopping the connect. WARP ends off.", sw: { on: false, disabled: true } };
  if (w.job === "disconnect") return { orb: "busy", icon: ICON.cloud, head: "Turning off…", sub: "Disconnecting WARP.", sw: { on: false, disabled: true } };
  if (w.busy) {
    const sub = w.busy !== "Connecting…" ? w.busy
      : w.endpoint ? `Trying ${w.endpoint}…` : "Looking for an endpoint that gets through…";
    return { orb: "busy", icon: ICON.cloud, head: "Connecting…", sub, sw: { on: true, disabled: false } };
  }
  if (!w.loaded) return { orb: "off", icon: ICON.cloud, head: "WARP", sub: "Checking WARP…", sw: { on: false, disabled: true } };
  if (st == null) {
    return { orb: "error", icon: ICON.cloudBang, head: "WARP isn't answering",
      sub: "warp-cli did not answer. Is the Cloudflare WARP service running?", sw: { on: false, disabled: false } };
  }
  if (st === "Connected") {
    // The endpoint is in the card's foot.
    const sub = w.full_tunnel ? "All traffic goes through Cloudflare."
      : `In ${w.mode || "an unknown"} mode, so not all traffic goes through it.`;
    return { orb: "on", icon: ICON.cloudCheck, head: "WARP is on", sub, sw: { on: true, disabled: false } };
  }
  if (st === "Connecting") {
    return { orb: "busy", icon: ICON.cloud, head: "Connecting…",
      sub: w.endpoint ? `via ${w.endpoint}` : "Its default addresses may be blocked here. Try finding a working endpoint.",
      sw: { on: true, disabled: false } };
  }
  return { orb: "off", icon: ICON.cloud, head: "WARP is off",
    sub: st === "Disconnected" ? "Turn it on to send all traffic through Cloudflare." : `WARP says: ${st}`,
    sw: { on: false, disabled: false } };
}

/** The bypass card: status light and one line. */
function bypassView(s) {
  const n = s.results.length, pass = passCount(s);
  const ours = s.check_path === "bypass";
  switch (kind(s)) {
    case "off": return { dot: "", line: "Off. Turn it on if a site is still blocked." };
    case "starting": return { dot: "pending", line: "Turning on…" };
    case "stopping": return { dot: "pending", line: "Turning off…" };
    case "failed": return { dot: "red", line: "Stopped after an error. Proxy settings restored." };
    default:
      if (!ours || n === 0) return { dot: "green", line: s.checking ? "On. Checking the test sites…" : "On. Web traffic goes through ByeDPI." };
      return { dot: pass === n ? "green" : pass === 0 ? "red" : "amber", line: `On. ${pass} of ${n} test sites open` };
  }
}

/** The sites card's summary chip. */
function summary(s) {
  const n = s.results.length, pass = passCount(s);
  if (!s.check_path) return { text: waiting(s) ? "Waiting…" : "Off", tint: "" };
  if (n === 0) return { text: s.checking ? "Checking…" : "Not checked", tint: "" };
  return { text: `${pass} / ${n} open`, tint: pass === n ? "green" : pass === 0 ? "red" : "amber" };
}

/** Nothing to check through yet, but something is turning on. */
function waiting(s) {
  const w = s.warp;
  return kind(s) === "starting" || (!!w.job && w.job !== "disconnect" && !w.stopping) || (!w.busy && w.status === "Connecting");
}

/** Why the sites aren't checked. */
function hint(s) {
  const w = s.warp;
  if (waiting(s)) return "Checked once WARP or the bypass is on.";
  if (!w.busy && w.status === "Connected" && !w.full_tunnel) {
    return "WARP isn't carrying all traffic in this mode, so these aren't checked through it. Turn the bypass on to check them.";
  }
  return "Turn WARP or the bypass on to check these.";
}

function ago(t) {
  const s = Math.floor(Date.now() / 1000 - t);
  if (s < 20) return "just now";
  if (s < 60) return `${Math.floor(s / 10) * 10} s ago`;
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  return `${Math.floor(s / 3600)} h ago`;
}

const VERDICT = {
  pass: { dot: "green", label: "Open" },
  blocked: { dot: "red", label: "Blocked" },
  unreachable: { dot: "amber", label: "Unreachable" },
};

function shortDetail(r) {
  switch (r.detail) {
    case "connection reset after the TLS hello": return "reset";
    case "no answer (timed out)": return "timed out";
    case "proxy could not connect (IP block or no network)": return "no route";
    case "DNS lookup failed": return "no DNS";
    case "could not connect": return "no route";
    default: return r.detail;
  }
}

// ---------- Small DOM helpers ----------

/** Sets text with the slide: old up and out, new up and in. No motion the first time. */
function swapText(el, text) {
  if (el.dataset.text === text) return;
  const first = el.dataset.text === undefined;
  el.dataset.text = text;
  const span = document.createElement("span");
  span.className = "swap";
  span.textContent = text;
  if (first || still()) { el.replaceChildren(span); return; }
  for (const old of el.querySelectorAll(".swap:not(.out)")) {
    old.classList.add("out");
    old.setAttribute("aria-hidden", "true");
    setTimeout(() => old.remove(), 260);
  }
  span.classList.add("in");
  el.appendChild(span);
  void span.offsetWidth; // start from .in
  span.classList.remove("in");
}

function setHtml(el, html) {
  if (el.dataset.html !== html) { el.dataset.html = html; el.innerHTML = html; }
}

function banner(color, icon, text, action) {
  const btn = action ? `<button class="btn small" data-action="${action.id}">${esc(action.title)}</button>` : "";
  return `<div class="banner ${color}">${icon}<div class="text">${esc(text)}</div>${btn}</div>`;
}

// ---------- Rendering ----------

function renderHero(s) {
  const v = warpView(s);
  const orb = $("orb");
  const orbKey = v.orb + "|" + v.icon;
  if (orb.dataset.key !== orbKey) {
    const wasOn = orb.classList.contains("on");
    orb.dataset.key = orbKey;
    orb.className = `orb ${v.orb}`;
    $("orb-glyph").innerHTML = v.icon;
    if (v.orb === "on" && !wasOn && orb.dataset.seen && !still()) {
      orb.classList.add("pop");
      setTimeout(() => orb.classList.remove("pop"), 650);
    }
    orb.dataset.seen = "1";
  }
  swapText($("headline"), v.head);
  swapText($("subline"), v.sub);

  const sw = $("warp-switch");
  sw.hidden = !v.sw;
  if (v.sw) {
    sw.setAttribute("aria-checked", String(v.sw.on));
    sw.disabled = v.sw.disabled;
  }
  const get = $("get-warp");
  get.hidden = s.warp.installed;
  if (!get.hidden) {
    const g = s.warp.get;
    const text = g === "downloading" ? `Downloading… ${s.warp.get_mb} MB` : g === "installing" ? "Installer is open…" : "Get Cloudflare WARP";
    if (get.textContent !== text) get.innerHTML = `<span>${text}</span>`;
    get.disabled = g !== "idle";
  }

  const w = s.warp;
  const foot = $("hero-foot");
  foot.hidden = !w.installed || !w.loaded;
  if (!foot.hidden) {
    $("endpoint").textContent = w.endpoint || "WARP's default";
    $("endpoint").title = w.endpoint
      ? `Saved in the WARP client's settings by the endpoint search. It only affects WARP, not other connections. To remove it: warp-cli tunnel endpoint reset`
      : "WARP picks its own address. If it never connects here, find a working endpoint.";
    $("endpoint-note").textContent = w.endpoint ? "Saved in WARP's own settings by the endpoint search. It only affects WARP, not your other connections." : "";
    $("warp-find").disabled = !!w.busy;
  }
  setHtml($("warp-banner"), w.message ? banner("amber", ICON.bang, w.message) : "");
}

function renderBypass(s) {
  const v = bypassView(s);
  const dot = $("bypass-dot");
  const cls = `dot ${v.dot}`.trim();
  if (dot.className !== cls) dot.className = cls;
  swapText($("bypass-line"), v.line);
  const busy = $("busy");
  busy.hidden = !s.busy;
  if (s.busy && !busy.firstChild) busy.innerHTML = ring();
  const sw = $("bypass-switch");
  sw.setAttribute("aria-checked", String(bypassOn(s)));
  sw.disabled = s.busy;

  let html = "";
  if (kind(s) === "failed") html += banner("red", ICON.bang, s.phase.message || "", { id: "retry", title: "Try Again" });
  if (s.note && kind(s) === "on") html += banner("amber", ICON.info, s.note);
  setHtml($("banners"), html);
}

function row(host, result, pending, i) {
  let dot = "", cls = "row", verdict = "", title = host;
  if (result) {
    const v = VERDICT[result.verdict] || VERDICT.unreachable;
    dot = v.dot;
    title = `${host}: ${v.label} (${result.detail})`;
    verdict = result.verdict === "pass"
      ? `<span class="verdict">${v.label}</span>`
      : `<span class="verdict bad c-${v.dot}">${esc(shortDetail(result))}</span>`;
  } else {
    dot = pending ? "pending" : "";
    cls += " muted";
  }
  return `<div class="${cls}" style="--i:${i}" title="${esc(title)}"><span class="dot ${dot}"></span>` +
    `<span class="host">${esc(host)}</span>${verdict}</div>`;
}

function renderSites(s) {
  const sum = summary(s);
  const chip = $("summary");
  const chipCls = `chip ${sum.tint}`.trim();
  if (chip.className !== chipCls) chip.className = chipCls;
  if (chip.textContent !== sum.text) chip.textContent = sum.text;

  let html;
  if (s.results.length === 0) {
    const pending = !!s.check_path || kind(s) === "starting";
    html = s.sites.map((h, i) => row(h, null, pending && s.checking, i)).join("");
  } else {
    html = s.results.map((r, i) => row(r.host, r, false, i)).join("");
  }
  if (html !== lastRows) {
    lastRows = html;
    const list = $("site-list");
    list.innerHTML = html;
    if (sitesOpen && !still()) for (const r of list.children) r.classList.add("enter");
  }

  $("hint").hidden = !!s.check_path;
  if (!s.check_path) $("hint").textContent = hint(s);
  renderVia();
  const checking = $("check-busy");
  checking.hidden = !s.checking;
  if (s.checking && !checking.firstChild) checking.innerHTML = ring("small");
  const refresh = $("refresh");
  refresh.hidden = s.checking;
  refresh.disabled = !s.check_path;
}

function renderVia() {
  const el = $("via");
  if (!S || !S.check_path) { el.textContent = ""; return; }
  const path = S.check_path === "bypass" ? "Through the bypass" : "Through WARP";
  el.textContent = S.last_check ? `${path} · ${ago(S.last_check)}` : path;
  el.title = S.last_check ? "Last checked " + new Date(S.last_check * 1000).toLocaleTimeString() : "";
}

function render(s) {
  S = s;
  renderHero(s);
  renderBypass(s);
  renderSites(s);
  measure();
}

// ---------- Sites card: expand / collapse ----------

function setSitesOpen(open, animate = true) {
  if (open === sitesOpen) return;
  sitesOpen = open;
  const card = $("sites"), body = $("sites-body");
  $("sites-head").setAttribute("aria-expanded", String(open));
  const gen = ++sitesAnim;
  if (!animate || still()) {
    card.classList.toggle("open", open);
    body.style.height = "";
    lockHeight = 0;
    measure();
    return;
  }
  const from = body.getBoundingClientRect().height;
  const rootNow = $("root").getBoundingClientRect().height;
  card.classList.toggle("open", open);
  body.style.height = "";
  const to = open ? body.scrollHeight : 0;
  // The window takes the larger of the two heights for the whole animation (anchored at the
  // bottom, the content moves up into it), then fits again.
  lockHeight = Math.ceil(rootNow + Math.max(0, to - from));
  measure();
  body.style.height = `${from}px`;
  void body.offsetHeight;
  body.style.height = `${to}px`;
  if (open) for (const r of $("site-list").children) r.classList.add("enter");
  let done = false;
  const finish = () => {
    if (done) return;
    done = true;
    body.removeEventListener("transitionend", onEnd);
    if (gen !== sitesAnim) return; // a newer toggle owns the height and the lock
    body.style.height = "";
    lockHeight = 0;
    measure();
  };
  const onEnd = (e) => { if (e.target === body && e.propertyName === "height") finish(); };
  body.addEventListener("transitionend", onEnd);
  setTimeout(finish, 600);
}

/** Tells the backend the content height so the window fits it (and stays above the tray). */
function measure() {
  const h = Math.max(lockHeight, Math.ceil($("root").getBoundingClientRect().height));
  if (h > 0 && h !== lastHeight) {
    lastHeight = h;
    invoke("resize_panel", { height: h }).catch(console.error);
  }
}

// ---------- Actions ----------

const ACTIONS = {
  retry: () => send("set_on", true),
  "warp-find": () => send("warp_find"),
  "get-warp": () => invoke("get_warp"),
  settings: () => invoke("open_settings"),
  log: () => invoke("show_log"),
  quit: () => invoke("quit"),
};

function toggleWarp() {
  if (!S || !S.warp.installed || $("warp-switch").disabled) return;
  const on = !warpOn(S);
  $("warp-switch").setAttribute("aria-checked", String(on)); // feels instant; the next state confirms
  send(on ? "warp_connect" : "warp_disconnect");
}

function toggleBypass() {
  if (!S || S.busy) return;
  const on = !bypassOn(S);
  $("bypass-switch").setAttribute("aria-checked", String(on));
  send("set_on", on);
}

function checkNow() {
  if (S && S.check_path && !S.checking) send("check_now");
}

document.addEventListener("click", (e) => {
  const b = e.target.closest("[data-action]");
  if (b && !b.disabled && ACTIONS[b.dataset.action]) ACTIONS[b.dataset.action]();
});
$("warp-switch").addEventListener("click", toggleWarp);
$("bypass-switch").addEventListener("click", toggleBypass);
$("refresh").addEventListener("click", checkNow);
$("sites-head").addEventListener("click", () => setSitesOpen(!sitesOpen));

document.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();
  if (e.key === "Escape") { e.preventDefault(); invoke("hide_panel"); }
  else if (ctrl && k === "t") { e.preventDefault(); toggleWarp(); }
  else if (ctrl && k === "b") { e.preventDefault(); toggleBypass(); }
  else if (ctrl && k === "r") { e.preventDefault(); checkNow(); }
  else if (ctrl && k === ",") { e.preventDefault(); invoke("open_settings"); }
  else if (ctrl && k === "q") { e.preventDefault(); invoke("quit"); }
});

// ---------- Static bits ----------

(function statics() {
  const labels = { settings: [ICON.gear, "Settings"], log: [ICON.doc, "Log"], quit: [ICON.power, "Quit"] };
  for (const b of document.querySelectorAll(".foot-btn")) {
    const [icon, text] = labels[b.dataset.action];
    b.innerHTML = `${icon}<span>${text}</span>`;
  }
  $("refresh").innerHTML = ICON.refresh;
  $("chevron").innerHTML = ICON.chevron;
  $("get-warp").title = "Downloads Cloudflare's WARP installer (about 70 MB) and starts it";
})();

// ---------- Start ----------

(async function start() {
  // Screenshots show the sites card open, so the rows can be checked.
  if (CFG.screenshot) setSitesOpen(true, false);
  await listen("state", render);
  await listen("panel-shown", () => {
    renderVia();
    lastHeight = 0;
    measure();
    if (CFG.screenshot) {
      const theme = document.documentElement.classList.contains("dark") ? "dark" : "light";
      setTimeout(() => invoke("snap", { name: `panel-${CFG.demo}-${theme}` }).catch(console.error), 700);
    }
  });
  new ResizeObserver(measure).observe($("root"));
  setInterval(renderVia, 15000);
  try {
    render(await invoke("get_state"));
  } catch (e) {
    console.error(e);
    measure();
  }
})();
