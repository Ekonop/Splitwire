// The tray panel, matching the Windows and macOS apps: WARP is the hero (its switch turns
// Cloudflare WARP on and off), the SNI bypass a smaller card below it, then the test sites
// (collapsed by default) and the footer. All state comes from the daemon over the same
// splitwire-cli protocol external supervisors use.
"use strict";

const $ = (id) => document.getElementById(id);
const REDUCED = window.matchMedia("(prefers-reduced-motion: reduce)");
const still = () => document.documentElement.classList.contains("still") || REDUCED.matches;

let S = null;              // { state, settings, warp, ciadpi_running, daemon_running }
let progress = null;       // last "Trying other addresses: i of n"
let sitesOpen = false;
let busy = false;          // a start/stop/health call is in flight
let lastError = null;

const warpOn = (s) => {
  if (!s || !s.state) return false;
  const st = s.state, w = s.warp || {};
  if (st.warp_phase === "on" || st.warp_phase === "starting") return true;
  if ((st.mode === "warp" || st.mode === "both") && (st.phase === "on" || st.phase === "starting")) return true;
  return !!w.connected;
};
const bypassOn = (s) => {
  if (!s || !s.state) return false;
  const st = s.state;
  if (st.bypass_phase === "on" || st.bypass_phase === "starting") return true;
  return (st.mode === "bypass" || st.mode === "both") && (st.phase === "on" || st.phase === "starting");
};
const offline = (s) => !s || (!s.daemon_running && !s.ciadpi_running);

function swap(el, text) {
  // Same motion contract as the desktop apps: only animate when the text really changed.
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
    .filter(([, v]) => v)
    .map(([k, v]) => `${k}: ${v}`)
    .join("\n");
}

// ---------------------------------------------------------------- hero

