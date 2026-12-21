// Linux Settings. Every change goes through the daemon's `set` command, so CLI and desktop
// see one source of truth. Long maintenance work reports its own status instead of freezing
// the window.
"use strict";

const $ = (id) => document.getElementById(id);
let D = null;
let loadInFlight = false;

function status(target, text, warn = false, ok = false) {
  target.textContent = text;
  target.classList.toggle("warn", warn && !ok);
  target.classList.toggle("ok", ok);
  target.classList.toggle("error", warn && !ok);
  target.dataset.text = text;
}

function setSwitch(el, on) {
  el.setAttribute("aria-checked", on ? "true" : "false");
}

function switchOn(el) {
  return el.getAttribute("aria-checked") === "true";
}

function countInto(el, text, defaults) {
  const list = parseHosts(text);
  const same = sameList(list, defaults);
  const extra = same ? " · defaults" : "";
  el.textContent = `${list.length} ${list.length === 1 ? "site" : "sites"}${extra}`;
}

async function load() {
  if (loadInFlight) return;
  loadInFlight = true;
  try {
    D = await invoke("settings");
    const s = D.settings;
    $("flags").value = s.flags;
    $("sites-text").value = s.sites.join("\n");
    $("routed-text").value = s.routed.join("\n");
    $("lan-bind").value = s.lan_bind || "";
    $("socks-port").value = s.socks_port;
    $("pac-port").value = s.pac_port;
    $("health-seconds").value = s.health_seconds;
    setSwitch($("login"), !!D.autostart);
    $("login-state").textContent = D.autostart ? "On" : "Off";
    setSwitch($("update-checks"), !!s.update_checks);
    $("update-state").textContent = s.update_checks ? "On" : "Off";
    setSwitch($("desktop"), !!s.desktop_proxy);
    $("desktop-state").textContent = s.desktop_proxy ? "On" : "Off";
    $("desktop-caption").textContent = D.desktop_backend && D.desktop_backend !== "none"
      ? `Detected ${D.desktop_backend}. Snapshot and restore are automatic.`
      : "No supported desktop detected; the PAC and SOCKS addresses are shown in the panel.";
    setSwitch($("exclude-lan"), !!s.exclude_lan);
    setSwitch($("find-endpoint"), !!s.find_endpoint);
    setSwitch($("prefer-wireguard"), !!s.prefer_wireguard);
    for (const r of document.querySelectorAll("input[name=proxy]")) r.checked = r.value === s.proxy_mode;
    for (const r of document.querySelectorAll("input[name=route]")) r.checked = r.value === (s.only_routed ? "only" : "all");
    $("route-caption").textContent = s.only_routed
      ? `Only the ${s.routed.length} sites listed under “Sites for the bypass” use the proxy.`
      : "Every website the browser opens uses the proxy when the bypass is on.";
    $("warp-address").textContent = (D.warp && D.warp.endpoint) || "none saved";
    countInto($("sites-count"), $("sites-text").value, s.default_sites);
    countInto($("routed-count"), $("routed-text").value, s.default_routed);
    $("only-label").textContent = `Only your chosen sites (${s.routed.length})`;

    // Listeners cannot change while active; say so before the user edits and loses work.
    const active = D.state && (D.state.phase === "on" || D.state.phase === "starting");
    for (const el of [$("lan-bind"), $("socks-port"), $("pac-port")]) el.disabled = !!active;
    $("port-caption").textContent = active
      ? "Stop Splitwire before changing the listener or ports."
      : "Can only be changed while Splitwire is stopped.";
    $("exclude-caption").textContent = s.exclude_lan && D.network && D.network.lan_range
      ? `Active LAN subnet: ${D.network.lan_range}. It stays outside the WARP tunnel.`
      : "Keeps the local gateway, DHCP and management UI reachable for hotspot clients while WARP carries their internet traffic.";

    const net = D.network || {};
    const parts = [];
    if (net.default_interface) parts.push(`default ${net.default_interface}`);
    if (net.warp_interface) parts.push(`WARP ${net.warp_interface}`);
    else if (D.warp && D.warp.distro) parts.push(`${D.warp.distro} WARP`);
    if (s.lan_bind) parts.push(`listener ${s.lan_bind}`);
    $("network-summary").textContent = parts.join(" · ");
    $("version-line").textContent = `Splitwire ${D.version || ""} · backend ${D.desktop_backend || "headless"}`;
  } finally {
    loadInFlight = false;
  }
}

async function set(key, value) {
  await invoke("set", { key, value });
  await load();
}

