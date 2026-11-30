// The tray panel. Port of PopoverView / SiteRow / WarpCard in ../../../Sources/Views.swift:
// same structure, states and wording.
"use strict";

const $ = (id) => document.getElementById(id);
let S = null;            // last State from the backend
let lastHeight = 0;
let lastRows = "";
let lastWarp = "";

// ---------- Derived text (Views.swift: symbol, tint, headline, subline) ----------

const kind = (s) => s.phase.kind;
const isOn = (s) => kind(s) === "on" || kind(s) === "starting";
const passCount = (s) => s.results.filter((r) => r.verdict === "pass").length;

function look(s) {
  const n = s.results.length, pass = passCount(s);
  switch (kind(s)) {
    case "off": return { icon: ICON.shieldSlash, tint: "c-2" };
    case "starting": return { icon: ICON.shield, tint: "c-accent" };
    case "stopping": return { icon: ICON.shield, tint: "c-2" };
    case "failed": return { icon: ICON.shieldX, tint: "c-red" };
    default:
      if (n === 0) return { icon: ICON.shield, tint: "c-accent" };
      if (pass === n) return { icon: ICON.shieldCheck, tint: "c-green" };
      if (pass === 0) return { icon: ICON.shieldX, tint: "c-red" };
      return { icon: ICON.shieldBang, tint: "c-orange" };
  }
}

function headline(s) {
  return { off: "Bypass is off", starting: "Turning on…", stopping: "Turning off…", failed: "Stopped after an error", on: "Bypass is on" }[kind(s)];
}

function subline(s) {
  switch (kind(s)) {
    case "off": return "Traffic goes direct.";
    case "starting": case "stopping": return "Updating the proxy settings.";
    case "failed": return "Proxy settings restored.";
    default:
      if (s.results.length === 0) return s.checking ? "Checking the test sites…" : "Routing web traffic through ByeDPI.";
      return `${passCount(s)} of ${s.results.length} test sites open`;
  }
}

function ago(t) {
  const s = Math.floor(Date.now() / 1000 - t);
  if (s < 20) return "just now";
  if (s < 60) return `${Math.floor(s / 10) * 10} s ago`;
  if (s < 3600) return `${Math.floor(s / 60)} min ago`;
  return `${Math.floor(s / 3600)} h ago`;
}

const VERDICT = {
  pass: { icon: ICON.pass, tint: "c-green", label: "Open" },
  blocked: { icon: ICON.blocked, tint: "c-red", label: "Blocked" },
  unreachable: { icon: ICON.unreachable, tint: "c-orange", label: "Unreachable" },
};

function shortDetail(r) {
  switch (r.detail) {
    case "connection reset after the TLS hello": return "reset";
    case "no answer (timed out)": return "timed out";
    case "proxy could not connect (IP block or no network)": return "no route";
    default: return r.detail;
  }
}

// ---------- Rendering ----------

function banner(color, icon, text, action) {
  const btn = action ? `<button class="btn small" data-action="${action.id}">${esc(action.title)}</button>` : "";
  return `<div class="banner ${color}">${icon}<div class="text">${esc(text)}</div>${btn}</div>`;
}

function renderHeader(s) {
  const l = look(s);
  const badge = $("badge");
  if (badge.dataset.key !== l.icon + l.tint) {
    badge.dataset.key = l.icon + l.tint;
    badge.className = `badge ${l.tint}`;
    badge.innerHTML = l.icon;
  }
  $("headline").textContent = headline(s);
  $("subline").textContent = subline(s);
  const busy = $("busy");
  busy.hidden = !s.busy;
  if (s.busy && !busy.firstChild) busy.innerHTML = ring();
  const sw = $("switch");
  sw.setAttribute("aria-checked", String(isOn(s)));
  sw.disabled = s.busy;
}

