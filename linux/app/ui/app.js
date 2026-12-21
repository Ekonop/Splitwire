// Linux tray panel. Every view is rendered from the daemon's `status` JSON: the state
// machine, WARP endpoint hunt progress, structured WARP/bypass problems, and the latest
// health-check results. No panel action blocks the UI thread; progress is polled live.
"use strict";

const $ = (id) => document.getElementById(id);
const REDUCED = window.matchMedia("(prefers-reduced-motion: reduce)");
const still = () => document.documentElement.classList.contains("still") || REDUCED.matches;

let S = null;
let sitesOpen = false;
let busy = false;
let lastError = null;

const warpOn = (s) => {
  if (!s || !s.state) return false;
  const st = s.state, w = s.warp || {};
  if (st.warp_phase === "on" || st.warp_phase === "starting") return true;
  return !!w.connected;
};
const bypassOn = (s) => {
  if (!s || !s.state) return false;
  const st = s.state;
  return st.bypass_phase === "on" || st.bypass_phase === "starting";
};
const offline = (s) => !s || (!s.daemon_running && !s.ciadpi_running);

function swap(el, text) {
  if (el.dataset.text === text) return;
  const first = el.dataset.text === undefined;
  el.dataset.text = text;
  el.hidden = !text;
  const span = document.createElement("span");
  span.className = "swap";
  span.textContent = text;
  if (first || still()) {
    el.replaceChildren(span);
    return;
  }
  for (const old of el.querySelectorAll(".swap:not(.out)")) {
    old.classList.add("out");
    old.setAttribute("aria-hidden", "true");
    setTimeout(() => old.remove(), 260);
  }
  span.classList.add("in");
  el.appendChild(span);
  requestAnimationFrame(() => requestAnimationFrame(() => span.classList.remove("in")));
}

function setSwitch(el, on, disabled = false) {
  el.classList.toggle("on", !!on);
  el.setAttribute("aria-checked", on ? "true" : "false");
  el.disabled = !!disabled;
}