async function toggleKey(id, key) {
  const el = $(id);
  const want = !switchOn(el);
  el.disabled = true;
  try {
    await set(key, want);
    if (key === "exclude_lan" || key === "find_endpoint" || key === "prefer_wireguard") {
      status($("maint-status"), "Setting saved.", false, true);
    }
  } catch (e) {
    status($("maint-status"), `Not saved: ${e}`, true);
    await load().catch(() => {});
  } finally {
    el.disabled = false;
  }
}

// Panes and tabs.
const panes = ["general", "sites", "routed"];
const tabs = [...document.querySelectorAll(".tab")];
for (const tab of tabs) {
  tab.innerHTML = `<span class="tab-icon"></span>${tab.textContent}`;
  const icon = { general: ICON.tabGeneral, sites: ICON.tabSites, routed: ICON.tabRouted }[tab.dataset.pane];
  tab.querySelector(".tab-icon").innerHTML = icon;
  tab.addEventListener("click", () => show(tab.dataset.pane));
}
function show(pane) {
  for (const t of tabs) t.setAttribute("aria-selected", t.dataset.pane === pane ? "true" : "false");
  for (const p of document.querySelectorAll(".pane")) p.hidden = p.id !== `pane-${pane}`;
}

// General.
$("login").addEventListener("click", async () => {
  const on = !switchOn($("login"));
  try {
    await invoke("set_autostart", { enabled: on });
    await load();
  } catch (e) {
    status($("maint-status"), `Autostart not changed: ${e}`, true);
  }
});
$("update-checks").addEventListener("click", () => toggleKey("update-checks", "update_checks"));
$("desktop").addEventListener("click", () => toggleKey("desktop", "desktop_proxy"));
$("exclude-lan").addEventListener("click", () => toggleKey("exclude-lan", "exclude_lan"));
$("find-endpoint").addEventListener("click", () => toggleKey("find-endpoint", "find_endpoint"));
$("prefer-wireguard").addEventListener("click", () => toggleKey("prefer-wireguard", "prefer_wireguard"));
for (const r of document.querySelectorAll("input[name=proxy]")) {
  r.addEventListener("change", () => set("proxy_mode", r.value).catch((e) => status($("flags-status"), String(e), true)));
}
for (const r of document.querySelectorAll("input[name=route]")) {
  r.addEventListener("change", () => set("only_routed", r.value === "only").catch((e) => status($("flags-status"), String(e), true)));
}
$("lan-bind").addEventListener("change", async () => {
  const value = $("lan-bind").value.trim();
  try {
    await set("lan_bind", value || null);
    status($("flags-status"), "Listener address saved.", false, true);
  } catch (e) {
    status($("flags-status"), `Not saved: ${e}`, true);
    if (D) $("lan-bind").value = (D.settings.lan_bind || "");
  }
});
async function savePort(id, key) {
  const value = Number($(id).value);
  if (!Number.isInteger(value) || value < 1 || value > 65535) {
    status($("flags-status"), "Ports must be between 1 and 65535.", true);
    if (D) $(id).value = D.settings[key];
    return;
  }
  try {
    await set(key, value);
    status($("flags-status"), `${key} saved.`, false, true);
  } catch (e) {
    status($("flags-status"), `Not saved: ${e}`, true);
    if (D) $(id).value = D.settings[key];
  }
}
$("socks-port").addEventListener("change", () => savePort("socks-port", "socks_port"));
$("pac-port").addEventListener("change", () => savePort("pac-port", "pac_port"));
$("health-seconds").addEventListener("change", async () => {
  const value = Number($("health-seconds").value);
  if (!Number.isInteger(value) || value < 10) {
    status($("flags-status"), "Interval must be at least 10 seconds.", true);
    if (D) $("health-seconds").value = D.settings.health_seconds;
    return;
  }
  try {
    await set("health_seconds", value);
    status($("flags-status"), "Health interval saved.", false, true);
  } catch (e) {
    status($("flags-status"), `Not saved: ${e}`, true);
    if (D) $("health-seconds").value = D.settings.health_seconds;
  }
});

$("flags-default").addEventListener("click", () => {
  $("flags").value = D.settings.default_flags || D.settings.flags;
});
$("flags-apply").addEventListener("click", async () => {
  try {
    await set("flags", normalizeFlags($("flags").value, D.settings.flags));
    status($("flags-status"), "Flags applied.", false, true);
  } catch (e) {
    status($("flags-status"), `Not applied: ${e}`, true);
  }
});