function renderBanners(s) {
  let html = "";
  if (kind(s) === "failed") {
    html += banner("red", ICON.bang, s.phase.message || "", { id: "retry", title: "Try Again" });
  }
  if (s.note && kind(s) === "on") html += banner("orange", ICON.info, s.note);
  const b = $("banners");
  if (b.innerHTML !== html) b.innerHTML = html;
}

function row(host, result, direct, pending) {
  let status, cls = "row", tail = "", title = host;
  if (result) {
    const v = VERDICT[result.verdict] || VERDICT.unreachable;
    status = `<span class="status ${v.tint}">${v.icon}</span>`;
    title = `${v.label}: ${result.detail}`;
    if (result.verdict !== "pass") tail = `<span class="detail ${v.tint}">${esc(shortDetail(result))}</span>`;
  } else if (pending) {
    status = `<span class="status">${ring("small")}</span>`;
    cls += " muted";
  } else {
    status = `<span class="status empty">${ICON.empty}</span>`;
    cls += " muted";
  }
  const chip = direct && direct.verdict === "pass"
    ? `<span class="chip" title="This site also opened without the bypass, so it isn't blocked on this network.">open directly too</span>` : "";
  return `<div class="${cls}" title="${esc(title)}">${status}<span class="host">${esc(host)}</span>${chip}${tail}</div>`;
}

function renderSites(s) {
  const k = kind(s);
  let html;
  if (s.results.length === 0) {
    const pending = k === "on" || k === "starting";
    html = s.sites.map((h) => row(h, null, null, pending)).join("");
  } else {
    html = s.results.map((r) => row(r.host, r, s.direct_results.find((d) => d.host === r.host), false)).join("");
  }
  if (html !== lastRows) { $("site-list").innerHTML = html; lastRows = html; }

  renderAgo();
  const checking = $("check-busy");
  checking.hidden = !s.checking;
  if (s.checking && !checking.firstChild) checking.innerHTML = ring("tiny");
  const refresh = $("refresh");
  refresh.hidden = s.checking;
  refresh.disabled = k !== "on";
  $("hint").hidden = !(k === "off" || k === "failed");
}

function renderAgo() {
  const a = $("ago");
  if (S && S.last_check) {
    a.textContent = ago(S.last_check);
    a.title = "Last checked " + new Date(S.last_check * 1000).toLocaleTimeString();
    a.hidden = false;
  } else {
    a.hidden = true;
  }
}

function renderWarp(s) {
  const card = $("warp");
  const w = s.warp;
  if (!w.installed) { card.hidden = true; return; }
  card.hidden = false;
  const busy = w.busy;
  const st = w.status;
  const connectedOrTrying = st === "Connected" || st === "Connecting";

  let icon;
  if (busy) icon = ICON.cloud;
  else if (st === "Connected") icon = ICON.cloudCheck;
  else if (st === "Connecting") icon = ICON.cloudUp;
  else if (st == null) icon = w.loaded ? ICON.cloudBang : ICON.cloud;
  else icon = ICON.cloudSlash;

  const tint = busy ? "c-accent" : st === "Connected" ? "c-green" : st === "Connecting" ? "c-orange" : "c-2";

  let title;
  if (busy) title = busy;
  else if (st === "Connected") title = "Connected";
  else if (st === "Connecting") title = "Trying to connect";
  else if (st != null) title = st;
  else title = w.loaded ? "Not answering" : "Checking…";

  const ep = w.endpoint ? `via ${w.endpoint}` : null;
  let detail;
  if (busy) detail = "This can take a few minutes.";
  else if (st === "Connected") detail = [ep, "all traffic goes through Cloudflare"].filter(Boolean).join(", ");
  else if (st === "Connecting") detail = w.endpoint == null ? "Its default addresses may be blocked here." : ep;
  else if (st == null) detail = w.loaded ? "warp-cli did not answer." : "";
  else detail = w.endpoint ? `Endpoint override: ${w.endpoint}` : "Hides names and destinations from the network.";

  let action;
  if (busy) action = ring();
  else if (connectedOrTrying) action = `<button class="btn small" data-action="warp-disconnect">Disconnect</button>`;
  else action = `<button class="btn small accent" data-action="warp-connect"${w.loaded ? "" : " disabled"}>Connect</button>`;

  const html =
    `<div class="section-head"><span class="section-title">Cloudflare WARP</span></div>` +
    `<div class="warp-row"><span class="glyph ${tint}">${icon}</span>` +
    `<div class="text"><div class="warp-title">${esc(title)}</div>` +
    (detail ? `<div class="warp-detail">${esc(detail)}</div>` : "") + `</div>` +
    `<div class="action">${action}</div></div>` +
    (w.message ? banner("orange", ICON.bang, w.message) : "") +
    (busy ? "" : `<button class="link" data-action="warp-find" title="Tries WARP endpoints over WireGuard until one connects. Can take a few minutes.">Find a working endpoint</button>`);
  if (html !== lastWarp) { card.innerHTML = html; lastWarp = html; }
}

