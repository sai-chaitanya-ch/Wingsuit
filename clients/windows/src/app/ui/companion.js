/* ==========================================================================
   WINGSUIT COMPANION, MASCOT ORCHESTRATOR & RIGHT-RAIL REAL DATA RENDERER
   Connects real Wingsuit events to the Bubble Mascot state machine, provides
   an explicitly labeled Simulated Preview strip for testing, and renders
   truthful Integrations / Today's Tasks / Productivity panels from real state.
   ========================================================================== */
(() => {
  const COMPANION_SIZES = [112, 144, 176, 212];
  const PREVIEW_STATES = [
    { id: "idle", label: "Idle" },
    { id: "listening", label: "Listening" },
    { id: "thinking", label: "Thinking" },
    { id: "speaking", label: "Speaking" },
    { id: "executing", label: "Executing" },
    { id: "success", label: "Success" },
    { id: "error", label: "Error" },
    { id: "permission", label: "Permission" },
    { id: "happy", label: "Happy" },
    { id: "excited", label: "Excited" },
    { id: "minimized", label: "Minimized" },
  ];

  const state = {
    heroMascot: null,
    companionMascot: null,
    liveState: "idle",
    previewState: null,
    transientTimer: null,
    companionSize: Number(localStorage.getItem("wingsuit.companionSize") || 144),
    reducedMotion: localStorage.getItem("wingsuit.reducedMotion") === "1",
    snapEdgeEnabled: localStorage.getItem("wingsuit.snapEdge") !== "0",
    displayName: localStorage.getItem("wingsuit.displayName") || "",
    lastAgenda: null,
    lastStartup: null,
    prodRange: "week",
  };

  if (!COMPANION_SIZES.includes(state.companionSize)) state.companionSize = 144;
  if (state.reducedMotion) document.documentElement.setAttribute("data-reduced-motion", "true");

  function effectiveState() {
    return state.previewState || state.liveState || "idle";
  }

  function applyMascotVisuals(meta = {}) {
    const active = effectiveState();
    const def = window.WingsuitMascot?.STATE_MAP?.[active] || { label: "Idle", sub: "Ready" };
    const isPreview = !!state.previewState;

    if (state.heroMascot) state.heroMascot.setState(active, meta);
    if (state.companionMascot) state.companionMascot.setState(active, meta);

    const cap = document.getElementById("hero-mascot-caption");
    if (cap) {
      cap.innerHTML = `<strong>${isPreview ? "Preview: " : ""}${def.label}</strong><span>· ${isPreview ? "Simulated" : def.sub}</span>`;
    }
    const pill = document.getElementById("ws-state-pill");
    if (pill) {
      pill.textContent = isPreview ? `PREVIEW · ${def.label}` : `LIVE · ${def.label}`;
      pill.classList.toggle("is-preview", isPreview);
    }
    const compChip = document.getElementById("companion-state-chip");
    const compShell = document.getElementById("companion-shell");
    if (compChip) compChip.textContent = isPreview ? `Preview · ${def.label}` : def.label;
    if (compShell) compShell.dataset.activeState = active !== "idle" ? "true" : "false";

    document.querySelectorAll(".preview-state-btn").forEach((b) => {
      b.classList.toggle("active", b.dataset.previewState === state.previewState);
    });
    const resetBtn = document.getElementById("btn-preview-live");
    if (resetBtn) resetBtn.hidden = !isPreview;
  }

  function setLiveState(nextState, opts = {}) {
    clearTimeout(state.transientTimer);
    state.liveState = nextState || "idle";
    applyMascotVisuals(opts);
    if (opts.holdMs && opts.holdMs > 0) {
      const returnTo = opts.returnTo || "idle";
      state.transientTimer = setTimeout(() => {
        if (state.liveState === nextState) {
          state.liveState = returnTo;
          applyMascotVisuals();
        }
      }, opts.holdMs);
    }
  }

  function setPreviewState(nextState) {
    state.previewState = nextState || null;
    applyMascotVisuals({ syntheticCadence: nextState === "speaking" });
  }

  function setAudioLevel(rms) {
    state.heroMascot?.setAudioLevel(rms);
    state.companionMascot?.setAudioLevel(rms);
  }

  function setTtsAmplitude(rms) {
    state.heroMascot?.setTtsAmplitude(rms);
    state.companionMascot?.setTtsAmplitude(rms);
  }

  function setReducedMotion(flag) {
    state.reducedMotion = !!flag;
    localStorage.setItem("wingsuit.reducedMotion", state.reducedMotion ? "1" : "0");
    document.documentElement.setAttribute("data-reduced-motion", state.reducedMotion ? "true" : "false");
    state.heroMascot?.setReducedMotion(state.reducedMotion);
    state.companionMascot?.setReducedMotion(state.reducedMotion);
  }

  function setDisplayName(name) {
    state.displayName = String(name || "").trim().slice(0, 48);
    localStorage.setItem("wingsuit.displayName", state.displayName);
    renderGreeting();
  }

  function renderGreeting() {
    const nameEl = document.getElementById("hero-user-name");
    const profName = document.getElementById("ws-profile-name");
    const profAvatar = document.getElementById("ws-profile-avatar");
    const clean = state.displayName.trim();
    if (nameEl) {
      nameEl.textContent = clean ? ` ${clean}!` : "!";
      nameEl.title = "Click to set your greeting name";
    }
    if (profName) profName.textContent = clean || "Local Workspace";
    if (profAvatar) profAvatar.textContent = (clean || "W").slice(0, 1).toUpperCase();
  }

  function cycleCompanionSize(postFn) {
    const idx = COMPANION_SIZES.indexOf(state.companionSize);
    state.companionSize = COMPANION_SIZES[(idx + 1) % COMPANION_SIZES.length];
    localStorage.setItem("wingsuit.companionSize", String(state.companionSize));
    applyCompanionSize(postFn);
  }

  function setCompanionSize(px, postFn) {
    const num = Number(px) || 144;
    state.companionSize = Math.max(96, Math.min(240, num));
    localStorage.setItem("wingsuit.companionSize", String(state.companionSize));
    applyCompanionSize(postFn);
  }

  function applyCompanionSize(postFn) {
    const s = state.companionSize;
    const winW = s + 64;
    const winH = s + 68;
    state.companionMascot?.setSize(s);
    const lbl = document.getElementById("cfg-companion-size-val");
    if (lbl) lbl.textContent = `${s}px`;
    const rng = document.getElementById("cfg-companion-size");
    if (rng) rng.value = String(s);
    if (typeof postFn === "function") {
      postFn({ type: "set_mode", mode: "companion", width: winW, height: winH });
    }
  }

  // Truthful Integrations Grid — ONLY real Wingsuit integrations & services!
  function renderIntegrations({ config, keys, routingPrefs, agenda, startup, onNavigateSettings }) {
    const grid = document.getElementById("rail-integ-grid");
    if (!grid) return;

    const keySet = new Set(
      (Array.isArray(keys) ? keys : [])
        .filter((k) => k && k.in_credential_manager)
        .map((k) => String(k.account || "").toUpperCase())
    );
    const activeProvider = String(config?.provider || "").split(":")[0].toLowerCase();
    const browsers = Array.isArray(routingPrefs?.browsers) ? routingPrefs.browsers : [];
    const services = Array.isArray(startup?.services) ? startup.services : [];
    const ollamaRunning = services.some((s) => /ollama/i.test(s.id || s.name || "") && (s.status === "healthy" || s.status === "running"));
    const omniRunning = services.some((s) => /omni/i.test(s.id || s.name || "") && (s.status === "healthy" || s.status === "running"));

    const items = [
      {
        label: "Calendar",
        glyph: "C",
        bg: "linear-gradient(135deg, #2563eb, #38bdf8)",
        status: agenda?.calendar_configured ? "on" : "off",
        title: agenda?.calendar_configured ? "Google Calendar .ics configured" : "Configure Google Calendar (.ics) in Settings",
        tab: "startup",
      },
      {
        label: "Gmail",
        glyph: "M",
        bg: "linear-gradient(135deg, #991b1b, #e11d48)",
        status: agenda?.gmail_configured ? "avail" : "off",
        title: agenda?.gmail_configured
          ? "Credentials stored · Live Gmail sync coming soon"
          : "Reserve Gmail App Password slot (sync coming soon)",
        tab: "startup",
      },
      {
        label: "Gemini",
        glyph: "G",
        bg: "linear-gradient(135deg, #4f46e5, #2de8ff)",
        status: keySet.has("GEMINI_API_KEY") || activeProvider === "gemini" ? "on" : "off",
        title: keySet.has("GEMINI_API_KEY") ? "Gemini API key saved" : "Add Gemini key in AI Providers",
        tab: "providers",
      },
      {
        label: "OpenAI",
        glyph: "O",
        bg: "linear-gradient(135deg, #0f766e, #2dd4bf)",
        status: keySet.has("OPENAI_API_KEY") || activeProvider === "openai" ? "on" : "off",
        title: keySet.has("OPENAI_API_KEY") ? "OpenAI API key saved" : "Add OpenAI key in AI Providers",
        tab: "providers",
      },
      {
        label: "Ollama",
        glyph: "L",
        bg: "linear-gradient(135deg, #334155, #64748b)",
        status: ollamaRunning || activeProvider === "ollama" ? "on" : "off",
        title: ollamaRunning ? "Local Ollama running" : "Configure local Ollama endpoint",
        tab: "providers",
      },
      {
        label: "OmniRoute",
        glyph: "R",
        bg: "linear-gradient(135deg, #7c3aed, #c084fc)",
        status: omniRunning || activeProvider === "omniroute" ? "on" : "off",
        title: omniRunning ? "OmniRoute gateway active" : "Configure local OmniRoute gateway",
        tab: "providers",
      },
      {
        label: browsers[0]?.name ? browsers[0].name.split(" ")[0] : "Browsers",
        glyph: browsers[0]?.name ? browsers[0].name[0].toUpperCase() : "B",
        bg: "linear-gradient(135deg, #0284c7, #22d3ee)",
        status: browsers.length ? "avail" : "off",
        title: browsers.length ? `${browsers.length} browser(s) detected for routing` : "Configure App & Web Routing",
        tab: "routing",
      },
      {
        label: "Add New",
        glyph: "+",
        bg: "rgba(30, 56, 118, 0.72)",
        status: "none",
        title: "Open Integrations & Startup Settings",
        tab: "startup",
      },
    ];

    grid.innerHTML = "";
    for (const it of items) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "integ-tile";
      btn.title = it.title;
      btn.innerHTML = `
        <span class="integ-icon" style="background:${it.bg};">
          ${it.glyph}
          ${it.status !== "none" ? `<span class="integ-dot ${it.status}"></span>` : ""}
        </span>
        <span class="integ-label">${it.label}</span>
      `;
      btn.onclick = () => onNavigateSettings?.(it.tab);
      grid.appendChild(btn);
    }
  }

  // Truthful Today's Tasks — combines real calendar events & today's real task history
  function renderTodayTasks({ agenda, history, onOpenHistory, onSyncCalendar, onReplayTask }) {
    const list = document.getElementById("rail-today-list");
    if (!list) return;

    const events = Array.isArray(agenda?.events) ? agenda.events : [];
    const now = new Date();
    const startOfDay = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
    const todaysRuns = (Array.isArray(history) ? history : []).filter((h) => (h.started_ms || 0) >= startOfDay);

    const rows = [];
    for (const ev of events.slice(0, 3)) {
      rows.push({
        kind: "event",
        title: ev.summary || "Calendar event",
        time: String(ev.start || "").split(" ").slice(-1)[0] || "",
        done: false,
        err: false,
        url: ev.meet_url || null,
      });
    }
    const remaining = Math.max(0, 4 - rows.length);
    for (const run of todaysRuns.slice(0, remaining)) {
      const t = run.started_ms ? new Date(run.started_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : "";
      rows.push({
        kind: "run",
        title: run.title || "Task",
        time: t,
        done: !!run.landed,
        err: !run.landed && run.outcome !== "stopped",
      });
    }

    if (!rows.length) {
      list.innerHTML = `<div class="rail-empty">No events or tasks logged today.<br/><span style="color:#60a5fa; font-size:11px;">Run a prompt or connect Calendar.</span></div>`;
      return;
    }

    list.innerHTML = "";
    for (const r of rows) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "task-row";
      const cls = r.done ? "task-check done" : r.err ? "task-check err" : "task-check";
      btn.innerHTML = `
        <span class="${cls}">${r.done ? '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2.6" stroke-linecap="round" stroke-linejoin="round"><path d="M3.2 8.4l3 3 6.6-6.8"/></svg>' : r.err ? "!" : ""}</span>
        <span class="task-name"></span>
        <span class="task-time"></span>
      `;
      btn.querySelector(".task-name").textContent = r.title;
      btn.querySelector(".task-time").textContent = r.time;
      btn.onclick = () => {
        if (r.kind === "run") onReplayTask?.(r.title);
        else if (r.url && /^https?:\/\//i.test(r.url)) window.wingsuitRouting?.resolveAndRun?.(`open ${r.url}`);
        else onSyncCalendar?.();
      };
      list.appendChild(btn);
    }
  }

  // Truthful Productivity Ring — derived strictly from real local history & workflows
  function renderProductivity({ history, workflows }) {
    const valEl = document.getElementById("prod-ring-val");
    const arcEl = document.getElementById("prod-ring-arc");
    const doneEl = document.getElementById("prod-tasks-done");
    const timeEl = document.getElementById("prod-active-time");
    const wfEl = document.getElementById("prod-wf-count");
    if (!valEl || !arcEl) return;

    const all = Array.isArray(history) ? history : [];
    const now = Date.now();
    const startOfDay = new Date().setHours(0, 0, 0, 0);
    const cutoff = state.prodRange === "today"
      ? startOfDay
      : state.prodRange === "week"
        ? now - 7 * 86400000
        : 0;
    const filtered = all.filter((i) => (i.started_ms || 0) >= cutoff);
    const total = filtered.length;
    const done = filtered.filter((i) => !!i.landed).length;
    const totalMs = filtered.reduce((acc, i) => acc + Math.max(0, Number(i.duration_ms || 0)), 0);

    const C = 2 * Math.PI * 37;
    if (total === 0) {
      valEl.textContent = "—";
      arcEl.style.strokeDasharray = `${C}`;
      arcEl.style.strokeDashoffset = `${C}`;
    } else {
      const pct = Math.round((done / total) * 100);
      valEl.textContent = `${pct}%`;
      arcEl.style.strokeDasharray = `${C}`;
      arcEl.style.strokeDashoffset = `${C * (1 - pct / 100)}`;
    }

    if (doneEl) doneEl.textContent = String(done);
    if (timeEl) {
      if (totalMs === 0) timeEl.textContent = "0s";
      else if (totalMs < 60000) timeEl.textContent = `${(totalMs / 1000).toFixed(1)}s`;
      else timeEl.textContent = `${Math.floor(totalMs / 60000)}m ${Math.round((totalMs % 60000) / 1000)}s`;
    }
    if (wfEl) wfEl.textContent = String(Array.isArray(workflows) ? workflows.length : 0);
  }

  function initPreviewStrip() {
    const row = document.getElementById("preview-states-row");
    if (!row) return;
    row.innerHTML = "";
    for (const s of PREVIEW_STATES) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "preview-state-btn";
      btn.dataset.previewState = s.id;
      btn.textContent = s.label;
      btn.onclick = () => setPreviewState(state.previewState === s.id ? null : s.id);
      row.appendChild(btn);
    }
  }

  function mount({ postFn }) {
    const heroEl = document.getElementById("hero-mascot-mount");
    if (heroEl && window.WingsuitMascot) {
      state.heroMascot = window.WingsuitMascot.create(heroEl, {
        size: 220,
        initialState: "idle",
        interactive: true,
        reducedMotion: state.reducedMotion,
        active: true,
      });
    }
    const compEl = document.getElementById("companion-mascot-mount");
    if (compEl && window.WingsuitMascot) {
      state.companionMascot = window.WingsuitMascot.create(compEl, {
        size: state.companionSize,
        initialState: "idle",
        interactive: true,
        reducedMotion: state.reducedMotion,
        active: false, // Paused until Companion shell is actually shown!
      });
      // Keep canvas crisp & responsive across window resizes / DPI changes
      if (typeof ResizeObserver === "function") {
        if (state.compResizeObs) state.compResizeObs.disconnect();
        state.compResizeObs = new ResizeObserver((entries) => {
          const rect = entries[0]?.contentRect;
          if (!rect || rect.width < 32) return;
          const sz = Math.round(Math.max(64, Math.min(360, Math.min(rect.width, rect.height))));
          state.companionMascot?.setSize?.(sz);
        });
        state.compResizeObs.observe(compEl);
      }
    }
    initPreviewStrip();
    renderGreeting();
    applyMascotVisuals();

    const rangeSel = document.getElementById("prod-range-sel");
    if (rangeSel) {
      rangeSel.addEventListener("change", (e) => {
        state.prodRange = e.target.value || "week";
        window.dispatchEvent(new CustomEvent("wingsuit:refresh-rail"));
      });
    }
    const resetBtn = document.getElementById("btn-preview-live");
    if (resetBtn) resetBtn.addEventListener("click", () => setPreviewState(null));

    const nameEl = document.getElementById("hero-user-name");
    if (nameEl) {
      nameEl.addEventListener("click", () => {
        const next = window.prompt("What should Wingsuit call you? (Stored locally only)", state.displayName || "");
        if (next !== null) setDisplayName(next);
      });
    }

    const sizeSlider = document.getElementById("cfg-companion-size");
    if (sizeSlider) {
      sizeSlider.value = String(state.companionSize);
      const val = document.getElementById("cfg-companion-size-val");
      if (val) val.textContent = `${state.companionSize}px`;
      sizeSlider.addEventListener("input", (e) => setCompanionSize(e.target.value, postFn));
      sizeSlider.addEventListener("change", (e) => {
        setCompanionSize(e.target.value, postFn);
        if (state.companionMascot) state.companionMascot.setSize(state.companionSize);
      });
    }

    const rmToggle = document.getElementById("cfg-reduced-motion");
    if (rmToggle) {
      rmToggle.checked = state.reducedMotion;
      rmToggle.addEventListener("change", (e) => setReducedMotion(e.target.checked));
    }

    const snapToggle = document.getElementById("cfg-snap-edge");
    if (snapToggle) {
      snapToggle.checked = state.snapEdgeEnabled;
      snapToggle.addEventListener("change", (e) => {
        state.snapEdgeEnabled = !!e.target.checked;
        localStorage.setItem("wingsuit.snapEdge", state.snapEdgeEnabled ? "1" : "0");
        postFn?.({ type: "set_edge_snap", enabled: state.snapEdgeEnabled });
      });
    }
    // Sync initial edge-snap preference to native host
    postFn?.({ type: "set_edge_snap", enabled: state.snapEdgeEnabled });
  }

  function syncVisibility(shellMode, viewName) {
    const heroOn = shellMode === "workspace" && viewName === "home";
    const compOn = shellMode === "companion";
    state.heroMascot?.setActive?.(heroOn);
    state.companionMascot?.setActive?.(compOn);
  }

  window.WingsuitCompanion = {
    mount,
    syncVisibility,
    setLiveState,
    setPreviewState,
    setAudioLevel,
    setTtsAmplitude,
    setReducedMotion,
    setDisplayName,
    cycleCompanionSize,
    setCompanionSize,
    applyCompanionSize,
    getCompanionSize: () => state.companionSize,
    isEdgeSnapEnabled: () => state.snapEdgeEnabled,
    getEffectiveState: effectiveState,
    renderIntegrations,
    renderTodayTasks,
    renderProductivity,
    renderGreeting,
    getState: () => state,
  };
})();