function detail(rows) {
  return Object.entries(rows)
    .filter(([, v]) => v !== undefined && v !== null && v !== false && v !== "")
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

function problemTitle(p) {
  return {
    missing: "Cloudflare WARP isn't installed",
    service_inactive: "WARP's service is stopped",
    needs_registration: "One-time WARP registration",
    masque_key: "WARP key needs refreshing",
    no_endpoint: "No WARP address answered",
    not_full_tunnel: "WARP isn't in full-tunnel mode",
    refused: "WARP refused the connection",
    bypass_missing: "ByeDPI isn't installed",
    bypass_failed: "The bypass didn't start",
    port_in_use: "A port Splitwire needs is busy",
    no_tunnel: "Nothing to check through yet",
    invalid_setting: "That setting isn't valid",
  }[p && p.kind] || "Something went wrong";
}

function problemCard(p, actions, extraTech = {}) {
  const box = document.createElement("div");
  box.className = "problem";
  const title = document.createElement("div");
  title.className = "problem-title";
  title.textContent = problemTitle(p);
  const body = document.createElement("div");
  body.className = "problem-body";
  body.textContent = p.message || "Something went wrong.";
  box.append(title, body);
  if (p.hint) {
    const hint = document.createElement("div");
    hint.className = "problem-body";
    hint.textContent = p.hint;
    box.append(hint);
  }
  if (actions && actions.length) {
    const row = document.createElement("div");
    row.className = "card-actions";
    for (const [action, label, primary] of actions) {
      const b = document.createElement("button");
      b.className = `btn${primary ? " primary" : ""}`;
      b.textContent = label;
      b.dataset.action = action;
      row.append(b);
    }
    box.append(row);
  }
  const d = document.createElement("details");
  d.className = "more";
  d.innerHTML = `<summary>Technical details ${ICON.chevron}</summary><p class="tech"></p>`;
  d.querySelector("p").textContent = detail({
    ...extraTech,
    code: p.code,
    hint: p.hint,
    message: p.message,
  });
  box.append(d);
  return box;
}

// ---------------------------------------------------------------- hero

function heroView(s) {
  const st = s.state, w = s.warp || {}, p = s.problem;
  if (st.warp_phase === "stopping" || st.phase === "stopping") {
    return { orb: "busy", glyph: ICON.cloud, head: "Stopping…", sub: "Your network settings are being put back." };
  }
  if (st.warp_phase === "starting") {
    return {
      orb: "busy", glyph: ICON.cloud,
      head: "Turning WARP on…",
      sub: "Finding an address that works on this network can take a few minutes. You can close this panel.",
      live: true,
    };
  }
  if (st.warp_phase === "failed" || (st.phase === "failed" && st.mode === "warp")) {
    const p0 = p || { code: "error", message: "WARP didn't connect." };
    const actions = [["start-warp", "Try again", true]];
    if (["needs_registration", "masque_key", "registration_failed"].includes(p0.kind) || p0.code === "needs_registration") {
      actions.unshift(["register", "Register WARP", false]);
    }
    actions.push(["diagnostics", "Diagnostics…", false]);
    return {
      orb: "error", glyph: ICON.cloudSlash,
      head: problemTitle(p0),
      sub: p0.message || "Something went wrong.",
      card: {
        hint: p0.hint,
        actions,
        tech: detail({ endpoint: st.endpoint, status: w.status, protocol: w.protocol }),
      },
    };
  }
  if (warpOn(s) && w.connected && w.full_tunnel) {
    return {
      orb: "on", glyph: ICON.cloudCheck,
      head: "WARP is on",
      sub: st.endpoint ? `Through ${st.endpoint}${w.protocol ? ` over ${w.protocol}` : ""}.` : "All traffic is going through Cloudflare.",
      card: {
        note: "Websites that block WARP's own addresses may still fail. If so, try the SNI bypass below.",
        tech: detail({ endpoint: st.endpoint, protocol: w.protocol, mode: w.mode, interface: w.interface }),
      },
    };
  }
  if (warpOn(s) && w.connected && !w.full_tunnel) {
    return {
      orb: "partly", glyph: ICON.cloudBang,
      head: "WARP is connected in another mode",
      sub: `Mode: ${w.mode || "unknown"}. Splitwire needs full-tunnel WireGuard WARP.`,
      card: {
        steps: ["In a terminal run: warp-cli mode warp", "Then click Register WARP or Try again."],
        actions: [["start-warp", "Try again", true], ["diagnostics", "Diagnostics…", false]],
        tech: detail({ mode: w.mode, status: w.status, protocol: w.protocol }),
      },
    };
  }
  if (warpOn(s) && !w.connected) {
    return {
      orb: "busy", glyph: ICON.cloud,
      head: "Connecting WARP…",
      sub: w.status || "Waiting for Cloudflare WARP to connect.",
      live: false,
      card: { actions: [["start-warp", "Restart WARP", true], ["diagnostics", "Diagnostics…", false]] },
    };
  }
  // Off: still surface setup guidance (install / service / registration) before the switch is
  // ever pressed, so first-run is not a guess.
  if (p) {
    if (p.kind === "missing" || p.kind === "service_inactive" || p.kind === "needs_registration" || p.kind === "masque_key") {
      const actions = [["recheck", "Check again", true]];
      if (p.kind === "needs_registration" || p.kind === "masque_key") {
        actions.unshift(["register", "Register WARP", false]);
      }
      actions.push(["diagnostics", "Diagnostics…", false]);
      return {
        orb: p.kind === "missing" ? "missing" : "partly",
        glyph: p.kind === "missing" ? ICON.cloudSlash : p.kind === "service_inactive" ? ICON.cloudBang : ICON.cloudUp,
        head: problemTitle(p),
        sub: p.message,
        card: { hint: p.hint, actions, tech: detail({ binary: w.bin, distro: w.distro, daemon: w.daemon_state, status: w.status }) },
      };
    }
  }
  return {
    orb: bypassOn(s) ? "partly" : "off", glyph: ICON.cloud,
    head: "WARP is off",
    sub: bypassOn(s)
      ? "The SNI bypass is on for websites blocked by name."
      : "Turn it on to route this computer through Cloudflare WARP.",
  };
}

function renderHero(s) {
  const v = heroView(s);
  const st = s.state;
  const orb = $("orb");
  orb.className = `orb ${v.orb}`;
  $("orb-glyph").innerHTML = v.glyph || ICON.cloud;
  swap($("headline"), v.head);
  swap($("subline"), v.sub || "");
  const switching = st.phase === "stopping" || st.warp_phase === "stopping" || st.warp_phase === "starting";
  setSwitch($("warp-switch"), warpOn(s), switching);

  const card = $("warp-card");
  const key = JSON.stringify(v.card || null);
  if (card.dataset.key !== key) {
    card.dataset.key = key;
    card.replaceChildren();
    if (v.card) {
      if (v.card.note) {
        const p = document.createElement("p");
        p.className = "card-note";
        p.textContent = v.card.note;
        card.append(p);
      }
      if (v.card.hint) {
        const p = document.createElement("div");
        p.className = "problem-body";
        p.textContent = v.card.hint;
        card.append(p);
      }
      if (v.card.steps) {
        const ol = document.createElement("ol");
        ol.className = "steps";
        for (const step of v.card.steps) {
          const li = document.createElement("li");
          const span = document.createElement("span");
          span.className = "step-text";
          span.textContent = step;
          li.append(span);
          ol.append(li);
        }
        card.append(ol);
      }
      if (v.card.actions) {
        const row = document.createElement("div");
        row.className = "card-actions";
        for (const [action, label, primary] of v.card.actions) {
          const b = document.createElement("button");
          b.className = `btn${primary ? " primary" : ""}`;
          b.textContent = label;
          b.dataset.action = action;
          row.append(b);
        }
        card.append(row);
      }
      if (v.card.tech) {
        const d = document.createElement("details");
        d.className = "more";
        d.innerHTML = `<summary>Technical details ${ICON.chevron}</summary><p class="tech"></p>`;
        d.querySelector("p").textContent = v.card.tech;
        card.append(d);
      }
    }
  }

  const live = $("warp-live");
  live.hidden = !v.live;
  if (v.live) {
    const p = st.warp_progress || {};
    const tried = Number(p.tried || 0);
    const total = Number(p.total || s.endpoint_candidates || 16);
    const text = p.message || (total ? `Trying other addresses: ${tried} of ${total}` : "Looking for a reachable WARP endpoint…");
    $("live-text").textContent = text;
    const bar = $("live-bar");
    if (total > 0 && tried > 0 && !p.phase?.startsWith("finding")) {
      bar.classList.remove("moving");
      bar.firstElementChild.style.width = `${Math.max(4, Math.min(100, (tried / total) * 100))}%`;
    } else {
      bar.classList.add("moving");
      bar.firstElementChild.style.width = "";
    }
  }
}

// ---------------------------------------------------------------- bypass

function renderBypass(s) {
  const st = s.state;
  const on = bypassOn(s);
  const bp = s.bypass_problem;
  const dot = $("bypass-dot");
  const starting = st.bypass_phase === "starting";
  const failed = st.bypass_phase === "failed" || (st.phase === "failed" && st.mode === "bypass");
  dot.className = "dot" + (on ? " green" : starting ? " pending" : "");
  let line = "Opens websites this network blocks by name. Not for apps or games.";
  if (starting) line = "Starting the local SNI proxy…";
  else if (on) {
    line = st.bind
      ? `On for this computer — ${st.bind}, SOCKS ${st.socks_port}${st.pac_url ? ", PAC ready" : ""}.`
      : `On — SOCKS ${st.socks_port}.`;
  } else if (failed && bp) {
    line = bp.message || "The bypass didn't start.";
  }
  swap($("bypass-line"), line);
  setSwitch($("bypass-switch"), on, busy || starting || st.phase === "stopping");

  const banners = $("banners");
  banners.replaceChildren();
  if (failed && bp) {
    banners.append(problemCard(bp, [["start-bypass", "Try again", true], ["settings", "Settings…", false], ["diagnostics", "Diagnostics…", false]]));
  } else if (on) {
    const box = document.createElement("div");
    box.className = "problem";
    const body = document.createElement("div");
    body.className = "problem-body";
    body.textContent = "Other devices on your hotspot can use this computer's gateway address with the same PAC and SOCKS ports.";
    const row = document.createElement("div");
    row.className = "card-actions";
    const add = (action, label, disabled = false) => {
      const b = document.createElement("button");
      b.className = "btn";
      b.textContent = label;
      b.dataset.action = action;
      if (disabled) b.disabled = true;
      row.append(b);
    };
    add("open-pac", "Open PAC file", !st.pac_url);
    add("copy-socks", "Copy SOCKS address");
    add("settings", "Settings…");
    add("diagnostics", "Diagnostics…");
    box.append(body, row);
    banners.append(box);
  } else if (bp && (bp.kind === "bypass_missing" || bp.kind === "bypass_failed" || bp.kind === "port_in_use")) {
    banners.append(problemCard(bp, [["start-bypass", "Try again", true], ["settings", "Settings…", false]]));
  }
}

// ---------------------------------------------------------------- sites

function verdictLabel(v) {
  return v === "pass" ? "open" : v === "blocked" ? "blocked" : v === "unreachable" ? "no route" : "";
}

function renderSites(s) {
  const h = s.state.health;
  const sites = (h && h.sites && h.sites.length)
    ? h.sites
    : (s.settings.sites || []).map((host) => ({ host, verdict: null, detail: "not checked yet" }));
  const open = h ? h.open : 0;
  const total = h ? h.sites.length : sites.length;
  const chip = $("summary");
  chip.textContent = h ? `${open}/${total} open` : "Not checked";
  chip.className = "chip" + (h ? (open === total ? " green" : open > 0 ? " amber" : " red") : "");
  $("sites").classList.toggle("open", sitesOpen);
  $("sites-head").setAttribute("aria-expanded", sitesOpen ? "true" : "false");

  if (!sitesOpen) return;
  const list = $("site-list");
  const key = sites.map((r) => `${r.host}:${r.verdict}:${r.detail}`).join("|");
  if (list.dataset.key !== key) {
    list.dataset.key = key;
    list.replaceChildren();
    sites.forEach((r, i) => {
      const row = document.createElement("div");
      row.className = "row enter" + (r.verdict === "blocked" ? " muted" : "");
      row.style.setProperty("--i", i);
      const dot = document.createElement("span");
      dot.className = "dot " + (r.verdict === "pass" ? "green" : r.verdict === "blocked" ? "red" : r.verdict === "unreachable" ? "amber" : "");
      const host = document.createElement("span");
      host.className = "host";
      host.textContent = r.host;
      host.title = r.detail || "";
      const verdict = document.createElement("span");
      verdict.className = "verdict" + (r.verdict && r.verdict !== "pass" ? " bad" : "");
      verdict.textContent = verdictLabel(r.verdict);
      row.append(dot, host, verdict);
      list.append(row);
    });
  }
  $("hint").hidden = !!(h && h.sites.length) || bypassOn(s) || warpOn(s);
  const via = $("via");
  if (!h) via.textContent = warpOn(s) || bypassOn(s) ? "No check ran yet. Tap refresh." : "Turn WARP or the bypass on to check these.";
  else {
    const when = h.at ? new Date(h.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" }) : "";
    const route = h.route && h.route.startsWith("interface:")
      ? `WARP (${h.route.slice("interface:".length)})`
      : h.route;
    via.textContent = `Checked ${when} via ${route}`;
  }
  const refreshBusy = stBusyFor(s, "health");
  $("refresh").disabled = busy || offline(s) || !h && !warpOn(s) && !bypassOn(s);
  $("check-busy").hidden = !refreshBusy;
  if (refreshBusy) $("check-busy").innerHTML = ring("small");
  else $("check-busy").replaceChildren();
}

function stBusyFor(s, which) {
  const st = s.state;
  if (which === "health") return st.health_running === true;
  return false;
}

// ---------------------------------------------------------------- render

let lastHeight = 0;
function fitWindow() {
  requestAnimationFrame(() => {
    const root = $("root");
    const h = Math.max(300, Math.min((root ? root.getBoundingClientRect().height : 0) + 14, 1100));
    if (Math.abs(h - lastHeight) < 6) return;
    lastHeight = h;
    invoke("resize_panel", { height: h }).catch(() => {});
  });
}

function commandBlock(cmd) {
  const box = document.createElement("div");
  box.className = "cmd";
  const code = document.createElement("code");
  code.textContent = cmd;
  const copy = document.createElement("button");
  copy.type = "button";
  copy.className = "link copy";
  copy.textContent = "Copy";
  copy.addEventListener("click", (e) => {
    e.stopPropagation();
    const done = () => { copy.textContent = "Copied"; setTimeout(() => { copy.textContent = "Copy"; }, 1500); };
    const fallback = () => {
      const r = document.createRange();
      r.selectNodeContents(code);
      const sel = window.getSelection();
      sel.removeAllRanges();
      sel.addRange(r);
      if (document.execCommand("copy")) done();
    };
    if (navigator.clipboard && navigator.clipboard.writeText) navigator.clipboard.writeText(cmd).then(done, fallback);
    else fallback();
  });
  box.append(code, copy);
  return box;
}

/** "Splitwire 0.5.0 is out": how to update, what's new, and a close button that hides it until the next release. */
function renderUpdate(s) {
  const box = $("update");
  const u = s.update;
  const key = u ? JSON.stringify(u) : "";
  if (box.dataset.key === key) return;
  box.dataset.key = key;
  box.hidden = !u;
  box.replaceChildren();
  if (!u) return;
  const head = document.createElement("div");
  head.className = "update-head";
  const badge = document.createElement("span");
  badge.className = "update-badge";
  badge.innerHTML = ICON.download;
  const close = document.createElement("button");
  close.className = "icon-btn update-close";
  close.dataset.action = "dismiss-update";
  close.title = "Hide until the next version";
  close.setAttribute("aria-label", close.title);
  close.innerHTML = ICON.close;
  const title = document.createElement("div");
  title.className = "update-title";
  title.textContent = `Splitwire ${u.version} is out`;
  head.append(badge, title, close);
  box.append(head);
  const text = document.createElement("p");
  text.className = "update-text";
  text.textContent = "To update, run the install command again in a terminal:";
  box.append(text, commandBlock(u.command));
  const row = document.createElement("div");
  row.className = "update-actions";
  const link = document.createElement("button");
  link.className = "link";
  link.dataset.action = "open-release";
  link.title = "Opens the release on GitHub";
  link.textContent = "What's new";
  link.insertAdjacentHTML("beforeend", ICON.arrowUpRight);
  row.append(link);
  box.append(row);
}

function render(s) {
  S = s;
  renderUpdate(s);
  renderHero(s);
  renderBypass(s);
  renderSites(s);
  fitWindow();
}

async function refresh() {
  try {
    const s = await invoke("status");
    lastError = null;
    render(s);
  } catch (e) {
    lastError = String(e);
    $("orb").className = "orb error";
    $("orb-glyph").innerHTML = ICON.cloudBang;
    swap($("headline"), "Splitwire's daemon isn't running");
    swap($("subline"), String(e));
    $("warp-live").hidden = true;
  }
}

async function act(fn) {
  if (busy) return;
  busy = true;
  try {
    await fn();
  } catch (e) {
    lastError = String(e);
  } finally {
    busy = false;
    await refresh();
  }
}

const startWarp = () => act(() => invoke("start", { mode: "warp" }));
const startBypass = () => act(() => invoke("start", { mode: "bypass" }));
const stopWarp = () => act(() => invoke("stop", { mode: "warp" }));
const stopBypass = () => act(() => invoke("stop", { mode: "bypass" }));

// ---------------------------------------------------------------- wiring

document.addEventListener("click", (e) => {
  const action = e.target.closest("[data-action]");
  if (!action) return;
  const name = action.dataset.action;
  if (name === "start-warp") startWarp();
  else if (name === "start-bypass") startBypass();
  else if (name === "warp-stop") stopWarp();
  else if (name === "register") act(() => invoke("register"));
  else if (name === "recheck") refresh();
  else if (name === "settings") invoke("open_settings").catch(console.error);
  else if (name === "diagnostics") invoke("open_logs").catch(console.error);
  else if (name === "dismiss-update") act(() => invoke("dismiss_update"));
  else if (name === "open-release" && S && S.update) invoke("open_url", { url: S.update.url }).catch(console.error);
  else if (name === "open-pac" && S && S.state.pac_url) invoke("open_url", { url: S.state.pac_url }).catch(console.error);
  else if (name === "copy-socks" && S) navigator.clipboard.writeText(S.state.socks_proxy || "");
});

$("warp-switch").addEventListener("click", () => (warpOn(S) ? stopWarp() : startWarp()));
$("bypass-switch").addEventListener("click", () => (bypassOn(S) ? stopBypass() : startBypass()));
$("sites-head").addEventListener("click", () => {
  sitesOpen = !sitesOpen;
  if (S) renderSites(S);
  fitWindow();
});
$("refresh").addEventListener("click", () => act(() => invoke("health")));
$("refresh").innerHTML = ICON.refresh;
$("chevron").innerHTML = ICON.chevron;
$("orb-glyph").innerHTML = ICON.cloud;
for (const [action, icon] of [["help", ICON.help], ["settings", ICON.gear], ["log", ICON.doc], ["quit", ICON.power]]) {
  const b = document.querySelector(`.foot [data-action='${action}']`);
  if (b) b.innerHTML = icon;
}

document.querySelector("[data-action='help']").addEventListener("click", () => {
  invoke("open_url", { url: "https://github.com/Ekonop/Splitwire/blob/feat/linux-support/LINUX_PORT.md" }).catch(console.error);
});
document.querySelector("[data-action='log']").addEventListener("click", () => invoke("open_logs").catch(console.error));
document.querySelector("[data-action='quit']").addEventListener("click", () => invoke("quit"));

document.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  const k = e.key.toLowerCase();
  if (e.key === "Escape") invoke("hide");
  else if (ctrl && k === "t") $("warp-switch").click();
  else if (ctrl && k === "b") $("bypass-switch").click();
  else if (ctrl && k === "r") $("refresh").click();
  else if (ctrl && k === ",") invoke("open_settings");
  else if (ctrl && k === "q") invoke("quit");
});

listen("splitwire://changed", refresh).catch(console.error);
listen("splitwire://error", (msg) => {
  if (msg) {
    lastError = String(msg);
    refresh();
  }
}).catch(console.error);
setInterval(refresh, 1500);
refresh();
