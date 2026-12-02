const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let busy = false;
let current = null;

function setBusy(b) {
  busy = b;
  document.querySelectorAll(".mode").forEach((m) => (m.disabled = b));
}

function esc(s) {
  return String(s ?? "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
}

function facts(rows) {
  const dl = $("facts");
  dl.innerHTML = "";
  for (const [k, v] of rows) {
    const dt = document.createElement("dt");
    dt.textContent = k;
    const dd = document.createElement("dd");
    if (v) dd.textContent = v;
    else { dd.textContent = "—"; dd.className = "empty"; }
    dl.append(dt, dd);
  }
}

function banner(title, body, action) {
  const el = $("banner");
  el.hidden = !title;
  if (!title) return;
  el.classList.toggle("error", Boolean(action && action.error));
  $("banner-title").textContent = title;
  $("banner-body").textContent = body || "";
  const btn = $("banner-action");
  btn.hidden = !action;
  if (action) {
    btn.textContent = action.label;
    btn.onclick = action.onClick;
  }
}

function renderHealth(health) {
  const list = $("health");
  list.innerHTML = "";
  if (!health) {
    $("health-summary").textContent = "Health checks run only through the tunnel.";
    return;
  }
  const total = (health.sites || []).length;
  $("health-summary").textContent =
    `${health.open}/${total} open · ${health.blocked} SNI-blocked · ${health.unreachable} unreachable · ${health.route}`;
  for (const site of health.sites || []) {
    const li = document.createElement("li");
    const host = document.createElement("span");
    host.className = "host";
    host.textContent = site.host;
    const v = document.createElement("span");
    v.className = `verdict ${String(site.verdict).toLowerCase()}`;
    v.textContent = site.verdict;
    v.title = site.detail || "";
    li.append(host, v);
    list.append(li);
  }
}

function render(data) {
  current = data;
  const s = data.state || {};
  const mode = s.mode || "off";
  const phase = s.phase || "off";
  $("phase").textContent = phase === "on" ? `on · ${mode}` : phase;
  $("phase").className = `pill ${phase}`;
  document.querySelectorAll(".mode").forEach((m) => {
    const active = (m.dataset.mode === "off" && phase === "off") || m.dataset.mode === mode;
    m.setAttribute("aria-pressed", active ? "true" : "false");
  });

  facts([
    ["Endpoint", s.endpoint],
    ["PAC", s.pac_url],
    ["SOCKS", s.socks_proxy],
    ["Listening", s.bind],
    ["Desktop proxy", s.desktop_backend && s.desktop_backend !== "none" ? s.desktop_backend : null],
    ["WARP", data.warp && data.warp.status ? data.warp.status : null],
  ]);

  const err = s.error;
  if (err) {
    if (err.code === "needs_registration") {
      banner("One-time registration needed", err.hint || err.message, {
        label: "Register now",
        onClick: async () => {
          try {
            await invoke("register");
            await refresh();
          } catch (e) {
            banner("Registration failed", String(e), { error: true });
          }
        },
      });
    } else {
      banner(`${err.code}`, err.hint ? `${err.message} — ${err.hint}` : err.message, { error: true });
    }
  } else {
    banner(null);
  }

  const warp = data.warp || {};
  if (!err && warp.installed === false) {
    banner("Cloudflare WARP is not installed", warp.install_hint || "", { error: false });
  } else if (!err && warp.daemon_active === false) {
    banner("warp-svc is not running", "Start it with: sudo systemctl enable --now warp-svc", { error: false });
  }

  renderHealth(s.health);
}

async function refresh() {
  try {
    render(await invoke("status"));
  } catch (e) {
    banner("Splitwire daemon is unreachable", String(e), { error: true });
  }
}

async function act(fn) {
  if (busy) return;
  setBusy(true);
  try {
    await fn();
    await refresh();
  } catch (e) {
    banner("Action failed", String(e), { error: true });
  } finally {
    setBusy(false);
  }
}

document.querySelectorAll(".mode").forEach((m) => {
  m.addEventListener("click", () => {
    const mode = m.dataset.mode;
    act(() => (mode === "off" ? invoke("stop") : invoke("start", { mode })));
  });
});

$("check").addEventListener("click", () => act(() => invoke("health")));

$("log").addEventListener("click", async () => {
  const pre = $("log-view");
  pre.hidden = !pre.hidden;
  if (!pre.hidden) pre.textContent = (await invoke("log_tail")) || "(ciadpi log is empty)";
});

$("quit").addEventListener("click", () => invoke("quit"));

listen("splitwire://changed", refresh);
refresh();
setInterval(refresh, 2500);
