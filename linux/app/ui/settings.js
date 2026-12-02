// Settings window for the Linux app. Same three panes as the desktop apps (General, Test
// Sites, Sites for the bypass) plus the Linux-only proxy controls. Every change goes through
// the daemon's `set` command, so the CLI sees exactly the same settings.
"use strict";

const $ = (id) => document.getElementById(id);
let D = null;

function status(target, text, warn = false) {
  target.textContent = text;
  target.classList.toggle("warn", warn);
}

function setSwitch(el, on) {
  el.setAttribute("aria-checked", on ? "true" : "false");
}

function countInto(el, text, defaults) {
  const list = parseHosts(text);
  const same = sameList(list, defaults);
  status(el, `${list.length} ${list.length === 1 ? "site" : "sites"}${same ? " · defaults" : ""}`);
}

async function load() {
  D = await invoke("settings");
  const s = D.settings;
  $("flags").value = s.flags;
  $("sites-text").value = s.sites.join("\n");
  $("routed-text").value = s.routed.join("\n");
  $("lan-bind").value = s.lan_bind || "";
  setSwitch($("login"), D.autostart);
  $("login-state").textContent = D.autostart ? "On" : "Off";
  setSwitch($("desktop"), s.desktop_proxy);
  $("desktop-state").textContent = s.desktop_proxy ? "On" : "Off";
  $("desktop-caption").textContent = D.desktop_backend && D.desktop_backend !== "none"
    ? `Detected ${D.desktop_backend}. Snapshot and restore are automatic.`
    : "No supported desktop detected; the PAC and SOCKS addresses are shown in the panel.";
  for (const r of document.querySelectorAll("input[name=proxy]")) r.checked = r.value === s.proxy_mode;
  for (const r of document.querySelectorAll("input[name=route]")) r.checked = r.value === (s.only_routed ? "only" : "all");
  $("route-caption").textContent = s.only_routed
    ? `Only the ${s.routed.length} sites listed under “Sites for the bypass” use the proxy.`
    : "Every website the browser opens uses the proxy when the bypass is on.";
  $("warp-address").textContent = (D.warp && D.warp.endpoint) || "none saved";
  countInto($("sites-count"), $("sites-text").value, s.default_sites);
  countInto($("routed-count"), $("routed-text").value, s.default_routed);
  $("only-label").textContent = `Only your chosen sites (${s.routed.length})`;
}

async function set(key, value) {
  await invoke("set", { key, value });
  await load();
}

// Panes and tabs.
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
  const on = $("login").getAttribute("aria-checked") !== "true";
  await invoke("set_autostart", { enabled: on });
  await load();
});
$("desktop").addEventListener("click", () => set("desktop_proxy", $("desktop").getAttribute("aria-checked") !== "true"));
for (const r of document.querySelectorAll("input[name=proxy]")) {
  r.addEventListener("change", () => set("proxy_mode", r.value));
}
for (const r of document.querySelectorAll("input[name=route]")) {
  r.addEventListener("change", () => set("only_routed", r.value === "only"));
}
$("lan-bind").addEventListener("change", async () => {
  const value = $("lan-bind").value.trim();
  try {
    await set("lan_bind", value || null);
    status($("flags-status"), "Listener address saved.");
  } catch (e) {
    status($("flags-status"), `Not saved: ${e}`, true);
    $("lan-bind").value = (D.settings.lan_bind || "");
  }
});

$("flags-default").addEventListener("click", () => {
  $("flags").value = D.settings.default_flags || D.settings.flags;
});
$("flags-apply").addEventListener("click", async () => {
  try {
    await set("flags", normalizeFlags($("flags").value, D.settings.flags));
    status($("flags-status"), "Flags applied.");
  } catch (e) {
    status($("flags-status"), `Not applied: ${e}`, true);
  }
});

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
  await set("sites", list);
  status($("sites-count"), `Saved ${list.length} sites.`);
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
  await set("routed", list);
  status($("routed-count"), `Saved ${list.length} sites.`);
});

document.addEventListener("keydown", (e) => {
  if (e.key === "Escape") invoke("close_settings");
  else if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "s") {
    e.preventDefault();
    if (!$("pane-general").hidden) $("flags-apply").click();
    else if (!$("pane-sites").hidden) $("sites-save").click();
    else $("routed-save").click();
  }
});

show("general");
load().catch((e) => status($("flags-status"), String(e), true));
