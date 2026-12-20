// Diagnostics window: live daemon/ByeDPI tails and the exportable plain-text bundle. The
// report is built by the daemon, so shell users, hotspot-hub and this window see the same
// facts.
"use strict";

const $ = (id) => document.getElementById(id);
let view = "report";
let currentText = "";
let loading = false;
let lastLoaded = 0;

function setStatus(text, kind = "") {
  const s = $("status");
  s.textContent = text;
  s.className = `status ${kind}`;
}

async function loadView(force = false) {
  if (loading) return;
  if (!force && Date.now() - lastLoaded < 800) return;
  loading = true;
  try {
    if (view === "report") {
      const v = await invoke("diagnostics");
      currentText = v && typeof v === "object" ? (v.text || "") : String(v || "");
      $("path-line").textContent = "Plain-text bundle written under ~/.local/state/splitwire/logs when exported.";
    } else {
      const d = await invoke("logs", { tail: 500 });
      const entry = (d.logs || []).find((l) => l.name === view) || { path: "", text: "", exists: false };
      currentText = entry.text || "(log is empty)";
      $("path-line").textContent = `${entry.path || view} · ${entry.exists ? `${entry.bytes} bytes` : "not created yet"}`;
    }
    const c = $("console");
    const atBottom = c.scrollTop + c.clientHeight >= c.scrollHeight - 24;
    if (c.textContent !== currentText) c.textContent = currentText;
    if (atBottom || force) c.scrollTop = c.scrollHeight;
    lastLoaded = Date.now();
    setStatus(`Updated ${new Date().toLocaleTimeString()}`);
  } catch (e) {
    setStatus(String(e), "error");
  } finally {
    loading = false;
  }
}

for (const b of document.querySelectorAll(".seg-btn")) {
  b.addEventListener("click", () => {
    view = b.dataset.view;
    for (const x of document.querySelectorAll(".seg-btn")) x.setAttribute("aria-selected", x === b ? "true" : "false");
    loadView(true);
  });
}

$("refresh").addEventListener("click", () => loadView(true));
$("copy").addEventListener("click", async () => {
  try {
    await navigator.clipboard.writeText(currentText);
    setStatus("Copied to clipboard.", "ok");
  } catch (e) {
    setStatus(`Copy failed: ${e}`, "error");
  }
});
$("export").addEventListener("click", async () => {
  setStatus("Exporting diagnostic bundle…");
  try {
    const path = await invoke("export_diagnostics");
    setStatus(`Exported to ${path}`, "ok");
    loadView(true);
  } catch (e) {
    setStatus(`Export failed: ${e}`, "error");
  }
});
$("close").addEventListener("click", () => invoke("close_window", { label: "logs" }));
document.addEventListener("keydown", (e) => {
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.key === "Escape") invoke("close_window", { label: "logs" });
  else if (ctrl && e.key.toLowerCase() === "r") { e.preventDefault(); loadView(true); }
  else if (ctrl && e.key.toLowerCase() === "c" && String(window.getSelection()).length === 0) $("copy").click();
});
$("console").innerHTML = "";
setInterval(() => {
  if ($("auto").checked) loadView();
}, 3000);
loadView(true);