function heroView(s) {
  const st = s.state, w = s.warp || {}, err = st.error;
  const code = err && err.code;
  const starting = st.warp_phase === "starting" || (st.phase === "starting" && (st.mode === "warp" || st.mode === "both"));
  if (starting) {
    return {
      orb: "busy", glyph: ICON.cloud,
      head: "Turning WARP on…",
      sub: "Finding an address that works on this network can take a few minutes. You can close this panel.",
      live: true,
    };
  }
  if (st.warp_phase === "stopping") {
    return { orb: "busy", glyph: ICON.cloud, head: "Stopping…", sub: "Your network settings are being put back." };
  }
  if (code === "needs_registration") {
    return {
      orb: "partly", glyph: ICON.cloudUp,
      head: "One-time WARP registration",
      sub: "Cloudflare's registration was blocked here, or this device has no key yet.",
      card: {
        steps: [
          "Click Register WARP below. Splitwire creates the key and tries again.",
          "If Cloudflare's API is blocked on this Wi-Fi, connect once through a phone hotspot or another network.",
        ],
        actions: [["register", "Register WARP", true], ["start-warp", "Try again", false]],
        tech: detail({ detail: err.message, hint: err.hint, status: w.status }),
      },
    };
  }
  if (code === "warp_not_installed" || (!w.installed && s.daemon_running)) {
    return {
      orb: "missing", glyph: ICON.cloudSlash,
      head: "Cloudflare WARP isn't installed",
      sub: "Splitwire uses Cloudflare's official Linux client. Install it, then come back.",
      card: {
        steps: [w.install_hint || "Install the cloudflare-warp package for your distribution."],
        actions: [["recheck", "Check again", true]],
        tech: detail({ package: w.install_hint, binary: w.bin }),
      },
    };
  }
  if (code === "warp_service_inactive" || (w.installed && w.daemon_active === false)) {
    return {
      orb: "partly", glyph: ICON.cloudBang,
      head: "WARP's service is stopped",
      sub: "Start Cloudflare's background service, then try again.",
      card: {
        steps: ["Run: sudo systemctl enable --now warp-svc"],
        actions: [["recheck", "Check again", true]],
        tech: detail({ daemon: w.daemon_state, binary: w.bin }),
      },
    };
  }
  if (st.warp_phase === "failed" || (st.phase === "failed" && st.mode === "warp")) {
    return {
      orb: "error", glyph: ICON.cloudSlash,
      head: err ? headlineFor(code) : "WARP didn't connect",
      sub: err ? err.message : "Something went wrong.",
      card: {
        actions: [["start-warp", "Try again", true], ["register", "Register WARP", false]],
        tech: detail({ detail: err && err.message, hint: err && err.hint, endpoint: st.endpoint, status: w.status }),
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
      sub: `Mode: ${w.mode || "unknown"}. Splitwire needs full-tunnel WARP.`,
      card: {
        steps: ["In a terminal run: warp-cli mode warp", "Then click Try again."],
        actions: [["start-warp", "Try again", true]],
        tech: detail({ mode: w.mode, status: w.status }),
      },
    };
  }
  return {
    orb: bypassOn(s) ? "partly" : "off", glyph: ICON.cloud,
    head: "WARP is off",
    sub: bypassOn(s)
      ? "The SNI bypass is on for websites blocked by name."
      : "Turn it on to route this computer through Cloudflare WARP.",
  };
}

function headlineFor(code) {
  return {
    no_endpoint: "No WARP address answered",
    warp_refused: "WARP refused the connection",
    warp_not_full_tunnel: "WARP isn't in full-tunnel mode",
    masque_fallback: "WARP is using the wrong key type",
    registration_failed: "Registration didn't finish",
    needs_registration: "One-time WARP registration",
  }[code] || "WARP didn't connect";
}

function renderHero(s) {
  const v = heroView(s);
  const orb = $("orb");
  orb.className = `orb ${v.orb}`;
  $("orb-glyph").innerHTML = v.glyph || ICON.cloud;
  swap($("headline"), v.head);
  swap($("subline"), v.sub || "");
  setSwitch($("warp-switch"), warpOn(s), busy || s.state.phase === "stopping");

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
    $("live-text").textContent = progress || "";
    const m = /(\d+)\s+of\s+(\d+)/.exec(progress || "");
    const bar = $("live-bar");
    if (m) {
      bar.classList.remove("moving");
      bar.firstElementChild.style.width = `${Math.max(4, (Number(m[1]) / Number(m[2])) * 100)}%`;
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
  const dot = $("bypass-dot");
  const bypassStarting = st.bypass_phase === "starting" || (st.phase === "starting" && st.mode === "bypass");
  const bypassFailed = st.bypass_phase === "failed" || (st.phase === "failed" && st.mode === "bypass");
  dot.className = "dot" + (on ? " green" : bypassStarting ? " pending" : "");
  let line = "Opens websites this network blocks by name. Not for apps or games.";
  if (on) {
    line = st.bind
      ? `On for this computer — ${st.bind}, SOCKS ${st.socks_port}${st.pac_url ? ", PAC ready" : ""}.`
      : `On — SOCKS ${st.socks_port}.`;
  } else if (bypassFailed) {
    line = st.error ? st.error.message : "The bypass didn't start.";
  }
  swap($("bypass-line"), line);
  setSwitch($("bypass-switch"), on, busy);

  const banners = $("banners");
  banners.replaceChildren();
  if (bypassFailed && st.error) {
    const box = document.createElement("div");
    box.className = "problem";
    box.innerHTML = `<div class="problem-title"></div><div class="problem-body"></div>
      <div class="card-actions"><button class="btn primary" data-action="start-bypass">Try again</button>
      <button class="btn" data-action="settings">Settings…</button></div>
      <details class="more"><summary>Technical details ${ICON.chevron}</summary><p class="tech"></p></details>`;
    box.querySelector(".problem-title").textContent = st.error.code === "ciadpi_not_installed"
      ? "ByeDPI isn't installed" : "The bypass didn't start";
    box.querySelector(".problem-body").textContent = st.error.message;
    box.querySelector(".tech").textContent = detail({ code: st.error.code, hint: st.error.hint });
    banners.append(box);
  } else if (on) {
    const box = document.createElement("div");
    box.className = "problem";
    box.innerHTML = `<div class="problem-body"></div><div class="card-actions">
      <button class="btn" data-action="open-pac" ${st.pac_url ? "" : "disabled"}>Open PAC file</button>
      <button class="btn" data-action="copy-socks">Copy SOCKS address</button>
      <button class="btn" data-action="settings">Settings…</button></div>`;
    box.querySelector(".problem-body").textContent =
      "Other devices on your hotspot can use this computer's gateway address with the same PAC and SOCKS ports.";
    banners.append(box);
  }
}

// ---------------------------------------------------------------- sites

function renderSites(s) {
  const h = s.state.health;
  const sites = (h && h.sites) || (s.settings.sites || []).map((host) => ({ host, verdict: null, detail: "not checked yet" }));
  const open = h ? h.open : 0;
  const total = h ? h.sites.length : sites.length;
  const chip = $("summary");
  chip.textContent = h ? `${open}/${total} open` : "Not checked";
  chip.className = "chip" + (h ? (open === total ? " green" : open > 0 ? " amber" : " red") : "");
  $("sites").classList.toggle("open", sitesOpen);
  $("sites-head").setAttribute("aria-expanded", sitesOpen ? "true" : "false");

  if (!$("sites").classList.contains("open")) return;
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
      verdict.textContent = r.verdict === "pass" ? "open" : r.verdict === "blocked" ? "blocked" : r.verdict === "unreachable" ? "no route" : "";
      row.append(dot, host, verdict);
      list.append(row);
    });
  }
  $("hint").hidden = !!(h && h.sites.length) || bypassOn(s) || warpOn(s);
  const via = $("via");
  if (!h) via.textContent = warpOn(s) || bypassOn(s) ? "No check ran yet." : "Turn WARP or the bypass on to check these.";
  else {
    const when = h.at ? new Date(h.at * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : "";
    const route = h.route && h.route.startsWith("interface:")
      ? `WARP (${h.route.slice("interface:".length)})`
      : h.route;
    via.textContent = `Checked ${when} via ${route}`;
  }
  $("refresh").disabled = busy || offline(s);
}