// Diagnostics and maintenance.
$("open-logs").addEventListener("click", () => invoke("open_logs").catch((e) => status($("maint-status"), String(e), true)));
$("export-diag").addEventListener("click", async () => {
  status($("maint-status"), "Writing diagnostics…");
  try {
    const p = await invoke("export_diagnostics");
    status($("maint-status"), `Diagnostics exported to ${p}`, false, true);
  } catch (e) {
    status($("maint-status"), `Export failed: ${e}`, true);
  }
});
$("probe-endpoints").addEventListener("click", async () => {
  const btn = $("probe-endpoints");
  btn.disabled = true;
  status($("maint-status"), "Probing 16 WARP endpoints (TCP only)…");
  try {
    const r = await invoke("probe", { limit: 16 });
    const list = (r.candidates || []);
    const up = list.filter((c) => c.reachable);
    const first = up[0];
    status($("maint-status"), up.length
      ? `${up.length}/${list.length} endpoints accepted TCP${first ? ` — first ${first.endpoint} (${first.ms} ms)` : ""}. ${r.note || ""}`
      : `None of ${list.length} endpoints accepted TCP here. WARP cannot tunnel from this network without a usable endpoint.`,
      !up.length, !!up.length);
  } catch (e) {
    status($("maint-status"), `Probe failed: ${e}`, true);
  } finally {
    btn.disabled = false;
  }
});
$("cleanup").addEventListener("click", async () => {
  status($("maint-status"), "Undoing Splitwire's proxy changes…");
  try {
    await invoke("cleanup");
    await new Promise((r) => setTimeout(r, 400));
    await load();
    status($("maint-status"), "Proxy changes undone.", false, true);
  } catch (e) {
    status($("maint-status"), `Undo failed: ${e}`, true);
  }
});
$("reset-settings").addEventListener("click", async () => {
  if (!window.confirm("Reset all Splitwire settings to defaults? This does not stop WARP.")) return;
  status($("maint-status"), "Resetting settings…");
  try {
    await invoke("reset_settings");
    await new Promise((r) => setTimeout(r, 400));
    await load();
    status($("maint-status"), "Settings reset to defaults.", false, true);
  } catch (e) {
    status($("maint-status"), `Reset failed: ${e}`, true);
  }
});

// Sites lists.
$("sites-text").addEventListener("input", () => countInto($("sites-count"), $("sites-text").value, D.settings.default_sites));
$("sites-defaults").addEventListener("click", () => {
  $("sites-text").value = D.settings.default_sites.join("\n");
  countInto($("sites-count"), $("sites-text").value, D.settings.default_sites);
});
$("sites-revert").addEventListener("click", () => {
  $("sites-text").value = D.settings.sites.join("\n");
  countInto($("sites-count"), $("sites-text").value, D.settings.default_sites);
});
$("sites-save").addEventListener("click", async () => {
  const list = parseHosts($("sites-text").value);
  if (!list.length) return status($("sites-count"), "Add at least one site.", true);
  try {
    await set("sites", list);
    status($("sites-count"), `Saved ${list.length} sites.`, false, true);
  } catch (e) {
    status($("sites-count"), `Not saved: ${e}`, true);
  }
});

$("routed-text").addEventListener("input", () => countInto($("routed-count"), $("routed-text").value, D.settings.default_routed));
$("routed-defaults").addEventListener("click", () => {
  $("routed-text").value = D.settings.default_routed.join("\n");
  countInto($("routed-count"), $("routed-text").value, D.settings.default_routed);
});
$("routed-revert").addEventListener("click", () => {
  $("routed-text").value = D.settings.routed.join("\n");
  countInto($("routed-count"), $("routed-text").value, D.settings.default_routed);
});
$("routed-save").addEventListener("click", async () => {
  const list = parseHosts($("routed-text").value);
  if (!list.length) return status($("routed-count"), "Add at least one site.", true);
  try {
    await set("routed", list);
    status($("routed-count"), `Saved ${list.length} sites.`, false, true);
  } catch (e) {
    status($("routed-count"), `Not saved: ${e}`, true);
  }
});

document.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.key === "Escape") invoke("close_settings");
  else if (e.key === "Tab" && ctrl) {
    e.preventDefault();
    const cur = panes.findIndex((p) => !$(`pane-${p}`).hidden);
    show(panes[(cur + (e.shiftKey ? panes.length - 1 : 1)) % panes.length]);
  } else if (ctrl && e.key.toLowerCase() === "s") {
    e.preventDefault();
    if (!$("pane-general").hidden) $("flags-apply").click();
    else if (!$("pane-sites").hidden) $("sites-save").click();
    else $("routed-save").click();
  }
});

window.addEventListener("focus", () => {
  // Do not overwrite a field the user is currently editing.
  const a = document.activeElement;
  if (!a || !["TEXTAREA", "INPUT"].includes(a.tagName)) load().catch(() => {});
});

show("general");
for (const t of document.querySelectorAll("textarea")) plainTextarea(t);
load().catch((e) => status($("flags-status"), String(e), true));
