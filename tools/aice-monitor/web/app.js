"use strict";

(() => {
  const DEFAULT_FILTERS = Object.freeze({
    tab: "problems",
    project: "",
    status: "all",
    kind: "all",
    regressed: false,
    repeating: false,
    surface: "",
    operation: "",
    agent: "",
    window: "all",
    q: "",
    hide_ephemeral: true,
    sort: "open_first",
  });

  const state = {
    filters: { ...DEFAULT_FILTERS },
    lastProblemsData: null,
    statsLoaded: false,
    statsIncludeEphemeral: false,
    activeProblemId: null,
    activeProblemSummary: null,
    activeBriefMd: null,
    problemsReqSeq: 0,
    detailReqSeq: 0,
    searchDebounce: null,
    knownProjects: [],
  };

  const $ = (id) => document.getElementById(id);

  const els = {
    tabProblems: $("tab-problems"),
    tabStats: $("tab-stats"),
    tabOpenCount: $("tab-open-count"),
    tabRegressedCount: $("tab-regressed-count"),
    panelProblems: $("panel-problems"),
    panelStats: $("panel-stats"),

    healthPill: $("health-pill"),
    healthLabel: $("health-label"),
    btnRefresh: $("btn-refresh"),
    btnLogProblem: $("btn-log-problem"),
    globalError: $("global-error"),
    globalErrorText: $("global-error-text"),
    btnRetry: $("btn-retry"),

    kpiOpen: $("kpi-open"),
    kpiOpenValue: $("kpi-open-value"),
    kpiOpenSub: $("kpi-open-sub"),
    kpiRegressed: $("kpi-regressed"),
    kpiRegressedValue: $("kpi-regressed-value"),
    kpiRepeating: $("kpi-repeating"),
    kpiRepeatingValue: $("kpi-repeating-value"),
    kpiSolved: $("kpi-solved"),
    kpiSolvedValue: $("kpi-solved-value"),
    kpiOcc7dSub: $("kpi-occ7d-sub"),

    filterProject: $("filter-project"),
    btnInspectProject: $("btn-inspect-project"),
    filterQ: $("filter-q"),
    filterSurface: $("filter-surface"),
    filterOperation: $("filter-operation"),
    filterAgent: $("filter-agent"),
    filterWindow: $("filter-window"),
    filterSort: $("filter-sort"),
    toggleRegressed: $("toggle-regressed"),
    toggleRepeating: $("toggle-repeating"),
    toggleHideEphemeral: $("toggle-hide-ephemeral"),
    resultsSummary: $("results-summary"),
    btnResetFilters: $("btn-reset-filters"),
    problemsList: $("problems-list"),

    statsLoading: $("stats-loading"),
    statsContent: $("stats-content"),
    toggleStatsIncludeEphemeral: $("toggle-stats-include-ephemeral"),
    statsScopeNote: $("stats-scope-note"),
    statsKpiStrip: $("stats-kpi-strip"),
    statsGainMeta: $("stats-gain-meta"),
    statsGainBody: $("stats-gain-body"),
    statsRoutingMeta: $("stats-routing-meta"),
    statsRoutingBody: $("stats-routing-body"),
    statsCategoriesBody: $("stats-categories-body"),
    statsAnomaliesMeta: $("stats-anomalies-meta"),
    statsAnomaliesBody: $("stats-anomalies-body"),
    statsProjectsMeta: $("stats-projects-meta"),
    btnStatsShowAllProjects: $("btn-stats-show-all-projects"),
    statsProjectsTbody: $("stats-projects-tbody"),

    drawerBackdrop: $("drawer-backdrop"),
    drawer: $("problem-drawer"),
    drawerClose: $("drawer-close"),
    drawerBadges: $("drawer-badges"),
    drawerTitle: $("drawer-title"),
    drawerSubtitle: $("drawer-subtitle"),
    btnCopyBrief: $("btn-copy-brief"),
    btnPreviewBrief: $("btn-preview-brief"),
    btnDrawerQuickToggle: $("btn-drawer-quick-toggle"),
    briefPreviewWrap: $("brief-preview-wrap"),
    briefPreviewStatus: $("brief-preview-status"),
    briefPreviewText: $("brief-preview-text"),
    drawerMetaGrid: $("drawer-meta-grid"),
    triageForm: $("triage-form"),
    triageStatus: $("triage-status"),
    triageVersion: $("triage-version"),
    triageCommit: $("triage-commit"),
    triageNote: $("triage-note"),
    triageFeedback: $("triage-feedback"),
    btnSaveTriage: $("btn-save-triage"),
    drawerReplaySection: $("drawer-replay-section"),
    drawerReplayList: $("drawer-replay-list"),
    drawerFilesCount: $("drawer-files-count"),
    drawerFilesTbody: $("drawer-files-tbody"),
    drawerOccCount: $("drawer-occ-count"),
    drawerOccurrencesList: $("drawer-occurrences-list"),

    projectModal: $("project-modal"),
    projectModalTitle: $("project-modal-title"),
    projectModalRoot: $("project-modal-root"),
    projectModalClose: $("project-modal-close"),
    projectModalBody: $("project-modal-body"),

    manualModal: $("manual-modal"),
    manualModalClose: $("manual-modal-close"),
    manualCancel: $("manual-cancel"),
    manualForm: $("manual-form"),
    manualError: $("manual-error"),
    manualTitle: $("manual-title"),
    manualProject: $("manual-project"),
    manualCategory: $("manual-category"),
    manualFile: $("manual-file"),
    manualOperation: $("manual-operation"),
    manualSurface: $("manual-surface"),
    manualDescription: $("manual-description"),
    manualSubmit: $("manual-submit"),
    knownProjectsList: $("known-projects-list"),

    toastRoot: $("toast-root"),
  };

  /* ---------------- Safe DOM helpers (textContent + createElement only) ---------------- */

  function el(tag, className, text) {
    const node = document.createElement(tag);
    if (className) node.className = className;
    if (text !== undefined && text !== null) node.textContent = String(text);
    return node;
  }

  function clear(node) {
    node.replaceChildren();
  }

  function toast(message, variant = "info") {
    const item = el("div", `toast${variant === "error" ? " is-error" : variant === "success" ? " is-success" : ""}`, message);
    els.toastRoot.appendChild(item);
    window.setTimeout(() => {
      item.remove();
    }, 3200);
  }

  function showGlobalError(msg) {
    if (!msg) {
      els.globalError.classList.add("is-hidden");
      els.globalErrorText.textContent = "";
      return;
    }
    els.globalErrorText.textContent = msg;
    els.globalError.classList.remove("is-hidden");
  }

  /* ---------------- Formatting & Normalization helpers ---------------- */

  function asNumber(val, fallback = 0) {
    if (typeof val === "number" && Number.isFinite(val)) return val;
    if (typeof val === "string" && val.trim() !== "") {
      const n = Number(val);
      if (Number.isFinite(n)) return n;
    }
    return fallback;
  }

  function fmtInt(val) {
    return Math.round(asNumber(val, 0)).toLocaleString("en-US");
  }

  function fmtTokens(val) {
    const n = asNumber(val, 0);
    const abs = Math.abs(n);
    const sign = n < 0 ? "-" : "";
    if (abs >= 1_000_000) return `${sign}${(abs / 1_000_000).toFixed(2)}M`;
    if (abs >= 10_000) return `${sign}${(abs / 1_000).toFixed(1)}k`;
    return `${sign}${Math.round(abs).toLocaleString("en-US")}`;
  }

  function fmtPct(val) {
    const n = asNumber(val, NaN);
    if (!Number.isFinite(n)) return "—";
    return `${n.toFixed(1)}%`;
  }

  function parseTimestampMs(raw) {
    if (typeof raw === "number" && Number.isFinite(raw)) {
      return raw < 10_000_000_000 ? raw * 1000 : raw;
    }
    if (typeof raw === "string" && raw.trim() !== "") {
      const asNum = Number(raw);
      if (Number.isFinite(asNum)) {
        return asNum < 10_000_000_000 ? asNum * 1000 : asNum;
      }
      const parsed = Date.parse(raw);
      if (Number.isFinite(parsed)) return parsed;
    }
    return 0;
  }

  function fmtTimeExact(raw) {
    const ms = parseTimestampMs(raw);
    if (!ms) return "—";
    return new Date(ms).toISOString().replace("T", " ").slice(0, 19) + " UTC";
  }

  function fmtTimeRel(raw) {
    const ms = parseTimestampMs(raw);
    if (!ms) return "—";
    const diffSec = Math.round((Date.now() - ms) / 1000);
    if (diffSec < 0) return new Date(ms).toISOString().slice(0, 10);
    if (diffSec < 60) return "just now";
    if (diffSec < 3600) return `${Math.floor(diffSec / 60)}m ago`;
    if (diffSec < 86400) return `${Math.floor(diffSec / 3600)}h ago`;
    if (diffSec < 86400 * 30) return `${Math.floor(diffSec / 86400)}d ago`;
    return new Date(ms).toISOString().slice(0, 10);
  }

  function normStatus(val) {
    return String(val || "open").toLowerCase() === "solved" ? "solved" : "open";
  }

  function normKind(val) {
    const s = String(val || "error").toLowerCase();
    if (s.includes("silent")) return "silent_pattern";
    if (s.includes("manual")) return "manual";
    return "error";
  }

  function kindLabel(kind) {
    const k = normKind(kind);
    if (k === "silent_pattern") return "Silent Turn-Tax";
    if (k === "manual") return "Manual";
    return "Error";
  }

  function kindClass(kind) {
    const k = normKind(kind);
    if (k === "silent_pattern") return "kind-silent";
    if (k === "manual") return "kind-manual";
    return "kind-error";
  }

  function projectShortName(root, fallbackName) {
    if (fallbackName && String(fallbackName).trim()) return String(fallbackName);
    const cleaned = String(root || "").replace(/\/+$/, "");
    if (!cleaned) return "unknown";
    const parts = cleaned.split("/");
    return parts[parts.length - 1] || cleaned;
  }

  function makeBadgeStatus(problem) {
    const solved = normStatus(problem.status) === "solved";
    const regressed = !solved && Boolean(problem.regressed);
    if (regressed) {
      const pill = el("span", "status-pill status-regressed");
      pill.appendChild(el("span", "pulse-dot"));
      pill.appendChild(el("span", "", "REGRESSED"));
      return pill;
    }
    if (solved) return el("span", "status-pill status-solved", "SOLVED");
    return el("span", "status-pill status-open", "OPEN");
  }

  function makeKvItem(key, value, mono = false) {
    const box = el("div", "kv-item");
    box.appendChild(el("div", "kv-key", key));
    const valText = value === undefined || value === null || value === "" ? "—" : String(value);
    box.appendChild(el("div", `kv-val${mono ? " mono" : ""}`, valText));
    return box;
  }

  function barLevel(value, max) {
    if (!max || max <= 0 || value <= 0) return "0";
    const ratio = Math.max(0.08, Math.min(1, value / max));
    return String(Math.max(1, Math.min(10, Math.round(ratio * 10))));
  }

  /* ---------------- URL Query Sync ---------------- */

  function readFiltersFromUrl() {
    let raw = window.location.search;
    if (!raw && window.location.hash && window.location.hash.length > 1) {
      raw = "?" + window.location.hash.slice(1).replace(/^\?/, "");
    }
    const params = new URLSearchParams(raw);
    const f = { ...DEFAULT_FILTERS };
    if (params.get("tab") === "stats") f.tab = "stats";
    if (params.has("project")) f.project = params.get("project") || "";
    const status = params.get("status");
    if (status === "open" || status === "solved" || status === "all") f.status = status;
    const kind = params.get("kind");
    if (kind === "error" || kind === "silent_pattern" || kind === "manual" || kind === "all") f.kind = kind;
    if (params.get("regressed") === "1" || params.get("regressed") === "true") f.regressed = true;
    if (params.get("repeating") === "1" || params.get("repeating") === "true") f.repeating = true;
    if (params.has("surface")) f.surface = params.get("surface") || "";
    if (params.has("operation")) f.operation = params.get("operation") || "";
    if (params.has("agent")) f.agent = params.get("agent") || "";
    const win = params.get("window");
    if (win === "24h" || win === "7d" || win === "30d" || win === "all") f.window = win;
    if (params.has("q")) f.q = params.get("q") || "";
    const hideEph = params.get("hide_ephemeral");
    if (hideEph === "0" || hideEph === "false") f.hide_ephemeral = false;
    else if (hideEph === "1" || hideEph === "true") f.hide_ephemeral = true;
    const sort = params.get("sort");
    if (sort === "open_first" || sort === "recurrence" || sort === "wasted" || sort === "recent") f.sort = sort;
    state.filters = f;
  }

  function syncUrlFromFilters() {
    const f = state.filters;
    const p = new URLSearchParams();
    if (f.tab !== DEFAULT_FILTERS.tab) p.set("tab", f.tab);
    if (f.project) p.set("project", f.project);
    if (f.status !== DEFAULT_FILTERS.status) p.set("status", f.status);
    if (f.kind !== DEFAULT_FILTERS.kind) p.set("kind", f.kind);
    if (f.regressed) p.set("regressed", "1");
    if (f.repeating) p.set("repeating", "1");
    if (f.surface) p.set("surface", f.surface);
    if (f.operation) p.set("operation", f.operation);
    if (f.agent) p.set("agent", f.agent);
    if (f.window !== DEFAULT_FILTERS.window) p.set("window", f.window);
    if (f.q) p.set("q", f.q);
    if (!f.hide_ephemeral) p.set("hide_ephemeral", "0");
    if (f.sort !== DEFAULT_FILTERS.sort) p.set("sort", f.sort);
    const qs = p.toString();
    const nextUrl = `${window.location.pathname}${qs ? "?" + qs : ""}`;
    window.history.replaceState(null, "", nextUrl);
  }

  function hasNonDefaultProblemFilters() {
    const f = state.filters;
    return Boolean(
      f.project ||
      f.status !== "all" ||
      f.kind !== "all" ||
      f.regressed ||
      f.repeating ||
      f.surface ||
      f.operation ||
      f.agent ||
      f.window !== "all" ||
      f.q ||
      !f.hide_ephemeral ||
      f.sort !== "open_first"
    );
  }

  function applyFiltersToControls() {
    const f = state.filters;
    els.filterProject.value = f.project;
    els.btnInspectProject.disabled = !f.project;
    els.filterQ.value = f.q;
    els.filterSurface.value = f.surface;
    els.filterOperation.value = f.operation;
    els.filterAgent.value = f.agent;
    els.filterWindow.value = f.window;
    els.filterSort.value = f.sort;
    els.toggleRegressed.checked = f.regressed;
    els.toggleRepeating.checked = f.repeating;
    els.toggleHideEphemeral.checked = f.hide_ephemeral;

    document.querySelectorAll("[data-status]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.status === f.status);
    });
    document.querySelectorAll("[data-kind]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.kind === f.kind);
    });

    els.kpiOpen.classList.toggle("is-selected", f.status === "open" && !f.regressed && !f.repeating);
    els.kpiRegressed.classList.toggle("is-selected", f.regressed);
    els.kpiRepeating.classList.toggle("is-selected", f.repeating && !f.regressed);
    els.kpiSolved.classList.toggle("is-selected", f.status === "solved");

    els.btnResetFilters.classList.toggle("is-hidden", !hasNonDefaultProblemFilters());

    const isStats = f.tab === "stats";
    els.tabProblems.classList.toggle("is-active", !isStats);
    els.tabProblems.setAttribute("aria-selected", String(!isStats));
    els.tabStats.classList.toggle("is-active", isStats);
    els.tabStats.setAttribute("aria-selected", String(isStats));
    els.panelProblems.classList.toggle("is-hidden", isStats);
    els.panelStats.classList.toggle("is-hidden", !isStats);
  }

  /* ---------------- Fetch helpers ---------------- */

  async function apiFetchJson(url, options = {}) {
    const res = await fetch(url, {
      cache: "no-store",
      ...options,
      headers: {
        Accept: "application/json",
        ...(options.body ? { "Content-Type": "application/json" } : {}),
        ...(options.headers || {}),
      },
    });
    if (!res.ok) {
      let detail = `HTTP ${res.status}`;
      try {
        const body = await res.json();
        if (body && (body.error || body.message)) detail = String(body.error || body.message);
      } catch {
        // ignore non-JSON error bodies
      }
      throw new Error(detail);
    }
    return res.json();
  }

  async function apiFetchText(url) {
    const res = await fetch(url, { cache: "no-store" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    return res.text();
  }

  /* ---------------- Health ---------------- */

  async function loadHealth() {
    try {
      const h = await apiFetchJson("/api/health");
      const ok = Boolean(h && h.ok !== false);
      els.healthPill.classList.toggle("is-ok", ok);
      els.healthPill.classList.toggle("is-bad", !ok);
      const ver = h && h.version ? `v${h.version}` : "live";
      els.healthLabel.textContent = ok ? `Connected · ${ver}` : "Degraded";
      els.healthPill.title = h
        ? `${h.service || "aice-monitor"} (${h.bind || "localhost"}) — ${h.telemetryDir || ""}`
        : "";
    } catch (err) {
      els.healthPill.classList.remove("is-ok");
      els.healthPill.classList.add("is-bad");
      els.healthLabel.textContent = "Offline";
      els.healthPill.title = String(err.message || err);
    }
  }

  /* ---------------- Problems List ---------------- */

  function buildProblemsQueryString() {
    const f = state.filters;
    const p = new URLSearchParams();
    if (f.project) p.set("project", f.project);
    p.set("status", f.status);
    p.set("kind", f.kind);
    if (f.regressed) p.set("regressed", "1");
    if (f.repeating) p.set("repeating", "1");
    if (f.surface) p.set("surface", f.surface);
    if (f.operation) p.set("operation", f.operation);
    if (f.agent) p.set("agent", f.agent);
    p.set("window", f.window);
    if (f.q.trim()) p.set("q", f.q.trim());
    p.set("hide_ephemeral", f.hide_ephemeral ? "1" : "0");
    p.set("sort", f.sort);
    return p.toString();
  }

  async function loadProblems() {
    const seq = ++state.problemsReqSeq;
    syncUrlFromFilters();
    applyFiltersToControls();

    try {
      const data = await apiFetchJson(`/api/problems?${buildProblemsQueryString()}`);
      if (seq !== state.problemsReqSeq) return;
      showGlobalError("");
      state.lastProblemsData = data;
      renderProblemsCounts(data.counts || {});
      syncFacetsAndProjects(data.projects || [], data.facets || {});
      renderProblemsList(data.problems || []);
    } catch (err) {
      if (seq !== state.problemsReqSeq) return;
      showGlobalError(`Failed to load problems: ${err.message || err}`);
      els.resultsSummary.textContent = "Error loading problems";
    }
  }

  function renderProblemsCounts(counts) {
    const open = asNumber(counts.open, 0);
    const regressed = asNumber(counts.regressed, 0);
    const repeating = asNumber(counts.repeating, 0);
    const solved = asNumber(counts.solved, 0);
    const errors = asNumber(counts.errors, 0);
    const silent = asNumber(counts.silentPatterns, 0);
    const manual = asNumber(counts.manual, 0);
    const occ7d = asNumber(counts.occurrences7d, 0);

    els.tabOpenCount.textContent = fmtInt(open);
    if (regressed > 0) {
      els.tabRegressedCount.textContent = `${fmtInt(regressed)}!`;
      els.tabRegressedCount.classList.remove("is-hidden");
    } else {
      els.tabRegressedCount.classList.add("is-hidden");
    }

    els.kpiOpenValue.textContent = fmtInt(open);
    els.kpiOpenSub.textContent = `${fmtInt(errors)} err · ${fmtInt(silent)} silent · ${fmtInt(manual)} manual`;
    els.kpiRegressedValue.textContent = fmtInt(regressed);
    els.kpiRepeatingValue.textContent = fmtInt(repeating);
    els.kpiSolvedValue.textContent = fmtInt(solved);
    els.kpiOcc7dSub.textContent = `Occurrences (7d): ${fmtInt(occ7d)}`;
  }

  function populateSelectPreserve(selectEl, items, defaultLabel) {
    const current = selectEl.value;
    clear(selectEl);
    const optAll = el("option", "", defaultLabel);
    optAll.value = "";
    selectEl.appendChild(optAll);
    for (const item of items) {
      const opt = el("option", "", item.label);
      opt.value = item.value;
      selectEl.appendChild(opt);
    }
    if (current && !items.some((i) => i.value === current)) {
      const extra = el("option", "", current);
      extra.value = current;
      selectEl.appendChild(extra);
    }
    selectEl.value = current;
  }

  function syncFacetsAndProjects(projects, facets) {
    state.knownProjects = Array.isArray(projects) ? projects : [];

    const projOptions = state.knownProjects.map((p) => {
      const root = p.projectRoot || p.root || "";
      const name = projectShortName(root, p.projectName || p.name);
      const open = asNumber(p.openProblems, 0);
      const reg = asNumber(p.regressedProblems, 0);
      const regNote = reg > 0 ? `, ${reg} regressed` : "";
      return {
        value: root,
        label: `${name} (${root}) — ${open} open${regNote}`,
      };
    });
    populateSelectPreserve(els.filterProject, projOptions, "All project folders");
    els.filterProject.value = state.filters.project;
    els.btnInspectProject.disabled = !state.filters.project;

    clear(els.knownProjectsList);
    for (const p of state.knownProjects) {
      const opt = document.createElement("option");
      opt.value = p.projectRoot || p.root || "";
      els.knownProjectsList.appendChild(opt);
    }

    const surfaces = Array.isArray(facets.surfaces) && facets.surfaces.length
      ? facets.surfaces
      : ["mcp", "cli"];
    populateSelectPreserve(
      els.filterSurface,
      surfaces.map((s) => ({ value: s, label: s })),
      "All surfaces"
    );
    els.filterSurface.value = state.filters.surface;

    const ops = Array.isArray(facets.operations) ? facets.operations : [];
    populateSelectPreserve(
      els.filterOperation,
      ops.map((s) => ({ value: s, label: s })),
      "All operations"
    );
    els.filterOperation.value = state.filters.operation;

    const agents = Array.isArray(facets.agents) ? facets.agents : [];
    populateSelectPreserve(
      els.filterAgent,
      agents.map((s) => ({ value: s, label: s })),
      "All agents"
    );
    els.filterAgent.value = state.filters.agent;
  }

  function renderSparkline(trend7d, isRegressed) {
    const arr = Array.isArray(trend7d) && trend7d.length > 0 ? trend7d.slice(-7) : [0, 0, 0, 0, 0, 0, 0];
    while (arr.length < 7) arr.unshift(0);
    const max = Math.max(1, ...arr.map((v) => asNumber(v, 0)));
    const wrap = el("div", "sparkline");
    wrap.title = `7d trend: ${arr.map((v) => asNumber(v, 0)).join(", ")}`;
    arr.forEach((raw) => {
      const val = asNumber(raw, 0);
      const bar = el("span", `spark-bar${val > 0 ? (isRegressed ? " is-regressed" : " is-nonzero") : ""}`);
      bar.dataset.level = barLevel(val, max);
      wrap.appendChild(bar);
    });
    return wrap;
  }

  function renderProblemsList(problems) {
    clear(els.problemsList);
    const list = Array.isArray(problems) ? problems : [];
    els.resultsSummary.textContent = `Showing ${fmtInt(list.length)} ${list.length === 1 ? "problem" : "problems"}`;

    if (list.length === 0) {
      const empty = el("div", "empty-state");
      empty.appendChild(el("h3", "", "No matching problems"));
      empty.appendChild(
        el(
          "p",
          "",
          hasNonDefaultProblemFilters()
            ? "Try broadening your filters or resetting to Open First (All)."
            : "No errors or silent turn-tax patterns have been detected yet."
        )
      );
      if (hasNonDefaultProblemFilters()) {
        const resetBtn = el("button", "btn btn-secondary btn-sm", "Reset filters");
        resetBtn.type = "button";
        resetBtn.addEventListener("click", resetFilters);
        empty.appendChild(resetBtn);
      }
      els.problemsList.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    for (const p of list) {
      frag.appendChild(buildProblemRow(p));
    }
    els.problemsList.appendChild(frag);
  }

  function buildProblemRow(p) {
    const solved = normStatus(p.status) === "solved";
    const regressed = !solved && Boolean(p.regressed);
    const row = el("article", `problem-row${regressed ? " is-regressed" : ""}${solved ? " is-solved" : ""}`);
    row.tabIndex = 0;
    row.setAttribute("role", "button");
    row.setAttribute("aria-label", `Open details for ${p.title || p.category || p.id}`);

    // Status col
    const statusCol = el("div", "status-col");
    statusCol.appendChild(makeBadgeStatus(p));
    const regCount = asNumber(p.regressionCount, 0);
    if (regCount > 0) {
      statusCol.appendChild(el("span", "reg-count", `reopened ×${regCount}`));
    }
    row.appendChild(statusCol);

    // Title col
    const titleCol = el("div", "title-col");
    const titleLine = el("div", "title-line");
    titleLine.appendChild(el("span", `kind-badge ${kindClass(p.kind)}`, kindLabel(p.kind)));
    titleLine.appendChild(el("span", "problem-title", p.title || p.category || "(untitled problem)"));
    titleCol.appendChild(titleLine);

    const metaLine = el("div", "meta-line");
    if (p.category) metaLine.appendChild(el("span", "category-tag", p.category));
    if (Array.isArray(p.surfaces) && p.surfaces.length) {
      metaLine.appendChild(el("span", "", p.surfaces.join(", ")));
    }
    if (Array.isArray(p.operations) && p.operations.length) {
      metaLine.appendChild(el("span", "", p.operations.slice(0, 3).join(", ")));
    }
    if (solved && p.fixedInVersion) {
      metaLine.appendChild(el("span", "", `fixed v${p.fixedInVersion}`));
    }
    titleCol.appendChild(metaLine);
    row.appendChild(titleCol);

    // Recurrence & 7d col
    const recCol = el("div", "recurrence-col");
    const recTop = el("div", "recurrence-top");
    const occ = asNumber(p.occurrences, 0);
    recTop.appendChild(el("span", `recurrence-badge${occ >= 5 ? " is-high" : ""}`, `${fmtInt(occ)}×`));
    recTop.appendChild(renderSparkline(p.trend7d, regressed));
    recCol.appendChild(recTop);

    const seenLine = el("div", "seen-line", `${fmtTimeRel(p.firstSeenMs)} → ${fmtTimeRel(p.lastSeenMs)}`);
    seenLine.title = `First seen: ${fmtTimeExact(p.firstSeenMs)}\nLast seen: ${fmtTimeExact(p.lastSeenMs)}`;
    recCol.appendChild(seenLine);
    row.appendChild(recCol);

    // Impact col
    const impactCol = el("div", "impact-col");
    const turns = asNumber(p.extraTurnsEst, 0);
    const tokens = asNumber(p.wastedTokens, 0);
    impactCol.appendChild(el("span", "impact-turns", turns > 0 ? `+${fmtInt(turns)} turns` : "0 extra turns"));
    impactCol.appendChild(el("span", "impact-tokens", `${fmtTokens(tokens)} wasted tok`));
    row.appendChild(impactCol);

    // Projects col
    const projCol = el("div", "projects-col");
    const projects = Array.isArray(p.projects) ? p.projects : [];
    const projNames = Array.isArray(p.projectNames) ? p.projectNames : [];
    if (projects.length === 0) {
      projCol.appendChild(el("span", "muted-text", "—"));
    } else {
      projects.slice(0, 3).forEach((root, idx) => {
        const chip = el("button", "project-chip", projectShortName(root, projNames[idx]));
        chip.type = "button";
        chip.title = `Filter by ${root}`;
        chip.addEventListener("click", (ev) => {
          ev.stopPropagation();
          state.filters.project = root;
          loadProblems();
        });
        projCol.appendChild(chip);
      });
      if (projects.length > 3) {
        projCol.appendChild(el("span", "muted-text", `+${projects.length - 3}`));
      }
    }
    row.appendChild(projCol);

    // Action col (1-click Solve / Reopen)
    const actionCol = el("div", "action-col");
    const toggleBtn = el(
      "button",
      `btn btn-sm ${solved ? "btn-reopen" : "btn-solve"}`,
      solved ? "Reopen" : "Mark Solved"
    );
    toggleBtn.type = "button";
    toggleBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      quickToggleStatus(p, solved ? "open" : "solved", toggleBtn);
    });
    actionCol.appendChild(toggleBtn);
    row.appendChild(actionCol);

    row.addEventListener("click", () => openProblemDrawer(p.id));
    row.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter" || ev.key === " ") {
        ev.preventDefault();
        openProblemDrawer(p.id);
      }
    });

    return row;
  }

  async function quickToggleStatus(problem, targetStatus, btnEl) {
    const id = problem.id;
    if (!id) return;
    if (btnEl) btnEl.disabled = true;
    try {
      await apiFetchJson(`/api/problems/${encodeURIComponent(id)}`, {
        method: "PATCH",
        body: JSON.stringify({
          status: targetStatus,
          resolutionNote: problem.resolutionNote || "",
          fixedInVersion: problem.fixedInVersion || "",
          fixedCommit: problem.fixedCommit || "",
        }),
      });
      toast(
        targetStatus === "solved" ? "Marked problem as solved." : "Reopened problem.",
        "success"
      );
      state.statsLoaded = false;
      await loadProblems();
      if (state.activeProblemId === id) {
        await openProblemDrawer(id);
      }
    } catch (err) {
      toast(`Failed to update status: ${err.message || err}`, "error");
      if (btnEl) btnEl.disabled = false;
    }
  }

  /* ---------------- Slide-Over Problem Drawer ---------------- */

  function isDrawerOpen() {
    return !els.drawer.classList.contains("is-hidden");
  }

  function closeDrawer() {
    els.drawer.classList.add("is-hidden");
    els.drawerBackdrop.classList.add("is-hidden");
    els.drawerBackdrop.setAttribute("aria-hidden", "true");
    state.activeProblemId = null;
    state.activeProblemSummary = null;
    state.activeBriefMd = null;
  }

  async function openProblemDrawer(id) {
    if (!id) return;
    const seq = ++state.detailReqSeq;
    state.activeProblemId = id;
    state.activeBriefMd = null;

    els.drawer.classList.remove("is-hidden");
    els.drawerBackdrop.classList.remove("is-hidden");
    els.drawerBackdrop.setAttribute("aria-hidden", "false");
    els.briefPreviewWrap.classList.add("is-hidden");
    els.briefPreviewText.textContent = "";
    els.triageFeedback.textContent = "";
    els.drawerTitle.textContent = "Loading problem details…";
    els.drawerSubtitle.textContent = "";
    clear(els.drawerBadges);
    clear(els.drawerMetaGrid);
    clear(els.drawerFilesTbody);
    clear(els.drawerOccurrencesList);
    clear(els.drawerReplayList);
    els.drawerReplaySection.classList.add("is-hidden");

    try {
      const data = await apiFetchJson(`/api/problems/${encodeURIComponent(id)}`);
      if (seq !== state.detailReqSeq) return;
      renderDrawer(data);
    } catch (err) {
      if (seq !== state.detailReqSeq) return;
      els.drawerTitle.textContent = "Unable to load problem";
      els.drawerSubtitle.textContent = String(err.message || err);
      toast(`Failed to load problem detail: ${err.message || err}`, "error");
    }
  }

  function renderDrawer(detail) {
    const s = detail.summary || {};
    state.activeProblemSummary = s;
    const solved = normStatus(s.status) === "solved";

    clear(els.drawerBadges);
    els.drawerBadges.appendChild(makeBadgeStatus(s));
    els.drawerBadges.appendChild(el("span", `kind-badge ${kindClass(s.kind)}`, kindLabel(s.kind)));
    if (s.category) els.drawerBadges.appendChild(el("span", "category-tag", s.category));
    if (asNumber(s.regressionCount, 0) > 0) {
      els.drawerBadges.appendChild(el("span", "reg-count", `reopened ×${s.regressionCount}`));
    }

    els.drawerTitle.textContent = s.title || s.category || s.id || "Problem Details";
    els.drawerSubtitle.textContent = `ID: ${s.id || "—"}  ·  Fingerprint: ${s.fingerprint || "—"}`;

    els.btnDrawerQuickToggle.textContent = solved ? "Reopen Problem" : "Mark Solved";
    els.btnDrawerQuickToggle.className = `btn btn-sm ${solved ? "btn-reopen" : "btn-solve"}`;

    // Meta grid
    clear(els.drawerMetaGrid);
    els.drawerMetaGrid.appendChild(makeKvItem("Occurrences", fmtInt(detail.totalOccurrences ?? s.occurrences)));
    els.drawerMetaGrid.appendChild(makeKvItem("Wasted Tokens", fmtTokens(s.wastedTokens)));
    els.drawerMetaGrid.appendChild(makeKvItem("Extra Turns (est)", `+${fmtInt(s.extraTurnsEst)}`));
    els.drawerMetaGrid.appendChild(makeKvItem("Versions Seen", (s.versionsSeen || []).join(", ") || "—", true));
    els.drawerMetaGrid.appendChild(makeKvItem("First Seen", fmtTimeExact(s.firstSeenMs)));
    els.drawerMetaGrid.appendChild(makeKvItem("Last Seen", fmtTimeExact(s.lastSeenMs)));
    els.drawerMetaGrid.appendChild(makeKvItem("Surfaces", (s.surfaces || []).join(", ") || "—", true));
    els.drawerMetaGrid.appendChild(makeKvItem("Operations", (s.operations || []).join(", ") || "—", true));
    els.drawerMetaGrid.appendChild(makeKvItem("Agents", (s.agents || []).join(", ") || "—"));
    els.drawerMetaGrid.appendChild(makeKvItem("Projects", (s.projects || []).join(", ") || "—", true));

    // Triage form
    els.triageStatus.value = solved ? "solved" : "open";
    els.triageVersion.value = s.fixedInVersion || "";
    els.triageCommit.value = s.fixedCommit || "";
    els.triageNote.value = s.resolutionNote || "";

    // Mini Turn Replay (from occurrences that carry turnReplay steps)
    const occs = Array.isArray(detail.recentOccurrences) ? detail.recentOccurrences : [];
    const replayOccs = occs.filter((o) => Array.isArray(o.turnReplay) && o.turnReplay.length > 0);
    clear(els.drawerReplayList);
    if (replayOccs.length > 0) {
      els.drawerReplaySection.classList.remove("is-hidden");
      replayOccs.slice(0, 5).forEach((occ) => {
        const group = el("div", "replay-group");
        const head = `${fmtTimeExact(occ.timestampMs)} · ${projectShortName(occ.projectRoot, occ.projectName)} · ${occ.filePath || ""}`;
        group.appendChild(el("div", "replay-group-head", head));
        const stepsWrap = el("div", "replay-steps");
        occ.turnReplay.forEach((step) => {
          const card = el("div", "replay-step");
          const sh = el("div", "replay-step-head");
          sh.appendChild(el("span", "replay-turn-num", `Turn ${step.turn ?? "?"}`));
          if (step.role) sh.appendChild(el("span", "category-tag", step.role));
          if (step.tool) sh.appendChild(el("span", "occ-tag", step.tool));
          card.appendChild(sh);
          if (step.summary) card.appendChild(el("div", "replay-summary", step.summary));
          const metrics = [];
          if (asNumber(step.bytes, 0) > 0) metrics.push(`${fmtInt(step.bytes)} B`);
          if (asNumber(step.inputTokens, 0) > 0) metrics.push(`in ${fmtTokens(step.inputTokens)}`);
          if (asNumber(step.cacheReadTokens, 0) > 0) metrics.push(`cache ${fmtTokens(step.cacheReadTokens)}`);
          if (asNumber(step.outputTokens, 0) > 0) metrics.push(`out ${fmtTokens(step.outputTokens)}`);
          if (metrics.length) card.appendChild(el("div", "replay-metrics", metrics.join(" · ")));
          stepsWrap.appendChild(card);
        });
        group.appendChild(stepsWrap);
        els.drawerReplayList.appendChild(group);
      });
    } else {
      els.drawerReplaySection.classList.add("is-hidden");
    }

    // Affected files
    const files = Array.isArray(detail.affectedFiles) ? detail.affectedFiles : [];
    els.drawerFilesCount.textContent = `${fmtInt(files.length)} files`;
    clear(els.drawerFilesTbody);
    if (files.length === 0) {
      const tr = document.createElement("tr");
      const td = el("td", "muted-text", "No file paths recorded.");
      td.colSpan = 2;
      tr.appendChild(td);
      els.drawerFilesTbody.appendChild(tr);
    } else {
      files.forEach((f) => {
        const tr = document.createElement("tr");
        tr.appendChild(el("td", "mono", f.file || "—"));
        tr.appendChild(el("td", "num", fmtInt(f.count)));
        els.drawerFilesTbody.appendChild(tr);
      });
    }

    // Occurrences
    els.drawerOccCount.textContent = `${fmtInt(occs.length)} shown of ${fmtInt(detail.totalOccurrences ?? occs.length)}`;
    clear(els.drawerOccurrencesList);
    if (occs.length === 0) {
      els.drawerOccurrencesList.appendChild(el("div", "muted-text", "No raw occurrences recorded."));
    } else {
      occs.forEach((o, idx) => {
        const card = el("div", "occ-card");
        const head = el("div", "occ-head");
        head.appendChild(el("strong", "", fmtTimeExact(o.timestampMs)));
        const rightMeta = [];
        if (asNumber(o.extraTurns, 0) > 0) rightMeta.push(`+${fmtInt(o.extraTurns)} turns`);
        if (asNumber(o.wastedTokens, 0) > 0) rightMeta.push(`${fmtTokens(o.wastedTokens)} wasted tok`);
        head.appendChild(el("span", "muted-text", rightMeta.join(" · ") || "—"));
        card.appendChild(head);

        const tags = el("div", "occ-tags");
        if (o.projectRoot) {
          const pChip = el("button", "project-chip", projectShortName(o.projectRoot, o.projectName));
          pChip.type = "button";
          pChip.title = `Filter by ${o.projectRoot}`;
          pChip.addEventListener("click", () => {
            closeDrawer();
            state.filters.project = o.projectRoot;
            loadProblems();
          });
          tags.appendChild(pChip);
        }
        if (o.filePath) tags.appendChild(el("span", "occ-tag", o.filePath));
        if (o.operation) tags.appendChild(el("span", "occ-tag", `op:${o.operation}`));
        if (o.surface) tags.appendChild(el("span", "occ-tag", `surface:${o.surface}`));
        if (o.agent) tags.appendChild(el("span", "occ-tag", `agent:${o.agent}`));
        if (o.aiceVersion) tags.appendChild(el("span", "occ-tag", `v${o.aiceVersion}`));
        card.appendChild(tags);

        if (o.message) {
          const details = document.createElement("details");
          details.className = "occ-details";
          if (idx === 0) details.open = true;
          details.appendChild(el("summary", "", "Raw message / payload"));
          details.appendChild(el("pre", "code-block", o.message));
          card.appendChild(details);
        }
        els.drawerOccurrencesList.appendChild(card);
      });
    }
  }

  async function fetchBriefMarkdown(id) {
    if (state.activeBriefMd && state.activeProblemId === id) return state.activeBriefMd;
    const text = await apiFetchText(`/api/problems/${encodeURIComponent(id)}/brief.md`);
    if (state.activeProblemId === id) state.activeBriefMd = text;
    return text;
  }

  async function copyTextSafe(text) {
    if (navigator.clipboard && window.isSecureContext) {
      await navigator.clipboard.writeText(text);
      return;
    }
    const ta = document.createElement("textarea");
    ta.value = text;
    ta.className = "sr-only";
    ta.setAttribute("readonly", "");
    document.body.appendChild(ta);
    ta.select();
    const ok = document.execCommand("copy");
    ta.remove();
    if (!ok) throw new Error("Clipboard copy unavailable");
  }

  async function handleCopyBrief() {
    if (!state.activeProblemId) return;
    els.btnCopyBrief.disabled = true;
    try {
      const md = await fetchBriefMarkdown(state.activeProblemId);
      await copyTextSafe(md);
      const prev = els.btnCopyBrief.textContent;
      els.btnCopyBrief.textContent = "Copied brief.md!";
      toast("AI Repair Brief copied to clipboard.", "success");
      window.setTimeout(() => {
        els.btnCopyBrief.textContent = prev;
      }, 1800);
    } catch (err) {
      toast(`Failed to copy brief: ${err.message || err}`, "error");
    } finally {
      els.btnCopyBrief.disabled = false;
    }
  }

  async function handlePreviewBrief() {
    if (!state.activeProblemId) return;
    const isHidden = els.briefPreviewWrap.classList.contains("is-hidden");
    if (!isHidden) {
      els.briefPreviewWrap.classList.add("is-hidden");
      return;
    }
    els.briefPreviewWrap.classList.remove("is-hidden");
    els.briefPreviewStatus.textContent = "Loading…";
    try {
      const md = await fetchBriefMarkdown(state.activeProblemId);
      els.briefPreviewText.textContent = md;
      els.briefPreviewStatus.textContent = `${fmtInt(md.length)} chars`;
    } catch (err) {
      els.briefPreviewText.textContent = `Failed to load brief.md: ${err.message || err}`;
      els.briefPreviewStatus.textContent = "Error";
    }
  }

  async function handleSaveTriage(ev) {
    ev.preventDefault();
    if (!state.activeProblemId) return;
    els.btnSaveTriage.disabled = true;
    els.triageFeedback.textContent = "Saving…";
    try {
      const payload = {
        status: els.triageStatus.value,
        resolutionNote: els.triageNote.value.trim(),
        fixedInVersion: els.triageVersion.value.trim(),
        fixedCommit: els.triageCommit.value.trim(),
      };
      await apiFetchJson(`/api/problems/${encodeURIComponent(state.activeProblemId)}`, {
        method: "PATCH",
        body: JSON.stringify(payload),
      });
      els.triageFeedback.textContent = "Saved";
      toast("Triage updated.", "success");
      state.activeBriefMd = null;
      state.statsLoaded = false;
      await loadProblems();
      await openProblemDrawer(state.activeProblemId);
    } catch (err) {
      els.triageFeedback.textContent = `Error: ${err.message || err}`;
      toast(`Failed to save triage: ${err.message || err}`, "error");
    } finally {
      els.btnSaveTriage.disabled = false;
    }
  }

  /* ---------------- Project Detail Modal ---------------- */

  function closeProjectModal() {
    els.projectModal.classList.add("is-hidden");
  }

  async function openProjectModal(root) {
    if (!root) return;
    els.projectModal.classList.remove("is-hidden");
    els.projectModalTitle.textContent = projectShortName(root);
    els.projectModalRoot.textContent = root;
    clear(els.projectModalBody);
    els.projectModalBody.appendChild(el("div", "muted-text", "Loading project detail…"));

    try {
      const data = await apiFetchJson(`/api/projects/detail?root=${encodeURIComponent(root)}`);
      renderProjectModal(root, data);
    } catch (err) {
      clear(els.projectModalBody);
      els.projectModalBody.appendChild(el("div", "banner banner-error", `Failed to load project detail: ${err.message || err}`));
    }
  }

  function renderProjectModal(root, data) {
    clear(els.projectModalBody);
    const ov = data.overview || {};
    const gain = data.gain || {};
    const routing = data.routing || {};
    const topCauses = Array.isArray(data.topCauses) ? data.topCauses : [];
    const problems = Array.isArray(data.problems) ? data.problems : [];

    els.projectModalTitle.textContent = projectShortName(root, ov.projectName || ov.name);

    const ovGrid = el("div", "kv-grid");
    ovGrid.appendChild(makeKvItem("Open Problems", fmtInt(ov.openProblems)));
    ovGrid.appendChild(makeKvItem("Regressed", fmtInt(ov.regressedProblems)));
    ovGrid.appendChild(makeKvItem("Solved", fmtInt(ov.solvedProblems)));
    ovGrid.appendChild(makeKvItem("Calls", fmtInt(gain.calls ?? ov.totalCalls ?? gain.ops ?? ov.ops)));
    ovGrid.appendChild(makeKvItem("Net Saved Tokens", fmtTokens(gain.netEndToEndTokens ?? ov.netSavedTokens ?? gain.savedCl100k ?? gain.netSaved)));
    ovGrid.appendChild(makeKvItem("Routing Fallbacks", fmtInt(routing.fallbackOps ?? ov.fallbackOps ?? routing.fallbacks)));
    els.projectModalBody.appendChild(ovGrid);

    // Top causes
    const causeSec = el("section", "drawer-section");
    causeSec.appendChild(el("h3", "", "Top Recurring Causes"));
    const causeList = el("div", "mini-list");
    if (topCauses.length === 0) {
      causeList.appendChild(el("div", "muted-text", "No recurring causes recorded for this project."));
    } else {
      topCauses.slice(0, 8).forEach((c) => {
        const label = c.category || c.cause || c.title || "unknown";
        const count = c.count ?? c.occurrences ?? 0;
        const row = el("div", "mini-row");
        row.appendChild(el("span", "mono", label));
        row.appendChild(el("strong", "", `${fmtInt(count)}×`));
        causeList.appendChild(row);
      });
    }
    causeSec.appendChild(causeList);
    els.projectModalBody.appendChild(causeSec);

    // Problems
    const probSec = el("section", "drawer-section");
    probSec.appendChild(el("h3", "", `Problems (${fmtInt(problems.length)})`));
    const probList = el("div", "mini-list");
    if (problems.length === 0) {
      probList.appendChild(el("div", "muted-text", "No problems recorded for this project."));
    } else {
      problems.slice(0, 20).forEach((p) => {
        const row = el("div", "mini-row is-clickable");
        const left = el("div", "title-line");
        left.appendChild(makeBadgeStatus(p));
        left.appendChild(el("span", "", p.title || p.category || p.id));
        row.appendChild(left);
        row.appendChild(el("span", "muted-text", `${fmtInt(p.occurrences)}×`));
        row.addEventListener("click", () => {
          closeProjectModal();
          openProblemDrawer(p.id);
        });
        probList.appendChild(row);
      });
    }
    probSec.appendChild(probList);
    els.projectModalBody.appendChild(probSec);
  }

  /* ---------------- Manual Problem Modal ---------------- */

  function openManualModal() {
    els.manualError.classList.add("is-hidden");
    els.manualError.textContent = "";
    if (!els.manualProject.value && state.filters.project) {
      els.manualProject.value = state.filters.project;
    }
    els.manualModal.classList.remove("is-hidden");
    els.manualTitle.focus();
  }

  function closeManualModal() {
    els.manualModal.classList.add("is-hidden");
  }

  async function handleManualSubmit(ev) {
    ev.preventDefault();
    const title = els.manualTitle.value.trim();
    if (!title) {
      els.manualError.textContent = "Please provide a problem title.";
      els.manualError.classList.remove("is-hidden");
      return;
    }
    els.manualError.classList.add("is-hidden");
    els.manualSubmit.disabled = true;
    try {
      const created = await apiFetchJson("/api/problems", {
        method: "POST",
        body: JSON.stringify({
          title,
          projectRoot: els.manualProject.value.trim(),
          category: els.manualCategory.value.trim() || "manual",
          filePath: els.manualFile.value.trim(),
          operation: els.manualOperation.value,
          surface: els.manualSurface.value,
          description: els.manualDescription.value.trim(),
        }),
      });
      els.manualForm.reset();
      closeManualModal();
      toast("Manual problem logged.", "success");
      state.statsLoaded = false;
      await loadProblems();
      const newId = created && created.summary && created.summary.id;
      if (newId) await openProblemDrawer(newId);
    } catch (err) {
      els.manualError.textContent = `Failed to create problem: ${err.message || err}`;
      els.manualError.classList.remove("is-hidden");
    } finally {
      els.manualSubmit.disabled = false;
    }
  }

  /* ---------------- Telemetry & Gain Tab ---------------- */

  async function loadStats() {
    els.statsLoading.classList.remove("is-hidden");
    els.statsContent.classList.add("is-hidden");
    const hideEph = state.statsIncludeEphemeral ? "0" : "1";
    els.statsScopeNote.textContent = state.statsIncludeEphemeral
      ? "Including temp/ephemeral & worktree directories"
      : "Hiding temp/ephemeral & worktree directories (matches Problems tab)";
    try {
      const data = await apiFetchJson(`/api/stats?hide_ephemeral=${hideEph}`);
      showGlobalError("");
      state.statsLoaded = true;
      renderStats(data);
      els.statsContent.classList.remove("is-hidden");
    } catch (err) {
      showGlobalError(`Failed to load telemetry stats: ${err.message || err}`);
    } finally {
      els.statsLoading.classList.add("is-hidden");
    }
  }

  function renderKvObject(container, obj, fallbackMsg) {
    clear(container);
    if (!obj || typeof obj !== "object") {
      container.appendChild(el("div", "muted-text", fallbackMsg));
      return;
    }
    const entries = Object.entries(obj).filter(([, v]) => v === null || ["string", "number", "boolean"].includes(typeof v));
    if (entries.length === 0) {
      container.appendChild(el("div", "muted-text", fallbackMsg));
      return;
    }
    entries.forEach(([k, v]) => {
      const prettyKey = k.replace(/([A-Z])/g, " $1").replace(/_/g, " ").trim();
      const prettyVal = typeof v === "number" ? (k.toLowerCase().includes("pct") || k.toLowerCase().includes("rate") ? fmtPct(v) : fmtInt(v)) : String(v);
      container.appendChild(makeKvItem(prettyKey, prettyVal));
    });
  }

  function renderStats(data) {
    const gain = data.globalGain || {};
    const routing = data.routing || {};
    const pCounts = data.problemCounts || {};
    const topCats = Array.isArray(data.topCategories) ? data.topCategories : [];
    const anomalies = Array.isArray(data.anomalies) ? data.anomalies : [];
    const projects = Array.isArray(data.projects) ? data.projects : [];

    // KPI strip
    clear(els.statsKpiStrip);
    const totalOps = asNumber(gain.totalOperations ?? gain.totalOps ?? gain.ops, 0);
    const netSaved = asNumber(gain.netEndToEndSavedCl100k ?? gain.netSavedTokens ?? gain.savedCl100k ?? gain.netSaved, 0);
    const errRate = gain.spliceErrorRatePct ?? gain.errorRatePct ?? gain.errorRate;
    const fbRate = routing.fallbackPct ?? routing.fallbackRatePct ?? routing.fallbackRate;
    const routingTotal = asNumber(routing.directOps, 0) + asNumber(routing.hookRoutedOps, 0) + asNumber(routing.hookBlockedOps, 0) + asNumber(routing.fallbackOps, 0);
    const verdictStr = gain.endToEndVerdict ? String(gain.endToEndVerdict) : "";
    const isConsuming = verdictStr.toUpperCase().includes("CONSUM");
    const errRateNum = asNumber(errRate, 0);
    const cwNetNum = asNumber(gain.costWeightedNetDeltaCl100k, 1);
    let savedSub = `Wire: ${fmtTokens(gain.savedCl100k ?? netSaved)}`;
    if (isConsuming && netSaved > 0 && errRateNum > 5.0) {
      savedSub = `Verdict: TOKEN-CONSUMING (splice error rate ${fmtPct(errRateNum)} > 5.0%)`;
    } else if (isConsuming && netSaved > 0 && cwNetNum <= 0) {
      savedSub = `Verdict: TOKEN-CONSUMING (cost-weighted net ${fmtTokens(cwNetNum)})`;
    } else if (verdictStr) {
      savedSub = `Verdict: ${verdictStr} · ${savedSub}`;
    }

    const kpis = [
      { label: "Net End-to-End Saved", val: fmtTokens(netSaved), sub: savedSub, cls: (netSaved < 0) ? "kpi-regressed" : isConsuming ? "kpi-open" : "kpi-solved" },
      { label: "Total Operations", val: fmtInt(totalOps), sub: `${fmtInt(pCounts.open ?? 0)} open · ${fmtInt(pCounts.regressed ?? 0)} regressed`, cls: "" },
      { label: "Splice Error Rate", val: errRate !== undefined ? fmtPct(errRate) : "—", sub: `${fmtInt(pCounts.errors ?? 0)} error clusters`, cls: "kpi-open" },
      { label: "Hook Fallback Rate", val: fbRate !== undefined ? fmtPct(fbRate) : fmtInt(routing.fallbackOps ?? routing.fallbacks ?? 0), sub: `${fmtInt(routing.fallbackOps ?? 0)} fallbacks / ${fmtInt(routingTotal)} routed`, cls: "kpi-repeating" },
    ];
    kpis.forEach((k) => {
      const card = el("div", `kpi-card is-static ${k.cls}`);
      card.appendChild(el("span", "kpi-label", k.label));
      card.appendChild(el("span", "kpi-value", k.val));
      card.appendChild(el("span", "kpi-sub", k.sub));
      els.statsKpiStrip.appendChild(card);
    });

    els.statsGainMeta.textContent = gain.window || "";
    clear(els.statsGainBody);
    const curatedGain = [
      ["Total Operations", fmtInt(gain.totalOperations)],
      ["Read / Write Ops", `${fmtInt(gain.readOperations)} / ${fmtInt(gain.writeOperations)}`],
      ["Repeat Read Calls", fmtInt(gain.repeatReadCalls)],
      ["Overhead Calls", fmtInt(gain.overheadOperations ?? gain.overheadCalls)],
      ["Native Cl100k", fmtTokens(gain.nativeCl100k)],
      ["AICE Cl100k", fmtTokens(gain.aiceCl100k)],
      ["Wire Saved Cl100k", `${fmtTokens(gain.savedCl100k)} (${fmtPct(gain.cl100kSavingsPct)})`],
      ["Systemic Tax (Cl100k)", fmtTokens(gain.totalSystemicTaxCl100k)],
      ["Net End-to-End Saved", fmtTokens(gain.netEndToEndSavedCl100k)],
      ["End-to-End Verdict", gain.endToEndVerdict || "—"],
      ["Turn Efficiency", gain.turnEfficiencyVerdict || "—"],
      ["Est. Turns Saved", fmtInt(gain.estimatedTurnsSaved)],
    ];
    curatedGain.forEach(([k, v]) => els.statsGainBody.appendChild(makeKvItem(k, v)));

    const oldRaw = els.statsGainBody.parentElement && els.statsGainBody.parentElement.querySelector(".raw-details");
    if (oldRaw) oldRaw.remove();
    if (els.statsGainBody.parentElement) {
      const details = document.createElement("details");
      details.className = "raw-details";
      details.appendChild(el("summary", "", "Show all raw gain metrics"));
      const rawGrid = el("div", "kv-grid");
      renderKvObject(rawGrid, gain, "No global gain metrics available.");
      details.appendChild(rawGrid);
      els.statsGainBody.parentElement.appendChild(details);
    }

    els.statsRoutingMeta.textContent = "";
    renderKvObject(els.statsRoutingBody, routing, "No routing fallback metrics available.");
    if (routing.fallbackReasons && typeof routing.fallbackReasons === "object") {
      Object.entries(routing.fallbackReasons).forEach(([reason, count]) => {
        els.statsRoutingBody.appendChild(makeKvItem(`Fallback: ${reason}`, fmtInt(count), true));
      });
    }

    // Categories
    clear(els.statsCategoriesBody);
    if (topCats.length === 0) {
      els.statsCategoriesBody.appendChild(el("div", "muted-text", "No recurring categories recorded."));
    } else {
      const maxCat = Math.max(1, ...topCats.map((c) => asNumber(c.count ?? c.occurrences, 0)));
      topCats.slice(0, 10).forEach((c) => {
        const name = c.category || c.name || "unknown";
        const count = asNumber(c.count ?? c.occurrences, 0);
        const btn = el("button", "bar-item");
        btn.type = "button";
        const top = el("div", "bar-item-top");
        top.appendChild(el("span", "mono", name));
        top.appendChild(el("strong", "", `${fmtInt(count)}×`));
        btn.appendChild(top);
        const track = el("div", "bar-track");
        const fill = el("div", "bar-fill");
        fill.dataset.level = barLevel(count, maxCat);
        track.appendChild(fill);
        btn.appendChild(track);
        btn.addEventListener("click", () => {
          state.filters.tab = "problems";
          state.filters.q = name;
          loadProblems();
        });
        els.statsCategoriesBody.appendChild(btn);
      });
    }

    // Anomalies
    els.statsAnomaliesMeta.textContent = `${fmtInt(anomalies.length)} queued`;
    clear(els.statsAnomaliesBody);
    if (anomalies.length === 0) {
      els.statsAnomaliesBody.appendChild(el("div", "muted-text", "No unclassified session anomalies detected."));
    } else {
      anomalies.slice(0, 12).forEach((a) => {
        const item = el("div", "anomaly-item");
        const title = typeof a === "string"
          ? a
          : (a.title || a.summary || a.reason || (a.sessionId ? `Session ${String(a.sessionId).slice(0, 12)}` : "Session anomaly"));
        item.appendChild(el("div", "anomaly-title", title));
        if (a && typeof a === "object") {
          const parts = [];
          if (a.projectName || a.projectRoot) parts.push(projectShortName(a.projectRoot, a.projectName));
          if (a.turns !== undefined) parts.push(`${fmtInt(a.turns)} turns`);
          if (a.filesTouched !== undefined) parts.push(`${fmtInt(a.filesTouched)} files`);
          if (a.readCalls !== undefined) parts.push(`${fmtInt(a.readCalls)} reads`);
          if (a.maxConsecutiveReadStreak !== undefined && a.maxConsecutiveReadStreak > 0) {
            parts.push(`max streak ${fmtInt(a.maxConsecutiveReadStreak)}`);
          }
          if (a.extraReadTurns !== undefined && a.extraReadTurns > 0) {
            parts.push(`+${fmtInt(a.extraReadTurns)} extra read turns`);
          }
          if (parts.length) item.appendChild(el("div", "anomaly-meta", parts.join(" · ")));
        }
        els.statsAnomaliesBody.appendChild(item);
      });
    }

    // Per-project table (capped initially to top 25 to avoid giant 500+ row DOMs)
    const PROJECT_CAP = 25;
    let showAllProjects = false;
    function renderStatsProjectsRows() {
      clear(els.statsProjectsTbody);
      if (projects.length === 0) {
        els.statsProjectsMeta.textContent = "No projects recorded.";
        els.btnStatsShowAllProjects.classList.add("is-hidden");
        const tr = document.createElement("tr");
        const td = el("td", "muted-text", "No projects recorded.");
        td.colSpan = 7;
        tr.appendChild(td);
        els.statsProjectsTbody.appendChild(tr);
        return;
      }
      const slice = showAllProjects ? projects : projects.slice(0, PROJECT_CAP);
      els.statsProjectsMeta.textContent = `Showing ${fmtInt(slice.length)} of ${fmtInt(projects.length)} projects · Click any row to filter Problems`;
      if (projects.length > PROJECT_CAP) {
        els.btnStatsShowAllProjects.classList.remove("is-hidden");
        els.btnStatsShowAllProjects.textContent = showAllProjects
          ? `Show top ${PROJECT_CAP}`
          : `Show all ${fmtInt(projects.length)} projects`;
      } else {
        els.btnStatsShowAllProjects.classList.add("is-hidden");
      }
      slice.forEach((p) => {
        const root = p.projectRoot || p.root || "";
        const tr = document.createElement("tr");
        tr.className = "is-clickable";
        tr.title = `Jump to problems for ${root}`;
        const nameTd = document.createElement("td");
        nameTd.appendChild(el("div", "", projectShortName(root, p.projectName || p.name)));
        nameTd.appendChild(el("div", "muted-text mono", root));
        tr.appendChild(nameTd);
        tr.appendChild(el("td", "num", fmtInt(p.openProblems)));
        tr.appendChild(el("td", "num", fmtInt(p.regressedProblems)));
        tr.appendChild(el("td", "num", fmtInt(p.solvedProblems)));
        tr.appendChild(el("td", "num", fmtInt(p.totalCalls ?? p.totalOps ?? p.ops)));
        tr.appendChild(el("td", "num", fmtInt(p.totalOccurrences ?? p.errorCount ?? p.errors)));
        tr.appendChild(el("td", "num", fmtTokens(p.netSavedTokens ?? p.netSaved)));
        tr.addEventListener("click", () => {
          state.filters.tab = "problems";
          state.filters.project = root;
          loadProblems();
        });
        els.statsProjectsTbody.appendChild(tr);
      });
    }
    els.btnStatsShowAllProjects.onclick = () => {
      showAllProjects = !showAllProjects;
      renderStatsProjectsRows();
    };
    renderStatsProjectsRows();
  }

  /* ---------------- Filter Actions & Events ---------------- */

  function resetFilters() {
    const tab = state.filters.tab;
    state.filters = { ...DEFAULT_FILTERS, tab };
    loadProblems();
  }

  function switchTab(tab) {
    state.filters.tab = tab === "stats" ? "stats" : "problems";
    syncUrlFromFilters();
    applyFiltersToControls();
    if (state.filters.tab === "stats" && !state.statsLoaded) {
      loadStats();
    }
  }

  function bindEvents() {
    els.tabProblems.addEventListener("click", () => switchTab("problems"));
    els.tabStats.addEventListener("click", () => switchTab("stats"));
    els.toggleStatsIncludeEphemeral.addEventListener("change", () => {
      state.statsIncludeEphemeral = els.toggleStatsIncludeEphemeral.checked;
      loadStats();
    });

    els.btnRefresh.addEventListener("click", () => {
      loadHealth();
      if (state.filters.tab === "stats") {
        loadStats();
      } else {
        state.statsLoaded = false;
        loadProblems();
      }
    });
    els.btnRetry.addEventListener("click", () => {
      loadHealth();
      if (state.filters.tab === "stats") loadStats();
      else loadProblems();
    });

    els.btnLogProblem.addEventListener("click", openManualModal);
    els.manualModalClose.addEventListener("click", closeManualModal);
    els.manualCancel.addEventListener("click", closeManualModal);
    els.manualForm.addEventListener("submit", handleManualSubmit);
    els.manualModal.addEventListener("click", (ev) => {
      if (ev.target === els.manualModal) closeManualModal();
    });

    els.projectModalClose.addEventListener("click", closeProjectModal);
    els.projectModal.addEventListener("click", (ev) => {
      if (ev.target === els.projectModal) closeProjectModal();
    });
    els.btnInspectProject.addEventListener("click", () => {
      if (state.filters.project) openProjectModal(state.filters.project);
    });

    // KPI shortcuts
    els.kpiOpen.addEventListener("click", () => {
      state.filters.status = "open";
      state.filters.regressed = false;
      state.filters.repeating = false;
      loadProblems();
    });
    els.kpiRegressed.addEventListener("click", () => {
      state.filters.status = "all";
      state.filters.regressed = !state.filters.regressed;
      loadProblems();
    });
    els.kpiRepeating.addEventListener("click", () => {
      state.filters.repeating = !state.filters.repeating;
      loadProblems();
    });
    els.kpiSolved.addEventListener("click", () => {
      state.filters.status = state.filters.status === "solved" ? "all" : "solved";
      state.filters.regressed = false;
      loadProblems();
    });

    // Filters
    els.filterProject.addEventListener("change", () => {
      state.filters.project = els.filterProject.value;
      loadProblems();
    });
    document.querySelectorAll("[data-status]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.filters.status = btn.dataset.status;
        loadProblems();
      });
    });
    document.querySelectorAll("[data-kind]").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.filters.kind = btn.dataset.kind;
        loadProblems();
      });
    });
    els.filterSurface.addEventListener("change", () => {
      state.filters.surface = els.filterSurface.value;
      loadProblems();
    });
    els.filterOperation.addEventListener("change", () => {
      state.filters.operation = els.filterOperation.value;
      loadProblems();
    });
    els.filterAgent.addEventListener("change", () => {
      state.filters.agent = els.filterAgent.value;
      loadProblems();
    });
    els.filterWindow.addEventListener("change", () => {
      state.filters.window = els.filterWindow.value;
      loadProblems();
    });
    els.filterSort.addEventListener("change", () => {
      state.filters.sort = els.filterSort.value;
      loadProblems();
    });
    els.toggleRegressed.addEventListener("change", () => {
      state.filters.regressed = els.toggleRegressed.checked;
      loadProblems();
    });
    els.toggleRepeating.addEventListener("change", () => {
      state.filters.repeating = els.toggleRepeating.checked;
      loadProblems();
    });
    els.toggleHideEphemeral.addEventListener("change", () => {
      state.filters.hide_ephemeral = els.toggleHideEphemeral.checked;
      loadProblems();
    });
    els.filterQ.addEventListener("input", () => {
      state.filters.q = els.filterQ.value;
      window.clearTimeout(state.searchDebounce);
      state.searchDebounce = window.setTimeout(() => {
        loadProblems();
      }, 180);
    });
    els.btnResetFilters.addEventListener("click", resetFilters);

    // Drawer
    els.drawerClose.addEventListener("click", closeDrawer);
    els.drawerBackdrop.addEventListener("click", closeDrawer);
    els.btnCopyBrief.addEventListener("click", handleCopyBrief);
    els.btnPreviewBrief.addEventListener("click", handlePreviewBrief);
    els.btnDrawerQuickToggle.addEventListener("click", () => {
      if (!state.activeProblemSummary) return;
      const solved = normStatus(state.activeProblemSummary.status) === "solved";
      quickToggleStatus(state.activeProblemSummary, solved ? "open" : "solved", els.btnDrawerQuickToggle);
    });
    els.triageForm.addEventListener("submit", handleSaveTriage);

    // Keyboard shortcuts
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape") {
        if (!els.manualModal.classList.contains("is-hidden")) closeManualModal();
        else if (!els.projectModal.classList.contains("is-hidden")) closeProjectModal();
        else if (isDrawerOpen()) closeDrawer();
        return;
      }
      if (ev.key === "/" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        const tag = (document.activeElement && document.activeElement.tagName || "").toLowerCase();
        if (tag !== "input" && tag !== "textarea" && tag !== "select") {
          ev.preventDefault();
          if (state.filters.tab !== "problems") switchTab("problems");
          els.filterQ.focus();
        }
      }
    });
  }

  function init() {
    readFiltersFromUrl();
    bindEvents();
    applyFiltersToControls();
    loadHealth();
    loadProblems();
    if (state.filters.tab === "stats") {
      loadStats();
    }
  }

  init();
})();