// ---------------------------------------------------------------- render

let lastHeight = 0;
function fitWindow() {
  // The panel is as tall as its content (the desktop apps do the same), capped so a small
  // screen scrolls instead of opening a window taller than the work area.
  requestAnimationFrame(() => {
    const root = $("root");
    const h = Math.max(300, Math.min((root ? root.getBoundingClientRect().height : 0) + 14, 1000));
    if (Math.abs(h - lastHeight) < 6) return;
    lastHeight = h;
    invoke("resize_panel", { height: h }).catch(() => {});
  });
}

function render(s) {
  S = s;
  renderHero(s);
  renderBypass(s);
  renderSites(s);
  fitWindow();
}

async function refresh() {
  try {
    const s = await invoke("status");
    lastError = null;
    if (s.state.phase === "starting" && s.state.mode === "warp") {
      try {
        const events = await invoke("progress");
        progress = events || progress;
      } catch (_) { /* progress is best effort */ }
    } else {
      progress = null;
    }
    render(s);
  } catch (e) {
    swap($("headline"), "Splitwire's daemon isn't running");
    swap($("subline"), String(e));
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
  else if (name === "register") act(() => invoke("register"));
  else if (name === "recheck") refresh();
  else if (name === "settings") invoke("open_settings").catch(console.error);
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
$("warp-stop").addEventListener("click", stopWarp);
$("refresh").innerHTML = ICON.refresh;
$("chevron").innerHTML = ICON.chevron;
$("orb-glyph").innerHTML = ICON.cloud;
for (const [action, icon] of [["help", ICON.help], ["settings", ICON.gear], ["log", ICON.doc], ["quit", ICON.power]]) {
  const b = document.querySelector(`.foot [data-action='${action}']`);
  if (b) b.innerHTML = icon;
}

document.querySelector("[data-action='help']").addEventListener("click", () => {
  invoke("open_url", { url: "https://github.com/Ekonop/Splitwire/blob/feat/linux-support/LINUX_PORT.md" })
    .catch(console.error);
});
document.querySelector("[data-action='log']").addEventListener("click", () => invoke("open_log_dir").catch(console.error));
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
setInterval(refresh, 2000);
refresh();