function render(s) {
  S = s;
  renderHeader(s);
  renderBanners(s);
  renderSites(s);
  renderWarp(s);
  measure();
}

/** Tells the backend the content height so the window fits it (and stays above the tray). */
function measure() {
  const h = Math.ceil($("root").getBoundingClientRect().height);
  if (h > 0 && h !== lastHeight) {
    lastHeight = h;
    invoke("resize_panel", { height: h }).catch(console.error);
  }
}

// ---------- Actions ----------

const ACTIONS = {
  retry: () => send("set_on", true),
  "warp-connect": () => send("warp_connect"),
  "warp-disconnect": () => send("warp_disconnect"),
  "warp-find": () => send("warp_find"),
  settings: () => invoke("open_settings"),
  log: () => invoke("show_log"),
  quit: () => invoke("quit"),
};

function toggle() {
  if (!S || S.busy) return;
  const on = !isOn(S);
  $("switch").setAttribute("aria-checked", String(on)); // feels instant; the next state confirms
  send("set_on", on);
}

function checkNow() {
  if (S && kind(S) === "on" && !S.checking) send("check_now");
}

document.addEventListener("click", (e) => {
  const b = e.target.closest("[data-action]");
  if (b && !b.disabled && ACTIONS[b.dataset.action]) ACTIONS[b.dataset.action]();
});
$("switch").addEventListener("click", toggle);
$("refresh").addEventListener("click", checkNow);

document.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();
  if (e.key === "Escape") { e.preventDefault(); invoke("hide_panel"); }
  else if (ctrl && k === "t") { e.preventDefault(); toggle(); }
  else if (ctrl && k === "r") { e.preventDefault(); checkNow(); }
  else if (ctrl && k === ",") { e.preventDefault(); invoke("open_settings"); }
  else if (ctrl && k === "q") { e.preventDefault(); invoke("quit"); }
});

// ---------- Static bits ----------

(function footer() {
  const labels = { settings: [ICON.gear, "Settings…"], log: [ICON.doc, "Log"], quit: [ICON.power, "Quit"] };
  for (const b of document.querySelectorAll(".foot-btn")) {
    const [icon, text] = labels[b.dataset.action];
    b.innerHTML = `${icon}<span>${text}</span>`;
  }
  $("refresh").innerHTML = ICON.refresh;
})();

// ---------- Start ----------

(async function start() {
  await listen("state", render);
  await listen("panel-shown", () => {
    renderAgo();
    lastHeight = 0;
    measure();
    if (CFG.screenshot) {
      const theme = document.documentElement.classList.contains("dark") ? "dark" : "light";
      setTimeout(() => invoke("snap", { name: `panel-${CFG.demo}-${theme}` }).catch(console.error), 700);
    }
  });
  new ResizeObserver(measure).observe($("root"));
  setInterval(renderAgo, 15000);
  try {
    render(await invoke("get_state"));
  } catch (e) {
    console.error(e);
    measure();
  }
})();
