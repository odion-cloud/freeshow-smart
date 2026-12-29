const $ = (id) => document.getElementById(id);

function esc(str) {
  return String(str || "").replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
}

function fmtBytes(bytes) {
  if (!bytes || bytes <= 0) return "";
  if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${Math.round(bytes / 1024)} KB`;
}

async function api(url, opts) {
  const r = await fetch(url, opts);
  return r.json();
}

function switchTab(name) {
  document.querySelectorAll(".tab").forEach((b) => {
    const active = b.dataset.tab === name;
    b.classList.toggle("active", active);
    b.setAttribute("aria-selected", String(active));
  });
  document.querySelectorAll(".panel-view").forEach((p) => {
    p.classList.toggle("active", p.id === `tab-${name}`);
  });
  if (name === "models") loadModels();
  if (name === "notes") loadNotes();
}

document.querySelectorAll(".tab").forEach((b) => {
  b.addEventListener("click", () => switchTab(b.dataset.tab));
});

async function act(name) {
  await api("/" + name, { method: "POST" });
  refresh();
}

async function sendRef(ref) {
  await api("/project", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ reference: ref }),
  });
}

async function projectClear() {
  await api("/project", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ clear: true }),
  });
}

async function selectModel(id) {
  await api("/models/select", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ id }),
  });
  await loadModels();
  await loadMeta();
}

async function loadModels() {
  try {
    const data = await api("/models");
    const groups = [
      { key: "stt", label: "Speech-to-Text Models" },
      { key: "addon", label: "Audio Isolation & Addons" },
      { key: "brain", label: "Local Brain LLMs (Notes & Outlines)" },
    ];
    let html = "";
    for (const g of groups) {
      const items = (data.models || []).filter((m) => m.group === g.key);
      if (!items.length) continue;
      html += `<div class="model-group-title">${esc(g.label)}</div>`;
      for (const m of items) {
        const badge = m.installed
          ? `<span class="badge ok">Installed · ${fmtBytes(m.size_bytes)}</span>`
          : `<span class="badge warn">Not Installed</span>`;
        const native = m.native_rust ? `<span class="badge accent">Native Rust</span>` : "";
        const btn =
          g.key === "stt" && m.installed
            ? m.active
              ? `<span class="badge accent">Active</span>`
              : `<button onclick="selectModel('${esc(m.id)}')">Use Model</button>`
            : "";
        html += `<div class="model-row ${m.active ? "active-model" : ""}">
          <div class="model-info">
            <div class="model-title">${esc(m.name)} ${badge} ${native}</div>
            <div class="model-note">${esc(m.note)}</div>
          </div>
          <div>${btn}</div>
        </div>`;
      }
    }
    $("modelsList").innerHTML = html || `<div class="muted">No models found.</div>`;
  } catch {
    $("modelsList").textContent = "Failed to scan local models.";
  }
}

async function loadNotes() {
  try {
    const data = await api("/notes");
    const files = data.files || [];
    if (!files.length) {
      $("notesList").innerHTML = `<div class="muted">No daily transcript files yet.</div>`;
      return;
    }
    $("notesList").innerHTML = files
      .map(
        (f) => `<button class="note-item" onclick="openNote('${esc(f.name)}')">
          <span>${esc(f.name)}</span>
          <span class="badge">${fmtBytes(f.size)}</span>
        </button>`
      )
      .join("");
  } catch {
    $("notesList").textContent = "Could not load notes folder.";
  }
}

async function openNote(name) {
  try {
    const data = await api("/notes/" + encodeURIComponent(name));
    $("noteTitle").textContent = name;
    $("noteBody").textContent = data.content || "(empty)";
  } catch {
    $("noteBody").textContent = "Failed to read note.";
  }
}

async function loadMeta() {
  const [cfg, bibles, devs, modData] = await Promise.all([
    api("/config"),
    api("/bibles"),
    api("/devices"),
    api("/models"),
  ]);
  const sttModels = (modData.models || []).filter((m) => m.group === "stt");
  $("activeModelSel").innerHTML = sttModels
    .map(
      (m) =>
        `<option value="${esc(m.id)}" ${m.id === cfg.active_model ? "selected" : ""}>${esc(m.name)}${
          m.installed ? " (Installed)" : " (Missing)"
        }</option>`
    )
    .join("");
  $("bibleSel").innerHTML = (bibles.files || [])
    .map((f) => `<option value="${esc(f)}" ${f === cfg.bible_file ? "selected" : ""}>${esc(f)}</option>`)
    .join("");
  $("micSel").innerHTML =
    `<option value="">System Default</option>` +
    (devs.devices || [])
      .map((d) => `<option value="${esc(d)}" ${d === cfg.mic_device ? "selected" : ""}>${esc(d)}</option>`)
      .join("");
  $("restUrl").value = cfg.freeshow_rest_url || "http://127.0.0.1:5506";
  $("authKey").value = cfg.freeshow_auth_key || "";
  $("threadsInp").value = cfg.threads || 2;
  $("autoSel").value = String(Boolean(cfg.auto_present));
  $("voiceIsoSel").value = String(Boolean(cfg.voice_isolation));
}

async function saveCfg() {
  const body = {
    active_model: $("activeModelSel").value,
    bible_file: $("bibleSel").value,
    mic_device: $("micSel").value,
    freeshow_rest_url: $("restUrl").value.trim(),
    freeshow_auth_key: $("authKey").value,
    threads: Number($("threadsInp").value) || 2,
    auto_present: $("autoSel").value === "true",
    voice_isolation: $("voiceIsoSel").value === "true",
  };
  await api("/config", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  $("saveMsg").textContent = "Saved to ai-smart-rust.json";
  setTimeout(() => {
    $("saveMsg").textContent = "";
  }, 2500);
  refresh();
}

async function refresh() {
  try {
    const s = await api("/status");
    $("stateBadge").textContent = s.state;
    $("stateBadge").className = "badge " + (s.state === "listening" ? "ok" : s.state === "error" ? "err" : "");
    $("fsBadge").textContent = s.freeshow_connected ? "FreeShow: Connected" : "FreeShow: Offline (port 5506)";
    $("fsBadge").className = "badge " + (s.freeshow_connected ? "ok" : "err");
    $("stats").innerHTML = `<span>Engine: <b>${esc(s.model)}</b></span><span>Threads: <b>${s.threads}</b></span><span>Bible: <b>${esc(s.bible_name)}</b></span><span>Words: <b>${s.total_words}</b></span><span>RTF: <b>${s.ewma_rtf.toFixed(2)}</b></span><span>RAM: <b>${s.rss_mb.toFixed(1)} MB</b></span>`;
    const tr = $("transcript");
    const finHtml = s.finalized ? esc(s.finalized) : "";
    const parHtml = s.partial ? ` <span class="partial">${esc(s.partial)}</span>` : "";
    tr.innerHTML = finHtml + parHtml || "Click Start Listening to begin…";
    tr.scrollTop = tr.scrollHeight;
    if (s.detections && s.detections.length) {
      $("detections").innerHTML = s.detections
        .map(
          (d) => `<div class="det-item">
            <div class="det-meta">
              <div class="det-ref">${esc(d.reference)}</div>
              <div class="det-txt">${esc(d.verse_text || "")}</div>
            </div>
            <button onclick="sendRef('${esc(d.reference)}')">Present</button>
          </div>`
        )
        .join("");
    }
  } catch {}
}

loadMeta().then(refresh);
setInterval(refresh, 550);
