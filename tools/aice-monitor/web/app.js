"use strict";

(() => {
  const DETAIL_PAGE_SIZE = 50;

  const DETECTOR_CATALOG = Object.freeze({
    cli_output_spill: Object.freeze({
      label: "CLI Output Spill",
      tone: "tone-danger",
      description: "CLI aice output exceeded the inline spill cap and spilled to output.txt, triggering re-read cascades.",
    }),
    client_mcp_error: Object.freeze({
      label: "Client MCP Error",
      tone: "tone-danger",
      description: "Client-side MCP failure (disabled tool, server error, or schema rejection) never logged in errors.jsonl.",
    }),
    hook_denial_storm: Object.freeze({
      label: "Hook Denial Storm",
      tone: "tone-danger",
      description: "Repeated pre-tool hook denials blocked native file operations within a session.",
    }),
    hook_forced_help_turn: Object.freeze({
      label: "Hook-Forced Help Turn",
      tone: "tone-warn",
      description: "Hook denial forced wasted turns running which aice, aice --help, or invalid CLI flags.",
    }),
    swarm_no_mcp_cli_fallback: Object.freeze({
      label: "Swarm No-MCP CLI Fallback",
      tone: "tone-purple",
      description: "Swarm or subagent without MCP tools was forced onto CLI via pre-tool hook denials.",
    }),
    sliced_read_framing_bloat: Object.freeze({
      label: "Sliced Read Framing Bloat",
      tone: "tone-warn",
      description: "Ranged line-slice reads emitted more AICE tokens than raw slice bytes (a1 > rn).",
    }),
    cli_command_timeout_bg: Object.freeze({
      label: "CLI Command Timeout / BG",
      tone: "tone-danger",
      description: "An aice CLI command ran > 5s and was backgrounded into a slow async task.",
    }),
    disabled_project_turn1_trap: Object.freeze({
      label: "Disabled Project Turn-1 Trap",
      tone: "tone-cyan",
      description: "Turn-1 MCP calls were rejected because project opted out via aice.config.json (enabled: false).",
    }),
    config_and_rule_health: Object.freeze({
      label: "Config & Rule Health",
      tone: "tone-cyan",
      description: "Global rule conflict, project opt-out trap, DB size issue, or active pre-tool hook warning.",
    }),
    spill_recovery_turn: Object.freeze({
      label: "Spill Recovery Turn",
      tone: "tone-danger",
      description: "Oversized tool output spilled to disk and forced an extra turn reading output.txt.",
    }),
    mcp_output_spill: Object.freeze({
      label: "MCP Output Spill",
      tone: "tone-danger",
      description: "MCP tool response exceeded the inline byte cap and spilled to disk.",
    }),
    aice_to_native_reread: Object.freeze({
      label: "AICE → Native Re-Read",
      tone: "tone-warn",
      description: "Agent followed an AICE read with a redundant native read of the same file.",
    }),
    silent_token_bloat: Object.freeze({
      label: "Silent Token Bloat",
      tone: "tone-warn",
      description: "AICE output exceeded raw native baseline tokens without surfacing an explicit error.",
    }),
    hook_fallback_spike: Object.freeze({
      label: "Hook Fallback Spike",
      tone: "tone-purple",
      description: "Elevated actionable pre-tool hook fallbacks back to native tools.",
    }),
    duplicate_file_read: Object.freeze({
      label: "Duplicate File Read",
      tone: "tone-warn",
      description: "Agent re-read the exact same file slice in a later turn without an intervening edit.",
    }),
    uncached_input_spike: Object.freeze({
      label: "Uncached Input Spike",
      tone: "tone-danger",
      description: "Prompt cache retention dropped below 75% within 3 minutes after an AICE turn.",
    }),
    post_splice_reread_or_resplice: Object.freeze({
      label: "Post-Splice Re-Read / Re-Splice",
      tone: "tone-warn",
      description: "Agent immediately re-read or re-spliced the same code file after a splice without running verify/tests.",
    }),
    chunked_full_file_split: Object.freeze({
      label: "Chunked Full-File Split",
      tone: "tone-warn",
      description: "File was read across multiple sequential chunked calls instead of one targeted read.",
    }),
    consecutive_read_streak: Object.freeze({
      label: "Consecutive Read Streak",
      tone: "tone-purple",
      description: "Session spent 5 or more consecutive turns reading via AICE without editing or running tools.",
    }),
    truncation_pagination_chain: Object.freeze({
      label: "Truncation Pagination Chain",
      tone: "tone-warn",
      description: "Truncated inline response forced follow-up pagination turns on the same file.",
    }),
    post_read_outline: Object.freeze({
      label: "Post-Read Outline",
      tone: "tone-cyan",
      description: "Agent requested an outline after already reading the file in the same session.",
    }),
    hallucinated_cli_flag: Object.freeze({
      label: "Hallucinated CLI Flag",
      tone: "tone-warn",
      description: "Agent invoked aice CLI with an unsupported or hallucinated flag.",
    }),
  });

  const DEFAULT_FILTERS = Object.freeze({
    tab: "problems",
    project: "",
    status: "all",
    kind: "all",
    category: "",
    regressed: false,
    repeating: false,
    surface: "",
    operation: "",
    agent: "",
    version: "",
    window: "all",
    q: "",
    hide_ephemeral: true,
    sort: "open_first",
  });

  const state = {
    filters: { ...DEFAULT_FILTERS },
    serverVersion: "",
    availableVersions: [],
    bulkTargetVersion: "",
    bulkEligibleCount: 0,
    bulkSkippedActiveCount: 0,
    bulkSkippedSharedCount: 0,
    bulkTargetRolloutMs: null,
    lastProblemsData: null,
    problemsDirty: false,
    statsLoaded: false,
    healthBannerCollapsed: false,
    activeProblemId: null,
    activeProblemSummary: null,
    activeBriefMd: null,
    activeOccurrences: [],
    activeTotalOccurrences: 0,
    activeOccOffset: 0,
    activeOccPageStart: 0,
    activeOccLimit: DETAIL_PAGE_SIZE,
    activeOccSort: "newest",
    activeOccQuery: "",
    activeOccSearchDebounce: null,
    activeOccLoadingMore: false,
    activeDetailIgnoreFilters: false,
    activeAffectedFiles: [],
    activeTotalAffectedFiles: 0,
    activeShowAllFiles: false,
    lastCounts: null,
    problemsReqSeq: 0,
    detailReqSeq: 0,
    statsReqSeq: 0,
    searchDebounce: null,
    knownProjects: [],
  };

  const $ = (id) => document.getElementById(id);

  const els = {
    tabProblems: $("tab-problems"),
    tabLogs: $("tab-logs"),
    tabStats: $("tab-stats"),
    tabOpenCount: $("tab-open-count"),
    tabRegressedCount: $("tab-regressed-count"),
    tabLogsCount: $("tab-logs-count"),
    panelProblems: $("panel-problems"),
    panelLogs: $("panel-logs"),
    panelStats: $("panel-stats"),
    problemsGroupingBanner: $("problems-grouping-banner"),

    healthPill: $("health-pill"),
    healthLabel: $("health-label"),
    btnRefresh: $("btn-refresh"),
    btnLogProblem: $("btn-log-problem"),
    globalError: $("global-error"),
    globalErrorText: $("global-error-text"),
    btnRetry: $("btn-retry"),
    systemHealthBanner: $("system-health-banner"),
    systemHealthTitle: $("system-health-title"),
    systemHealthMeta: $("system-health-meta"),
    btnToggleHealthBanner: $("btn-toggle-health-banner"),
    systemHealthList: $("system-health-list"),
    historyCoverageBanner: $("history-coverage-banner"),
    statsHistoryBanner: $("stats-history-banner"),

    kpiOpen: $("kpi-open"),
    kpiOpenValue: $("kpi-open-value"),
    kpiOpenSub: $("kpi-open-sub"),
    kpiRegressed: $("kpi-regressed"),
    kpiRegressedValue: $("kpi-regressed-value"),
    kpiRegressedSub: $("kpi-regressed-sub"),
    kpiRepeating: $("kpi-repeating"),
    kpiRepeatingValue: $("kpi-repeating-value"),
    kpiSolved: $("kpi-solved"),
    kpiSolvedValue: $("kpi-solved-value"),
    kpiSolvedSub: $("kpi-solved-sub"),

    filterProject: $("filter-project"),
    btnInspectProject: $("btn-inspect-project"),
    filterQ: $("filter-q"),
    filterCategory: $("filter-category"),
    filterSurface: $("filter-surface"),
    filterOperation: $("filter-operation"),
    filterAgent: $("filter-agent"),
    filterVersion: $("filter-version"),
    filterWindow: $("filter-window"),
    filterSort: $("filter-sort"),
    toggleRegressed: $("toggle-regressed"),
    toggleRepeating: $("toggle-repeating"),
    toggleHideEphemeral: $("toggle-hide-ephemeral"),
    toggleHideEphemeralLabel: $("toggle-hide-ephemeral-label"),
    resultsSummary: $("results-summary"),
    problemsOccPill: $("problems-occ-pill"),
    btnBulkSolve: $("btn-bulk-solve"),
    btnResetFilters: $("btn-reset-filters"),
    problemsList: $("problems-list"),

    statsLoading: $("stats-loading"),
    statsContent: $("stats-content"),
    statsFilterProject: $("stats-filter-project"),
    statsFilterVersion: $("stats-filter-version"),
    statsFilterWindow: $("stats-filter-window"),
    statsToggleHideEphemeral: $("stats-toggle-hide-ephemeral"),
    statsToggleHideEphemeralLabel: $("stats-toggle-hide-ephemeral-label"),
    statsScopeNote: $("stats-scope-note"),
    statsLegacyMixBanner: $("stats-legacy-mix-banner"),
    statsKpiStrip: $("stats-kpi-strip"),
    statsGainCard: $("stats-gain-card"),
    statsGainVerdict: $("stats-gain-verdict"),
    statsGainMeta: $("stats-gain-meta"),
    statsGainReconcile: $("stats-gain-reconcile"),
    statsGainBody: $("stats-gain-body"),
    statsHonestCard: $("stats-honest-card"),
    statsHonestVerdict: $("stats-honest-verdict"),
    statsHonestMeta: $("stats-honest-meta"),
    statsHonestCallout: $("stats-honest-callout"),
    statsHonestBarWrap: $("stats-honest-bar-wrap"),
    statsHonestWinLabel: $("stats-honest-win-label"),
    statsHonestNeutralLabel: $("stats-honest-neutral-label"),
    statsHonestLossLabel: $("stats-honest-loss-label"),
    statsHonestNeutralBar: $("stats-honest-neutral-bar"),
    statsHonestLossBar: $("stats-honest-loss-bar"),
    statsHonestBody: $("stats-honest-body"),
    statsByCommandMeta: $("stats-by-command-meta"),
    statsByCommandTbody: $("stats-by-command-tbody"),
    statsRoutingMeta: $("stats-routing-meta"),
    statsRoutingBody: $("stats-routing-body"),
    statsRoutingReasons: $("stats-routing-reasons"),
    statsCategoriesMeta: $("stats-categories-meta"),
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
    drawerEmptyScopeBanner: $("drawer-empty-scope-banner"),
    btnCopyBrief: $("btn-copy-brief"),
    btnPreviewBrief: $("btn-preview-brief"),
    btnDrawerViewLogs: $("btn-drawer-view-logs"),
    btnDrawerQuickToggle: $("btn-drawer-quick-toggle"),
    briefPreviewWrap: $("brief-preview-wrap"),
    briefPreviewStatus: $("brief-preview-status"),
    briefPreviewText: $("brief-preview-text"),
    drawerDetectorCallout: $("drawer-detector-callout"),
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
    btnDrawerToggleFiles: $("btn-drawer-toggle-files"),
    drawerFilesTbody: $("drawer-files-tbody"),
    drawerOccCount: $("drawer-occ-count"),
    drawerOccSearch: $("drawer-occ-search"),
    drawerOccSort: $("drawer-occ-sort"),
    drawerOccLimit: $("drawer-occ-limit"),
    drawerOccurrencesList: $("drawer-occurrences-list"),
    drawerOccFooter: $("drawer-occ-footer"),
    btnDrawerOccPrev: $("btn-drawer-occ-prev"),
    drawerOccPageInfo: $("drawer-occ-page-info"),
    btnDrawerOccNext: $("btn-drawer-occ-next"),
    btnLoadMoreOcc: $("btn-load-more-occ"),
    drawerOccFooterMeta: $("drawer-occ-footer-meta"),

    projectModal: $("project-modal"),
    projectModalTitle: $("project-modal-title"),
    projectModalRoot: $("project-modal-root"),
    projectModalScope: $("project-modal-scope"),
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

    bulkSolveModal: $("bulk-solve-modal"),
    bulkSolveClose: $("bulk-solve-close"),
    bulkSolveCancel: $("bulk-solve-cancel"),
    bulkSolveForm: $("bulk-solve-form"),
    bulkSolveError: $("bulk-solve-error"),
    bulkSolveSummary: $("bulk-solve-summary"),
    bulkSolveVersion: $("bulk-solve-version"),
    bulkSolveHideEphemeral: $("bulk-solve-hide-ephemeral"),
    bulkSolveNote: $("bulk-solve-note"),
    bulkSolveConfirm: $("bulk-solve-confirm"),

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

  function fmtSignedTokens(val) {
    const n = asNumber(val, NaN);
    if (!Number.isFinite(n)) return "—";
    const prefix = n > 0 ? "+" : "";
    return `${prefix}${fmtTokens(n)}`;
  }

  function fmtDateUtc(raw) {
    const ms = parseTimestampMs(raw);
    if (!ms) return "—";
    return new Date(ms).toISOString().slice(0, 10);
  }

  function detectorMeta(category) {
    if (!category) return null;
    const key = String(category).trim().toLowerCase();
    return DETECTOR_CATALOG[key] || null;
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

  function compareSemver(a, b) {
    const parse = (raw) => {
      const cleaned = String(raw || "").trim().replace(/^v/i, "").split("-")[0];
      const parts = cleaned.split(".");
      if (parts.length < 2 || parts.length > 3) return null;
      const nums = parts.map((x) => Number(x));
      if (nums.some((n) => !Number.isInteger(n) || n < 0)) return null;
      return [nums[0] || 0, nums[1] || 0, nums[2] || 0];
    };
    const pa = parse(a);
    const pb = parse(b);
    if (!pa || !pb) return null;
    for (let i = 0; i < 3; i += 1) {
      if (pa[i] !== pb[i]) return pa[i] < pb[i] ? -1 : 1;
    }
    return 0;
  }

  function formatVersionScope(version) {
    const v = String(version || "").trim();
    if (!v) return "All versions";
    if (v.toLowerCase() === "unversioned") return "Unversioned / legacy";
    if (/^[<>]=?/.test(v) || /^v/i.test(v)) return v;
    return `v${v}`;
  }

  function formatWindowScope(win) {
    if (win === "24h") return "Last 24h";
    if (win === "7d") return "Last 7d";
    if (win === "30d") return "Last 30d";
    return "All time";
  }

  function formatWindowShort(win) {
    if (win === "24h") return "24h";
    if (win === "7d") return "7d";
    if (win === "30d") return "30d";
    return "All";
  }

  function statsScopeLabel() {
    const proj = state.filters.project ? projectShortName(state.filters.project) : "All projects";
    const ver = formatVersionScope(state.filters.version);
    const win = formatWindowScope(state.filters.window);
    const eph = state.filters.hide_ephemeral ? "real repos only" : "incl. temp/worktree";
    return `${proj} · ${ver} · ${win} · ${eph}`;
  }

  function activeScopeSummary() {
    const parts = [];
    if (state.filters.project) parts.push(`project ${projectShortName(state.filters.project)}`);
    if (state.filters.version) parts.push(formatVersionScope(state.filters.version));
    if (state.filters.window && state.filters.window !== "all") parts.push(formatWindowScope(state.filters.window));
    if (state.filters.surface) parts.push(`surface:${state.filters.surface}`);
    if (state.filters.operation) parts.push(`op:${state.filters.operation}`);
    if (state.filters.agent) parts.push(`agent:${state.filters.agent}`);
    parts.push(state.filters.hide_ephemeral ? "hiding temp/ephemeral" : "incl. temp/ephemeral");
    return parts.join(" · ");
  }

  function logBarLevel(value, max) {
    if (!max || max <= 0 || value <= 0) return "0";
    if (max <= 1) return "10";
    const ratio = Math.max(0.08, Math.min(1, Math.log1p(value) / Math.log1p(max)));
    return String(Math.max(1, Math.min(10, Math.round(ratio * 10))));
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

  function makeKvItem(key, value, mono = false, statusClass = "") {
    const box = el("div", `kv-item${statusClass ? " " + statusClass : ""}`);
    box.appendChild(el("div", "kv-key", key));
    const valText = value === undefined || value === null || value === "" ? "—" : String(value);
    box.appendChild(el("div", `kv-val${mono ? " mono" : ""}`, valText));
    return box;
  }

  function pctLevel(pct) {
    const n = asNumber(pct, 0);
    if (n <= 0) return "0";
    if (n < 6) return "1";
    return String(Math.max(2, Math.min(11, Math.round(n / 10) + 1)));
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
    const tabParam = params.get("tab");
    if (tabParam === "stats" || tabParam === "logs") f.tab = tabParam;
    if (params.has("project")) f.project = params.get("project") || "";
    const status = params.get("status");
    if (status === "open" || status === "solved" || status === "all") f.status = status;
    const kind = params.get("kind");
    if (kind === "error" || kind === "silent_pattern" || kind === "manual" || kind === "all") f.kind = kind;
    if (params.has("category")) {
      const rawCat = (params.get("category") || "").trim();
      f.category = rawCat.toLowerCase() === "all" ? "" : rawCat;
    }
    if (params.get("regressed") === "1" || params.get("regressed") === "true") f.regressed = true;
    if (params.get("repeating") === "1" || params.get("repeating") === "true") f.repeating = true;
    if (params.has("surface")) f.surface = params.get("surface") || "";
    if (params.has("operation")) f.operation = params.get("operation") || "";
    if (params.has("agent")) f.agent = params.get("agent") || "";
    if (params.has("version")) {
      const rawVer = (params.get("version") || "").trim();
      f.version = rawVer.toLowerCase() === "all" ? "" : rawVer;
    }
    const win = params.get("window");
    if (win === "24h" || win === "7d" || win === "30d" || win === "all") f.window = win;
    if (params.has("q")) f.q = params.get("q") || "";
    const hideEph = params.get("hide_ephemeral");
    if (hideEph === "0" || hideEph === "false") f.hide_ephemeral = false;
    else if (hideEph === "1" || hideEph === "true") f.hide_ephemeral = true;
    const sort = params.get("sort");
    if (sort === "open_first" || sort === "recurrence" || sort === "wasted" || sort === "recent") f.sort = sort;
    state.filters = f;
    if (window.AiceMonitorLogs) {
      window.AiceMonitorLogs.readFromUrl(params);
    }
  }

  function syncUrlFromFilters() {
    const f = state.filters;
    const p = new URLSearchParams();
    if (f.tab !== DEFAULT_FILTERS.tab) p.set("tab", f.tab);
    if (f.project) p.set("project", f.project);
    if (f.status !== DEFAULT_FILTERS.status) p.set("status", f.status);
    if (f.kind !== DEFAULT_FILTERS.kind) p.set("kind", f.kind);
    if (f.category) p.set("category", f.category);
    if (f.regressed) p.set("regressed", "1");
    if (f.repeating) p.set("repeating", "1");
    if (f.surface) p.set("surface", f.surface);
    if (f.operation) p.set("operation", f.operation);
    if (f.agent) p.set("agent", f.agent);
    if (f.version) p.set("version", f.version);
    if (f.window !== DEFAULT_FILTERS.window) p.set("window", f.window);
    if (f.q) p.set("q", f.q);
    if (!f.hide_ephemeral) p.set("hide_ephemeral", "0");
    if (f.sort !== DEFAULT_FILTERS.sort) p.set("sort", f.sort);
    if (window.AiceMonitorLogs) {
      window.AiceMonitorLogs.writeToUrl(p, f.tab === "logs");
    }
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
      f.category ||
      f.regressed ||
      f.repeating ||
      f.surface ||
      f.operation ||
      f.agent ||
      f.version ||
      f.window !== "all" ||
      f.q ||
      !f.hide_ephemeral ||
      f.sort !== "open_first"
    );
  }

  function syncCategorySelectValue(catValue) {
    const target = String(catValue || "").trim();
    if (!target) {
      els.filterCategory.value = "";
      return;
    }
    const targetLower = target.toLowerCase();
    const match = Array.from(els.filterCategory.options).find(
      (o) => o.value === target || o.value.toLowerCase() === targetLower
    );
    if (match) {
      els.filterCategory.value = match.value;
    } else {
      const extra = el("option", "", target);
      extra.value = target;
      els.filterCategory.appendChild(extra);
      els.filterCategory.value = target;
    }
  }

  function applyFiltersToControls() {
    const f = state.filters;
    els.filterProject.value = f.project;
    els.statsFilterProject.value = f.project;
    els.btnInspectProject.disabled = !f.project;
    els.filterQ.value = f.q;
    syncCategorySelectValue(f.category);
    els.filterSurface.value = f.surface;
    els.filterOperation.value = f.operation;
    els.filterAgent.value = f.agent;
    els.filterVersion.value = f.version;
    els.filterWindow.value = f.window;
    els.statsFilterVersion.value = f.version;
    els.statsFilterWindow.value = f.window;
    els.statsToggleHideEphemeral.checked = f.hide_ephemeral;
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

    const isProblems = f.tab === "problems";
    const isLogs = f.tab === "logs";
    const isStats = f.tab === "stats";
    els.tabProblems.classList.toggle("is-active", isProblems);
    els.tabProblems.setAttribute("aria-selected", String(isProblems));
    if (els.tabLogs) {
      els.tabLogs.classList.toggle("is-active", isLogs);
      els.tabLogs.setAttribute("aria-selected", String(isLogs));
    }
    els.tabStats.classList.toggle("is-active", isStats);
    els.tabStats.setAttribute("aria-selected", String(isStats));
    els.panelProblems.classList.toggle("is-hidden", !isProblems);
    if (els.panelLogs) els.panelLogs.classList.toggle("is-hidden", !isLogs);
    els.panelStats.classList.toggle("is-hidden", !isStats);
    if (window.AiceMonitorLogs) window.AiceMonitorLogs.applyControls();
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
      if (h && h.version) {
        state.serverVersion = String(h.version).trim().replace(/^v/i, "");
        updateBulkSolveButton();
      }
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

  /* ---------------- History Coverage & System Health Banners ---------------- */

  function openLogsView(opts = {}) {
    state.filters.tab = "logs";
    syncUrlFromFilters();
    applyFiltersToControls();
    if (window.AiceMonitorLogs) {
      window.AiceMonitorLogs.openWith(opts);
    }
  }

  function updateEphemeralToggleLabel(labelEl, eph) {
    if (!labelEl) return;
    const total = asNumber(eph && eph.total, 0);
    const projs = asNumber(eph && eph.projects, 0);
    if (state.filters.hide_ephemeral && total > 0) {
      const projPart = projs > 0 ? ` · ${fmtInt(projs)} temp projects` : "";
      labelEl.textContent = `Hide temp/ephemeral (${fmtInt(total)} excluded${projPart})`;
    } else if (!state.filters.hide_ephemeral) {
      labelEl.textContent = "Hide temp/ephemeral (showing 100% incl. ephemeral)";
    } else {
      labelEl.textContent = "Hide temp/ephemeral";
    }
  }

  function renderGroupingBanner(counts, cov) {
    if (!els.problemsGroupingBanner) return;
    const open = asNumber(counts && counts.open, 0);
    const solved = asNumber(counts && counts.solved, 0);
    const totalClusters = open + solved;
    const errClusters = asNumber(counts && counts.errors, 0);
    const silClusters = asNumber(counts && counts.silentPatterns, 0);
    const manClusters = asNumber(counts && counts.manual, 0);
    const errOccs = asNumber(counts && counts.errorOccurrences, 0);
    const silOccs = asNumber(counts && counts.silentOccurrences, 0);
    const manOccs = asNumber(counts && counts.manualOccurrences, 0);
    const benign = asNumber(counts && counts.benignErrors, asNumber(cov && cov.benignErrorsExcluded, 0));
    const rawErrors = asNumber(cov && (cov.totalErrorRows ?? cov.total_error_rows), errOccs + benign);

    clear(els.problemsGroupingBanner);
    const textWrap = el("div", "grouping-banner-text");
    textWrap.appendChild(el("strong", "", `Grouped view: ${fmtInt(totalClusters)} patterns`));
    const parts = [
      `${fmtInt(errOccs)} error hits (${fmtInt(errClusters)} clusters)`,
      `${fmtInt(silOccs)} silent hits (${fmtInt(silClusters)} clusters)`,
    ];
    if (manClusters > 0 || manOccs > 0) {
      parts.push(`${fmtInt(manOccs)} manual hits (${fmtInt(manClusters)} clusters)`);
    }
    const benignNote = benign > 0 ? ` · +${fmtInt(benign)} benign probes disclosed in Complete Log` : "";
    textWrap.appendChild(el("span", "", ` = ${parts.join(" + ")}${benignNote}`));
    els.problemsGroupingBanner.appendChild(textWrap);

    const actions = el("div", "grouping-banner-actions");
    const errBtn = el("button", "btn btn-secondary btn-sm", `Inspect ${fmtInt(rawErrors)} raw errors →`);
    errBtn.type = "button";
    errBtn.addEventListener("click", () => openLogsView({ stream: "errors", clearFingerprint: true }));
    actions.appendChild(errBtn);

    const allBtn = el("button", "btn btn-secondary btn-sm", "Open Complete Log →");
    allBtn.type = "button";
    allBtn.addEventListener("click", () => openLogsView({ stream: "all", clearFingerprint: true }));
    actions.appendChild(allBtn);

    els.problemsGroupingBanner.appendChild(actions);
    els.problemsGroupingBanner.classList.remove("is-hidden");
  }

  function renderHistoryCoverage(cov, targetEl, countsOverride, ephExcluded) {
    if (!targetEl) return;
    if (!cov || typeof cov !== "object") {
      targetEl.classList.add("is-hidden");
      clear(targetEl);
      return;
    }
    const firstMs = parseTimestampMs(cov.firstSeenMs ?? cov.first_seen_ms);
    const lastMs = parseTimestampMs(cov.lastSeenMs ?? cov.last_seen_ms);
    const errors = asNumber(cov.totalErrorRows ?? cov.total_error_rows, 0);
    const benign = asNumber(cov.benignErrorsExcluded ?? cov.benign_errors_excluded, 0);
    const ops = asNumber(cov.totalGainRows ?? cov.total_gain_rows, 0);
    const routingRows = asNumber(cov.totalRoutingRows ?? cov.total_routing_rows, 0);
    const indexed = asNumber(
      cov.transcriptsIndexed ?? cov.realTranscriptsScanned ?? cov.real_transcripts_scanned,
      0
    );
    const totalRealFound = Math.max(
      indexed,
      asNumber(
        cov.transcriptsTotalReal ?? cov.totalRealTranscriptsFound ?? cov.total_real_transcripts_found,
        indexed
      )
    );
    const pending = asNumber(cov.transcriptsPending, Math.max(0, totalRealFound - indexed));
    const backfillComplete = cov.backfillComplete === true || (pending === 0 && indexed >= totalRealFound);
    const ephSkipped = asNumber(cov.ephemeralTranscriptsSkipped ?? cov.ephemeral_transcripts_skipped, 0);
    const dbEntries = asNumber(cov.dbWorkspaceEntriesLoaded ?? cov.db_workspace_entries_loaded, 0);
    const oldestTrMs = parseTimestampMs(cov.oldestScannedTranscriptMs ?? cov.oldest_scanned_transcript_ms);

    const cRef = countsOverride || state.lastCounts;
    const probHits = cRef ? asNumber(cRef.totalOccurrences, 0) : 0;
    const clusterCount = cRef ? asNumber(cRef.open, 0) + asNumber(cRef.solved, 0) : 0;

    if (window.AiceMonitorLogs) {
      const f = state.filters;
      const isUnfilteredForLogsBadge =
        !f.project &&
        !f.version &&
        f.window === "all" &&
        f.kind === "all" &&
        !f.category &&
        !f.surface &&
        !f.operation &&
        !f.agent &&
        !f.q.trim();
      if (isUnfilteredForLogsBadge) {
        const ephDrop = f.hide_ephemeral && ephExcluded
          ? asNumber(ephExcluded.errors, 0) + asNumber(ephExcluded.gains, 0) + asNumber(ephExcluded.routing, 0)
          : 0;
        const silMan = cRef ? asNumber(cRef.silentOccurrences, 0) + asNumber(cRef.manualOccurrences, 0) : 0;
        window.AiceMonitorLogs.updateTabBadge(Math.max(0, errors + ops + routingRows - ephDrop) + silMan);
      }
    }

    clear(targetEl);
    targetEl.appendChild(el("span", "history-banner-label", "History:"));
    const dateRange = firstMs > 0 || lastMs > 0
      ? `Ledger ${fmtDateUtc(firstMs)} → ${fmtDateUtc(lastMs)}`
      : "No ledger events recorded";
    targetEl.appendChild(el("span", "history-banner-span", dateRange));
    targetEl.appendChild(el("span", "history-banner-sep", "·"));

    const makeJump = (stream, label, title) => {
      const btn = el("button", "history-link", label);
      btn.type = "button";
      btn.dataset.covJump = stream;
      btn.title = title;
      btn.addEventListener("click", () => openLogsView({ stream, clearFingerprint: true }));
      return btn;
    };

    const errTitle = benign > 0
      ? `Open Complete Log → Raw Errors (${fmtInt(errors)} raw rows incl. ${fmtInt(benign)} benign probes)`
      : `Open Complete Log → Raw Errors (${fmtInt(errors)} raw rows)`;
    targetEl.appendChild(makeJump("errors", `${fmtInt(errors)} raw errors ↗`, errTitle));
    targetEl.appendChild(el("span", "history-banner-sep", "·"));

    if (probHits > 0) {
      targetEl.appendChild(
        makeJump(
          "problems",
          `${fmtInt(probHits)} problem hits (${fmtInt(clusterCount)} patterns) ↗`,
          "Open Complete Log → All Problem Hits (errors + silent + manual)"
        )
      );
      targetEl.appendChild(el("span", "history-banner-sep", "·"));
    }

    targetEl.appendChild(makeJump("gains", `${fmtInt(ops)} ops ↗`, "Open Complete Log → Operations / Gains"));
    targetEl.appendChild(el("span", "history-banner-sep", "·"));
    targetEl.appendChild(makeJump("routing", `${fmtInt(routingRows)} routing ↗`, "Open Complete Log → Hook Routing"));
    targetEl.appendChild(el("span", "history-banner-sep", "·"));

    const trHorizon = oldestTrMs > 0 ? ` since ${fmtDateUtc(oldestTrMs)}` : "";
    targetEl.appendChild(
      el(
        "span",
        "history-banner-stat",
        `Transcripts: ${fmtInt(indexed)} / ${fmtInt(totalRealFound)} real sessions${trHorizon} (${fmtInt(ephSkipped)} ephemeral excluded)`
      )
    );
    if (pending > 0) {
      targetEl.appendChild(
        el("span", "history-banner-chip is-capped", `indexing ${fmtInt(pending)} remaining…`)
      );
    } else if (totalRealFound > 0 && backfillComplete) {
      targetEl.appendChild(el("span", "history-banner-chip is-indexed", "100% indexed"));
    }
    if (dbEntries > 0) {
      targetEl.appendChild(el("span", "history-banner-chip", `DB: ${fmtInt(dbEntries)} workspaces`));
    }
    targetEl.title = `Global archive coverage · Ledger: ${fmtDateUtc(firstMs)} → ${fmtDateUtc(lastMs)} · Transcripts: ${fmtInt(indexed)}/${fmtInt(totalRealFound)} real sessions · Routing rows: ${fmtInt(routingRows)} · DB workspaces: ${fmtInt(dbEntries)}`;
    targetEl.classList.remove("is-hidden");
  }

  function extractSystemHealthWarnings(sh) {
    if (!sh || typeof sh !== "object") return [];
    const out = [];
    const seenKeys = new Set();

    function pushItem(key, severity, title, detail, filterQuery) {
      if (seenKeys.has(key)) return;
      seenKeys.add(key);
      out.push({ severity, title, detail, filterQuery: filterQuery || "" });
    }

    const rawList = Array.isArray(sh) ? sh : (Array.isArray(sh.warnings) ? sh.warnings : null);
    if (rawList) {
      rawList.forEach((w, idx) => {
        if (typeof w === "string" && w.trim()) {
          pushItem(`raw-${idx}`, "warn", "Config Warning", w.trim(), "config_and_rule_health");
        } else if (w && typeof w === "object") {
          const sevRaw = String(w.severity || w.level || "warn").toLowerCase();
          const sev = sevRaw.includes("err") || sevRaw.includes("crit") ? "error" : sevRaw.includes("info") ? "info" : "warn";
          const code = String(w.code || w.id || `w-${idx}`);
          const title = String(w.title || w.code || "System Health Warning");
          const detail = String(w.detail || w.message || w.summary || "");
          pushItem(code, sev, title, detail, String(w.category || "config_and_rule_health"));
        }
      });
    }

    const geminiConflict = sh.gemini150LineConflict ?? sh.gemini_150_line_conflict;
    if (geminiConflict) {
      const detail = typeof geminiConflict === "string"
        ? geminiConflict
        : "Global GEMINI.md contains a 150-line read rule conflicting with AICE rules.";
      pushItem("gemini_150_line_conflict", "warn", "GEMINI.md 150-line rule conflict", detail, "config_and_rule_health");
    }

    const disabledProjects = sh.disabledProjects ?? sh.disabled_projects;
    if (Array.isArray(disabledProjects) && disabledProjects.length > 0) {
      const preview = disabledProjects.slice(0, 4).join(", ");
      const more = disabledProjects.length > 4 ? ` (+${disabledProjects.length - 4} more)` : "";
      pushItem(
        "disabled_projects",
        "warn",
        `Disabled project opt-outs (${disabledProjects.length})`,
        `aice.config.json disables AICE in: ${preview}${more}`,
        "disabled_project_turn1_trap"
      );
    }

    const dbStatus = sh.conversationDbStatus ?? sh.conversation_db_status;
    if (dbStatus) {
      const statusStr = typeof dbStatus === "string"
        ? dbStatus.trim()
        : String(dbStatus.status || dbStatus.message || "").trim();
      const statusLower = statusStr.toLowerCase();
      const isOk = !statusStr || statusLower === "ok" || statusLower === "healthy" || statusLower === "loaded" || statusLower === "missing" || statusLower === "not_found" || statusLower === "absent";
      if (!isOk) {
        const sev = statusLower.includes("abort") || statusLower.includes("err") || statusLower.includes("corrupt") || statusLower.includes("fail")
          ? "error"
          : "warn";
        const detail = typeof dbStatus === "object" && dbStatus.detail ? String(dbStatus.detail) : statusStr;
        pushItem("conversation_db_status", sev, "Conversation DB status", detail, "config_and_rule_health");
      }
    }

    const activeHook = sh.activeHookWarning ?? sh.active_hook_warning;
    if (activeHook) {
      const detail = typeof activeHook === "string"
        ? activeHook
        : "Pre-tool aice-guard hook is active; Rule 10 recommends --hook=off unless explicitly opted in.";
      pushItem("active_hook_warning", "info", "Active pre-tool hook notice", detail, "hook_denial_storm");
    }

    return out;
  }

  function renderSystemHealth(sh) {
    const items = extractSystemHealthWarnings(sh);
    if (items.length === 0) {
      els.systemHealthBanner.classList.add("is-hidden");
      clear(els.systemHealthList);
      return;
    }
    const hasError = items.some((i) => i.severity === "error");
    els.systemHealthBanner.classList.toggle("is-critical", hasError);
    els.systemHealthBanner.classList.remove("is-hidden");
    els.systemHealthMeta.textContent = `${fmtInt(items.length)} active ${items.length === 1 ? "notice" : "notices"}`;
    els.systemHealthList.classList.toggle("is-hidden", state.healthBannerCollapsed);
    els.btnToggleHealthBanner.textContent = state.healthBannerCollapsed ? "Show" : "Hide";
    els.btnToggleHealthBanner.setAttribute("aria-expanded", String(!state.healthBannerCollapsed));

    clear(els.systemHealthList);
    items.forEach((item) => {
      const row = el("div", `health-warning-item${item.filterQuery ? " is-clickable" : ""}`);
      const sevClass = item.severity === "error" ? "sev-error" : item.severity === "info" ? "sev-info" : "sev-warn";
      const sevLabel = item.severity === "error" ? "CRITICAL" : item.severity === "info" ? "NOTICE" : "WARN";
      row.appendChild(el("span", `severity-pill ${sevClass}`, sevLabel));
      row.appendChild(el("span", "health-warning-title", item.title));
      if (item.detail) row.appendChild(el("span", "health-warning-detail", item.detail));
      if (item.filterQuery) {
        row.title = `Click to filter problems by ${item.filterQuery}`;
        row.addEventListener("click", () => {
          state.filters.tab = "problems";
          state.filters.category = item.filterQuery;
          state.filters.q = "";
          loadProblems();
        });
      }
      els.systemHealthList.appendChild(row);
    });
  }

  /* ---------------- Problems List ---------------- */

  function renderProblemsSkeleton() {
    clear(els.problemsList);
    const frag = document.createDocumentFragment();
    for (let i = 0; i < 4; i += 1) {
      const row = el("div", "problem-skeleton-row");
      row.setAttribute("aria-hidden", "true");
      row.appendChild(el("span", "skel-block skel-pill"));
      const col = el("div", "skel-col");
      col.appendChild(el("span", "skel-block skel-line"));
      col.appendChild(el("span", "skel-block skel-line-short"));
      row.appendChild(col);
      row.appendChild(el("span", "skel-block skel-pill"));
      row.appendChild(el("span", "skel-block skel-pill"));
      row.appendChild(el("span", "skel-block skel-pill"));
      row.appendChild(el("span", "skel-block skel-btn"));
      frag.appendChild(row);
    }
    els.problemsList.appendChild(frag);
  }

  function buildProblemsQueryString() {
    const f = state.filters;
    const p = new URLSearchParams();
    if (f.project) p.set("project", f.project);
    p.set("status", f.status);
    p.set("kind", f.kind);
    if (f.category) p.set("category", f.category);
    if (f.regressed) p.set("regressed", "1");
    if (f.repeating) p.set("repeating", "1");
    if (f.surface) p.set("surface", f.surface);
    if (f.operation) p.set("operation", f.operation);
    if (f.agent) p.set("agent", f.agent);
    if (f.version) p.set("version", f.version);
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
    if (state.lastProblemsData === null) {
      els.resultsSummary.textContent = "Loading problems…";
      renderProblemsSkeleton();
    }

    try {
      const data = await apiFetchJson(`/api/problems?${buildProblemsQueryString()}`);
      if (seq !== state.problemsReqSeq) return;
      showGlobalError("");
      state.lastProblemsData = data;
      state.lastCounts = data.counts || {};
      state.problemsDirty = false;
      const cov = data.historyCoverage || data.history_coverage;
      renderHistoryCoverage(cov, els.historyCoverageBanner, data.counts || {}, data.ephemeralExcluded);
      renderGroupingBanner(data.counts || {}, cov);
      updateEphemeralToggleLabel(els.toggleHideEphemeralLabel, data.ephemeralExcluded);
      if (data.systemHealth !== undefined || data.system_health !== undefined) {
        renderSystemHealth(data.systemHealth ?? data.system_health);
      }
      renderProblemsCounts(data.counts || {}, data.problems || []);
      syncVersionSelectors(data.availableVersions || (data.facets && data.facets.versions) || []);
      syncFacetsAndProjects(data.projects || [], data.facets || {}, data.problems || []);
      renderProblemsList(data.problems || [], data.counts || {});
      updateBulkSolveButton();
    } catch (err) {
      if (seq !== state.problemsReqSeq) return;
      showGlobalError(`Failed to load problems: ${err.message || err}`);
      els.resultsSummary.textContent = "Error loading problems";
      if (state.lastProblemsData === null) {
        els.tabOpenCount.textContent = "—";
        els.tabOpenCount.classList.remove("is-loading");
        clear(els.problemsList);
      }
    }
  }

  function updateTopbarBadges(counts) {
    const open = asNumber(counts && counts.open, 0);
    const regressed = asNumber(counts && counts.regressed, 0);
    const openLabel = regressed > 0
      ? `${fmtInt(open)} open patterns (includes ${fmtInt(regressed)} regressed)`
      : `${fmtInt(open)} open patterns`;
    els.tabOpenCount.textContent = fmtInt(open);
    els.tabOpenCount.classList.remove("is-loading");
    els.tabOpenCount.title = openLabel;
    els.tabOpenCount.setAttribute("aria-label", openLabel);
    const regLabel = `${fmtInt(regressed)} of ${fmtInt(open)} open patterns regressed after solve`;
    els.tabRegressedCount.title = regLabel;
    els.tabRegressedCount.setAttribute("aria-label", regLabel);
    if (regressed > 0) {
      els.tabRegressedCount.textContent = `incl. ${fmtInt(regressed)}!`;
      els.tabRegressedCount.classList.remove("is-hidden");
    } else {
      els.tabRegressedCount.textContent = "0";
      els.tabRegressedCount.classList.add("is-hidden");
    }
  }

  function formatOpenBreakdown(openProblems) {
    let openErr = 0;
    let openErrHits = 0;
    let openSilent = 0;
    let openSilentHits = 0;
    let openManual = 0;
    let openManualHits = 0;
    for (const p of openProblems) {
      const k = normKind(p && p.kind);
      const hits = asNumber(p && p.occurrences, 0);
      if (k === "silent_pattern") {
        openSilent += 1;
        openSilentHits += hits;
      } else if (k === "manual") {
        openManual += 1;
        openManualHits += hits;
      } else {
        openErr += 1;
        openErrHits += hits;
      }
    }
    const parts = [
      openErrHits > 0
        ? `${fmtInt(openErr)} err (${fmtInt(openErrHits)} hits)`
        : `${fmtInt(openErr)} err`,
      openSilentHits > 0
        ? `${fmtInt(openSilent)} silent (${fmtInt(openSilentHits)} hits)`
        : `${fmtInt(openSilent)} silent`,
    ];
    if (openManual > 0) {
      parts.push(
        openManualHits > 0
          ? `${fmtInt(openManual)} manual (${fmtInt(openManualHits)} hits)`
          : `${fmtInt(openManual)} manual`
      );
    }
    return parts.join(" · ");
  }

  function renderProblemsCounts(counts, problems = []) {
    const open = asNumber(counts.open, 0);
    const regressed = asNumber(counts.regressed, 0);
    const repeating = asNumber(counts.repeating, 0);
    const solved = asNumber(counts.solved, 0);
    const errors = asNumber(counts.errors, 0);
    const silent = asNumber(counts.silentPatterns, 0);
    const manual = asNumber(counts.manual, 0);
    const totalClusters = open + solved;

    updateTopbarBadges(counts);

    const f = state.filters;
    const hasRowNarrowerExcludingOpen =
      f.status === "solved" ||
      f.kind !== "all" ||
      Boolean(f.category) ||
      f.regressed ||
      f.repeating ||
      Boolean(f.q.trim());
    const openProblems = Array.isArray(problems)
      ? problems.filter((p) => normStatus(p && p.status) !== "solved")
      : [];
    const hasFullOpenBreakdown =
      !hasRowNarrowerExcludingOpen && openProblems.length === open;

    els.kpiOpenValue.textContent = fmtInt(open);
    if (hasFullOpenBreakdown) {
      els.kpiOpenSub.textContent = formatOpenBreakdown(openProblems);
    } else {
      els.kpiOpenSub.textContent = `${fmtInt(Math.max(0, open - regressed))} active · ${fmtInt(regressed)} regressed`;
    }
    els.kpiRegressedValue.textContent = fmtInt(regressed);
    if (els.kpiRegressedSub) {
      els.kpiRegressedSub.textContent = `${fmtInt(regressed)} of ${fmtInt(open)} open · reopened after solve`;
    }
    els.kpiRegressed.title = `Filter to regressed patterns (${fmtInt(regressed)} of ${fmtInt(open)} open reopened after solve)`;
    els.kpiRepeatingValue.textContent = fmtInt(repeating);
    els.kpiSolvedValue.textContent = fmtInt(solved);
    if (els.kpiSolvedSub) {
      els.kpiSolvedSub.textContent = totalClusters > 0
        ? `of ${fmtInt(totalClusters)} total · auto-reopens on recurrence`
        : "Archived · auto-reopens on recurrence";
    }
    const allStatusNote = manual > 0
      ? `${fmtInt(errors)} err, ${fmtInt(silent)} silent, ${fmtInt(manual)} manual`
      : `${fmtInt(errors)} err, ${fmtInt(silent)} silent`;
    els.kpiSolved.title = `Filter to solved problems (${fmtInt(solved)} of ${fmtInt(totalClusters)} total; all-status: ${allStatusNote})`;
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

  function syncProjectSelectors(projects) {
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
    populateSelectPreserve(els.statsFilterProject, projOptions, "All project folders");
    if (window.AiceMonitorLogs) window.AiceMonitorLogs.syncProjects(projOptions);
    els.filterProject.value = state.filters.project;
    els.statsFilterProject.value = state.filters.project;
    els.btnInspectProject.disabled = !state.filters.project;

    clear(els.knownProjectsList);
    for (const p of state.knownProjects) {
      const opt = document.createElement("option");
      opt.value = p.projectRoot || p.root || "";
      els.knownProjectsList.appendChild(opt);
    }
  }

  function syncFacetsAndProjects(projects, facets, problems = []) {
    syncProjectSelectors(projects);

    // Populate detector/category selector (case-insensitively deduped, preserves mixed-case error categories)
    const catMap = new Map();
    Object.keys(DETECTOR_CATALOG).forEach((k) => {
      catMap.set(k.toLowerCase(), k);
    });
    if (Array.isArray(problems)) {
      problems.forEach((p) => {
        if (p && p.category) {
          const raw = String(p.category).trim();
          const low = raw.toLowerCase();
          if (raw && !catMap.has(low)) catMap.set(low, raw);
        }
      });
    }
    if (state.filters.category) {
      const low = state.filters.category.toLowerCase();
      if (!catMap.has(low)) catMap.set(low, state.filters.category);
    }
    const catItems = Array.from(catMap.values()).map((k) => {
      const meta = detectorMeta(k);
      return { value: k, label: meta ? meta.label : k };
    });
    populateSelectPreserve(els.filterCategory, catItems, "All detectors");
    syncCategorySelectValue(state.filters.category);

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

  function syncVersionSelectors(versions) {
    const clean = Array.isArray(versions)
      ? versions.map((v) => String(v || "").trim()).filter(Boolean)
      : [];
    state.availableVersions = clean;
    const items = clean.map((v) => ({ value: v, label: `v${v}` }));
    items.push({ value: "unversioned", label: "Unversioned / legacy" });
    if (state.filters.version && !items.some((i) => i.value === state.filters.version)) {
      items.push({
        value: state.filters.version,
        label: formatVersionScope(state.filters.version),
      });
    }
    populateSelectPreserve(els.filterVersion, items, "All versions");
    populateSelectPreserve(els.statsFilterVersion, items, "All versions");
    if (window.AiceMonitorLogs) window.AiceMonitorLogs.syncVersions(items);
    els.filterVersion.value = state.filters.version;
    els.statsFilterVersion.value = state.filters.version;
  }

  function updateBulkSolveButton() {
    const preview = state.lastProblemsData && state.lastProblemsData.bulkSolvePreview;
    let targetVer = state.serverVersion || state.availableVersions[0] || "";
    let eligible = 0;
    let skipped = 0;
    let skippedShared = 0;
    let rolloutMs = null;

    if (preview && typeof preview === "object") {
      targetVer = String(preview.targetVersion || targetVer).trim().replace(/^v/i, "");
      eligible = asNumber(preview.eligibleCount, 0);
      skipped = asNumber(preview.skippedActiveCount, 0);
      skippedShared = asNumber(preview.skippedSharedCrossProjectCount, 0);
      rolloutMs = preview.targetRolloutMs ? asNumber(preview.targetRolloutMs, 0) : null;
    } else if (targetVer) {
      const problems = state.lastProblemsData && Array.isArray(state.lastProblemsData.problems)
        ? state.lastProblemsData.problems
        : [];
      const nowMs = Date.now();
      for (const p of problems) {
        if (normStatus(p.status) !== "open") continue;
        const versions = Array.isArray(p.versionsSeen) ? p.versionsSeen : [];
        const activeOnTarget = versions.some((v) => {
          const cmp = compareSemver(v, targetVer);
          return cmp !== null && cmp >= 0;
        });
        const unversionedLive = versions.length === 0
          && parseTimestampMs(p.lastSeenMs) > 0
          && (nowMs - parseTimestampMs(p.lastSeenMs)) < 86_400_000;
        if (activeOnTarget || unversionedLive) skipped += 1;
        else eligible += 1;
      }
    }

    state.bulkTargetVersion = targetVer;
    state.bulkEligibleCount = eligible;
    state.bulkSkippedActiveCount = skipped;
    state.bulkSkippedSharedCount = skippedShared;
    state.bulkTargetRolloutMs = rolloutMs;
    if (targetVer && eligible > 0) {
      const scopeHint = state.filters.project || state.filters.window !== "all"
        ? ` in ${state.filters.project ? projectShortName(state.filters.project) : "all projects"} (${formatWindowScope(state.filters.window)})`
        : "";
      const sharedHint = skippedShared > 0
        ? `, ${fmtInt(skippedShared)} shared cross-project skipped`
        : "";
      els.btnBulkSolve.textContent = `Archive Pre-v${targetVer} History (${fmtInt(eligible)})`;
      els.btnBulkSolve.title = `Mark ${fmtInt(eligible)} open historical problem(s) prior to v${targetVer}${scopeHint} as solved (${fmtInt(skipped)} active kept open${sharedHint}; auto-reopens on recurrence)`;
      els.btnBulkSolve.classList.remove("is-hidden");
    } else {
      els.btnBulkSolve.classList.add("is-hidden");
    }
  }

  function buildLast7UtcDates() {
    const out = [];
    const now = Date.now();
    for (let i = 6; i >= 0; i -= 1) {
      out.push(new Date(now - i * 86_400_000).toISOString().slice(0, 10));
    }
    return out;
  }

  function renderSparkline(trend7d, isRegressed, globalMaxDay, dayLabels) {
    const arr = Array.isArray(trend7d) && trend7d.length > 0 ? trend7d.slice(-7) : [0, 0, 0, 0, 0, 0, 0];
    while (arr.length < 7) arr.unshift(0);
    const scaleMax = Math.max(1, asNumber(globalMaxDay, 1));
    const wrap = el("div", "sparkline");
    const tooltipLines = arr.map((raw, idx) => `${dayLabels[idx]}: ${fmtInt(asNumber(raw, 0))}`);
    wrap.title = `7d trend (log scale vs list peak ${fmtInt(scaleMax)}/day)\n${tooltipLines.join(" · ")}`;
    arr.forEach((raw, idx) => {
      const val = asNumber(raw, 0);
      const bar = el("span", `spark-bar${val > 0 ? (isRegressed ? " is-regressed" : " is-nonzero") : ""}`);
      bar.dataset.level = logBarLevel(val, scaleMax);
      bar.title = `${dayLabels[idx]}: ${fmtInt(val)}`;
      wrap.appendChild(bar);
    });
    return wrap;
  }

  function renderProblemsList(problems, counts = {}) {
    clear(els.problemsList);
    const list = Array.isArray(problems) ? problems : [];
    const scopedTotal = asNumber(counts.open, 0) + asNumber(counts.solved, 0);
    const f = state.filters;
    const rowNarrowers = [];
    if (f.status !== "all") rowNarrowers.push(`status:${f.status}`);
    if (f.kind !== "all") rowNarrowers.push(`kind:${f.kind}`);
    if (f.category) rowNarrowers.push(`category:${f.category}`);
    if (f.regressed) rowNarrowers.push("regressed");
    if (f.repeating) rowNarrowers.push("repeating");
    if (f.q.trim()) rowNarrowers.push(`q:"${f.q.trim()}"`);

    if (rowNarrowers.length > 0 && scopedTotal > list.length) {
      els.resultsSummary.textContent = `Showing ${fmtInt(list.length)} of ${fmtInt(scopedTotal)} scoped problems (filtered by ${rowNarrowers.join(", ")}; KPI cards show scope totals)`;
    } else {
      els.resultsSummary.textContent = `Showing ${fmtInt(list.length)} ${list.length === 1 ? "problem" : "problems"}`;
    }

    const totalOccs = list.reduce((acc, p) => acc + asNumber(p && p.occurrences, 0), 0);
    const winShort = formatWindowShort(f.window);
    els.problemsOccPill.textContent = `Occurrences (${winShort}): ${fmtInt(totalOccs)}`;
    els.problemsOccPill.title = `Total occurrences across the ${fmtInt(list.length)} displayed problem(s) in ${formatWindowScope(f.window)}`;
    els.problemsOccPill.classList.remove("is-hidden");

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

    let globalMaxDay = 1;
    for (const p of list) {
      if (Array.isArray(p.trend7d)) {
        for (const v of p.trend7d) {
          const n = asNumber(v, 0);
          if (n > globalMaxDay) globalMaxDay = n;
        }
      }
    }
    const dayLabels = buildLast7UtcDates();
    const frag = document.createDocumentFragment();
    for (const p of list) {
      frag.appendChild(buildProblemRow(p, globalMaxDay, dayLabels));
    }
    els.problemsList.appendChild(frag);
  }

  function buildProblemRow(p, globalMaxDay = 1, dayLabels = buildLast7UtcDates()) {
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
    const dMeta = detectorMeta(p.category);
    if (dMeta) {
      const dBtn = el("button", `detector-tag ${dMeta.tone}`, dMeta.label);
      dBtn.type = "button";
      dBtn.title = `${dMeta.description} (${p.category}) — Click to filter`;
      dBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        state.filters.category = p.category;
        loadProblems();
      });
      titleLine.appendChild(dBtn);
    }
    titleLine.appendChild(el("span", "problem-title", p.title || p.category || "(untitled problem)"));
    titleCol.appendChild(titleLine);

    if (dMeta) {
      titleCol.appendChild(el("div", "detector-hint", dMeta.description));
    }

    const metaLine = el("div", "meta-line");
    if (p.category) metaLine.appendChild(el("span", "category-tag", p.category));
    if (Array.isArray(p.surfaces) && p.surfaces.length) {
      metaLine.appendChild(el("span", "", p.surfaces.join(", ")));
    }
    if (Array.isArray(p.operations) && p.operations.length) {
      const opText = p.operations.length > 3
        ? `${p.operations.slice(0, 3).join(", ")} +${p.operations.length - 3} more`
        : p.operations.join(", ");
      const opSpan = el("span", "", opText);
      if (p.operations.length > 3) opSpan.title = `All operations: ${p.operations.join(", ")}`;
      metaLine.appendChild(opSpan);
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
    recTop.appendChild(renderSparkline(p.trend7d, regressed, globalMaxDay, dayLabels));
    recCol.appendChild(recTop);

    const seenLine = el("div", "seen-line", `${fmtTimeRel(p.firstSeenMs)} → ${fmtTimeRel(p.lastSeenMs)}`);
    seenLine.title = `First seen: ${fmtTimeExact(p.firstSeenMs)}\nLast seen: ${fmtTimeExact(p.lastSeenMs)}`;
    recCol.appendChild(seenLine);
    row.appendChild(recCol);

    // Impact col
    const impactCol = el("div", "impact-col");
    const turns = asNumber(p.extraTurnsEst, 0);
    const tokens = asNumber(p.wastedTokens, 0);
    impactCol.appendChild(
      el("span", `impact-turns${turns > 0 ? "" : " is-muted"}`, turns > 0 ? `+${fmtInt(turns)} turns` : "0 observed turns")
    );
    const tokEl = el(
      "span",
      `impact-tokens${tokens > 0 ? "" : " is-muted"}`,
      tokens > 0 ? `${fmtTokens(tokens)} wasted tok` : "—"
    );
    if (tokens === 0) tokEl.title = "No direct wasted tokens measured for this pattern";
    impactCol.appendChild(tokEl);
    row.appendChild(impactCol);

    // Projects col (lockstep-paired projects[idx] <-> projectNames[idx])
    const projCol = el("div", "projects-col");
    const projects = Array.isArray(p.projects) ? p.projects : [];
    const projNames = Array.isArray(p.projectNames) ? p.projectNames : [];
    const hasLockstepNames = projNames.length === projects.length;
    if (projects.length === 0) {
      projCol.appendChild(el("span", "muted-text", "—"));
    } else {
      const appendProjectChip = (root, idx) => {
        const pairedLabel = hasLockstepNames ? projNames[idx] : "";
        const chip = el("button", "project-chip", projectShortName(root, pairedLabel));
        chip.type = "button";
        chip.dataset.projectRoot = root;
        chip.title = `Filter by ${root}`;
        chip.addEventListener("click", (ev) => {
          ev.stopPropagation();
          state.filters.project = root;
          state.statsLoaded = false;
          if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
          loadProblems();
        });
        projCol.appendChild(chip);
      };
      projects.slice(0, 3).forEach(appendProjectChip);
      if (projects.length > 3) {
        const moreBtn = el("button", "project-chip project-chip-more", `+${projects.length - 3}`);
        moreBtn.type = "button";
        moreBtn.title = `Show all ${projects.length} projects`;
        moreBtn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          moreBtn.remove();
          projects.slice(3).forEach((root, remIdx) => appendProjectChip(root, remIdx + 3));
        });
        projCol.appendChild(moreBtn);
      }
    }
    row.appendChild(projCol);

    // Action col (1-click View Logs + Solve / Reopen)
    const actionCol = el("div", "action-col");
    const viewLogsBtn = el("button", "btn btn-sm btn-ghost btn-view-logs", `View ${fmtInt(occ)} logs →`);
    viewLogsBtn.type = "button";
    viewLogsBtn.title = `Open all ${fmtInt(occ)} raw log events for this pattern in Complete Log`;
    viewLogsBtn.addEventListener("click", (ev) => {
      ev.stopPropagation();
      openLogsView({
        stream: "all",
        fingerprint: p.fingerprint || "",
        problemId: p.id || "",
        problemLabel: p.title || p.category || p.id || "",
      });
    });
    actionCol.appendChild(viewLogsBtn);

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
    state.activeOccurrences = [];
    state.activeTotalOccurrences = 0;
    state.activeOccOffset = 0;
    state.activeOccLoadingMore = false;
    state.activeDetailIgnoreFilters = false;
  }

  function buildActiveScopeParams(ignoreFilters) {
    const p = new URLSearchParams();
    if (ignoreFilters) {
      p.set("hide_ephemeral", "0");
      return p;
    }
    const f = state.filters;
    p.set("hide_ephemeral", f.hide_ephemeral ? "1" : "0");
    if (f.project) p.set("project", f.project);
    if (f.window && f.window !== "all") p.set("window", f.window);
    if (f.surface) p.set("surface", f.surface);
    if (f.operation) p.set("operation", f.operation);
    if (f.agent) p.set("agent", f.agent);
    if (f.version) p.set("version", f.version);
    return p;
  }

  function buildDetailQueryParams(offset, ignoreFilters) {
    const p = buildActiveScopeParams(ignoreFilters);
    const lim = Math.max(1, Math.min(500, asNumber(state.activeOccLimit, DETAIL_PAGE_SIZE)));
    p.set("occ_offset", String(offset));
    p.set("occ_limit", String(lim));
    p.set("offset", String(offset));
    p.set("limit", String(lim));
    p.set("occ_sort", state.activeOccSort || "newest");
    if (state.activeOccQuery && state.activeOccQuery.trim()) {
      p.set("occ_q", state.activeOccQuery.trim());
    }
    return p.toString();
  }

  async function openProblemDrawer(id, options = {}) {
    if (!id) return;
    const seq = ++state.detailReqSeq;
    state.activeProblemId = id;
    state.activeBriefMd = null;
    state.activeOccurrences = [];
    state.activeTotalOccurrences = 0;
    state.activeOccOffset = 0;
    state.activeOccPageStart = 0;
    state.activeOccLimit = DETAIL_PAGE_SIZE;
    state.activeOccSort = "newest";
    state.activeOccQuery = "";
    state.activeAffectedFiles = [];
    state.activeTotalAffectedFiles = 0;
    state.activeShowAllFiles = false;
    state.activeOccLoadingMore = false;
    state.activeDetailIgnoreFilters = Boolean(options.ignoreFilters);
    if (els.drawerOccSearch) els.drawerOccSearch.value = "";
    if (els.drawerOccSort) els.drawerOccSort.value = "newest";
    if (els.drawerOccLimit) els.drawerOccLimit.value = String(DETAIL_PAGE_SIZE);

    els.drawer.classList.remove("is-hidden");
    els.drawerBackdrop.classList.remove("is-hidden");
    els.drawerBackdrop.setAttribute("aria-hidden", "false");
    els.briefPreviewWrap.classList.add("is-hidden");
    els.briefPreviewText.textContent = "";
    els.triageFeedback.textContent = "";
    els.drawerDetectorCallout.classList.add("is-hidden");
    clear(els.drawerDetectorCallout);
    els.drawerEmptyScopeBanner.classList.add("is-hidden");
    clear(els.drawerEmptyScopeBanner);
    els.drawerOccFooter.classList.add("is-hidden");
    els.drawerTitle.textContent = "Loading problem details…";
    els.drawerSubtitle.textContent = "";
    clear(els.drawerBadges);
    clear(els.drawerMetaGrid);
    clear(els.drawerFilesTbody);
    clear(els.drawerOccurrencesList);
    clear(els.drawerReplayList);
    els.drawerReplaySection.classList.add("is-hidden");

    try {
      const qs = buildDetailQueryParams(0, state.activeDetailIgnoreFilters);
      const data = await apiFetchJson(`/api/problems/${encodeURIComponent(id)}?${qs}`);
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
    const dMeta = detectorMeta(s.category);
    if (dMeta) {
      els.drawerBadges.appendChild(el("span", `detector-tag ${dMeta.tone}`, dMeta.label));
      clear(els.drawerDetectorCallout);
      els.drawerDetectorCallout.className = `detector-callout ${dMeta.tone}`;
      els.drawerDetectorCallout.appendChild(el("div", "detector-callout-title", `${dMeta.label} (${s.category})`));
      els.drawerDetectorCallout.appendChild(el("div", "detector-callout-desc", dMeta.description));
    } else {
      els.drawerDetectorCallout.className = "detector-callout is-hidden";
      clear(els.drawerDetectorCallout);
    }
    if (s.category) els.drawerBadges.appendChild(el("span", "category-tag", s.category));
    if (asNumber(s.regressionCount, 0) > 0) {
      els.drawerBadges.appendChild(el("span", "reg-count", `reopened ×${s.regressionCount}`));
    }

    els.drawerTitle.textContent = s.title || s.category || s.id || "Problem Details";
    els.drawerSubtitle.textContent = `ID: ${s.id || "—"}  ·  Fingerprint: ${s.fingerprint || "—"}`;

    els.btnDrawerQuickToggle.textContent = solved ? "Reopen Problem" : "Mark Solved";
    els.btnDrawerQuickToggle.className = `btn btn-sm ${solved ? "btn-reopen" : "btn-solve"}`;
    if (els.btnDrawerViewLogs) {
      const occBtnCount = asNumber(detail.totalOccurrences ?? s.occurrences, 0);
      els.btnDrawerViewLogs.textContent = `View all ${fmtInt(occBtnCount)} logs →`;
    }

    // Empty-scope guard: never show a silent empty 0 drawer when active filters hid all occurrences
    const totalOcc = asNumber(detail.totalOccurrences ?? s.occurrences, 0);
    const hasNarrowScope = Boolean(
      state.filters.project
      || state.filters.version
      || (state.filters.window && state.filters.window !== "all")
      || state.filters.surface
      || state.filters.operation
      || state.filters.agent
      || state.filters.hide_ephemeral
    );
    clear(els.drawerEmptyScopeBanner);
    if (totalOcc === 0 && !state.activeDetailIgnoreFilters && hasNarrowScope) {
      els.drawerEmptyScopeBanner.appendChild(
        el("span", "", `0 hits in current filter (${activeScopeSummary()})`)
      );
      const showAllBtn = el("button", "btn btn-secondary btn-sm", "Show all history");
      showAllBtn.type = "button";
      showAllBtn.addEventListener("click", () => {
        if (state.activeProblemId) openProblemDrawer(state.activeProblemId, { ignoreFilters: true });
      });
      els.drawerEmptyScopeBanner.appendChild(showAllBtn);
      els.drawerEmptyScopeBanner.classList.remove("is-hidden");
    } else {
      els.drawerEmptyScopeBanner.classList.add("is-hidden");
    }

    // Meta grid
    const drawerTokens = asNumber(s.wastedTokens, 0);
    const drawerTurns = asNumber(s.extraTurnsEst, 0);
    clear(els.drawerMetaGrid);
    els.drawerMetaGrid.appendChild(makeKvItem("Occurrences", fmtInt(totalOcc)));
    els.drawerMetaGrid.appendChild(makeKvItem("Wasted Tokens", drawerTokens > 0 ? fmtTokens(drawerTokens) : "—"));
    els.drawerMetaGrid.appendChild(
      makeKvItem("Observed Extra Turns", drawerTurns > 0 ? `+${fmtInt(drawerTurns)}` : "0 observed turns")
    );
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

    // Mini Turn Replay (ALL occurrences with turnReplay on loaded page — zero 5-item cap!)
    const occs = Array.isArray(detail.recentOccurrences) ? detail.recentOccurrences : [];
    const replayOccs = occs.filter((o) => Array.isArray(o.turnReplay) && o.turnReplay.length > 0);
    clear(els.drawerReplayList);
    if (replayOccs.length > 0) {
      els.drawerReplaySection.classList.remove("is-hidden");
      replayOccs.forEach((occ) => {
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

    // Affected files (100% uncapped from backend + expandable toggle when > 25)
    const files = Array.isArray(detail.affectedFiles) ? detail.affectedFiles : [];
    state.activeAffectedFiles = files;
    state.activeTotalAffectedFiles = Math.max(files.length, asNumber(detail.totalAffectedFiles, files.length));
    renderDrawerAffectedFiles();

    // Occurrences (searchable, sortable, paginated + incremental Load More)
    state.activeOccPageStart = asNumber(detail.offset, 0);
    state.activeOccurrences = [...occs];
    state.activeTotalOccurrences = asNumber(detail.totalOccurrences, occs.length);
    state.activeOccOffset = state.activeOccPageStart + occs.length;
    clear(els.drawerOccurrencesList);
    if (occs.length === 0) {
      els.drawerOccurrencesList.appendChild(
        el("div", "muted-text", state.activeOccQuery ? "No occurrences match your search." : "No raw occurrences recorded.")
      );
    } else {
      appendOccurrenceCards(occs, 0);
    }
    const explicitHasMore = typeof detail.hasMore === "boolean" ? detail.hasMore : undefined;
    updateOccurrencesFooter(explicitHasMore);
  }

  function renderDrawerAffectedFiles() {
    const files = state.activeAffectedFiles || [];
    const totalFiles = Math.max(files.length, state.activeTotalAffectedFiles);
    const INITIAL_FILES = 25;
    const shownFiles = (state.activeShowAllFiles || files.length <= INITIAL_FILES)
      ? files
      : files.slice(0, INITIAL_FILES);
    els.drawerFilesCount.textContent = files.length > INITIAL_FILES && !state.activeShowAllFiles
      ? `${fmtInt(shownFiles.length)} shown of ${fmtInt(totalFiles)} files`
      : `${fmtInt(totalFiles)} files`;
    if (els.btnDrawerToggleFiles) {
      if (files.length > INITIAL_FILES) {
        els.btnDrawerToggleFiles.classList.remove("is-hidden");
        els.btnDrawerToggleFiles.textContent = state.activeShowAllFiles
          ? `Collapse to top ${INITIAL_FILES}`
          : `Show all ${fmtInt(totalFiles)} files`;
      } else {
        els.btnDrawerToggleFiles.classList.add("is-hidden");
      }
    }
    clear(els.drawerFilesTbody);
    if (shownFiles.length === 0) {
      const tr = document.createElement("tr");
      const td = el("td", "muted-text", "No file paths recorded.");
      td.colSpan = 2;
      tr.appendChild(td);
      els.drawerFilesTbody.appendChild(tr);
      return;
    }
    shownFiles.forEach((f) => {
      const tr = document.createElement("tr");
      tr.appendChild(el("td", "mono", f.file || "—"));
      tr.appendChild(el("td", "num", fmtInt(f.count)));
      els.drawerFilesTbody.appendChild(tr);
    });
  }

  function appendOccurrenceCards(occs, startIdx) {
    const frag = document.createDocumentFragment();
    occs.forEach((o, i) => {
      const idx = startIdx + i;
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
          state.statsLoaded = false;
          if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
          loadProblems();
        });
        tags.appendChild(pChip);
      }
      if (o.filePath) tags.appendChild(el("span", "occ-tag", o.filePath));
      if (o.operation) tags.appendChild(el("span", "occ-tag", `op:${o.operation}`));
      if (o.surface) tags.appendChild(el("span", "occ-tag", `surface:${o.surface}`));
      if (o.agent) tags.appendChild(el("span", "occ-tag", `agent:${o.agent}`));
      if (o.aiceVersion) tags.appendChild(el("span", "occ-tag", `v${o.aiceVersion}`));
      if (o.legacyTruncated) {
        const lTag = el("span", "log-flag-badge is-legacy", "Legacy 1,000-char write cap");
        lTag.title = "Historical pre-v0.9.64 error logger clipped this row at 1,000 characters at write time";
        tags.appendChild(lTag);
      }
      card.appendChild(tags);

      if (o.message) {
        const details = document.createElement("details");
        details.className = "occ-details";
        if (idx === 0) details.open = true;
        details.appendChild(el("summary", "", `Raw message / payload (${fmtInt(o.message.length)} chars)`));
        details.appendChild(el("pre", "code-block", o.message));
        card.appendChild(details);
      }
      if (Array.isArray(o.turnReplay) && o.turnReplay.length > 0) {
        const rDet = document.createElement("details");
        rDet.className = "occ-details";
        rDet.appendChild(el("summary", "", `Turn replay (${fmtInt(o.turnReplay.length)} steps)`));
        const rWrap = el("div", "replay-steps");
        o.turnReplay.forEach((step) => {
          const rCard = el("div", "replay-step");
          const sh = el("div", "replay-step-head");
          sh.appendChild(el("span", "replay-turn-num", `Turn ${step.turn ?? "?"}`));
          if (step.role) sh.appendChild(el("span", "category-tag", step.role));
          if (step.tool) sh.appendChild(el("span", "occ-tag", step.tool));
          rCard.appendChild(sh);
          if (step.summary) rCard.appendChild(el("div", "replay-summary", step.summary));
          rWrap.appendChild(rCard);
        });
        rDet.appendChild(rWrap);
        card.appendChild(rDet);
      }
      frag.appendChild(card);
    });
    els.drawerOccurrencesList.appendChild(frag);
  }

  function updateOccurrencesFooter(explicitHasMore) {
    const start = state.activeOccPageStart;
    const shown = state.activeOccurrences.length;
    const end = start + shown;
    const total = Math.max(end, state.activeTotalOccurrences);
    const rangeStr = total === 0
      ? "0 of 0"
      : `${fmtInt(start + 1)}–${fmtInt(end)} of ${fmtInt(total)}`;
    els.drawerOccCount.textContent = `Showing ${rangeStr}`;
    if (els.drawerOccPageInfo) els.drawerOccPageInfo.textContent = `Showing ${rangeStr}`;

    const remaining = Math.max(0, total - end);
    const hasMore = explicitHasMore !== undefined ? (explicitHasMore && remaining > 0) : remaining > 0;
    const hasPrev = start > 0;

    if (els.btnDrawerOccPrev) els.btnDrawerOccPrev.disabled = !hasPrev;
    if (els.btnDrawerOccNext) els.btnDrawerOccNext.disabled = !hasMore;

    if (hasMore) {
      const nextBatch = Math.min(state.activeOccLimit, remaining);
      els.btnLoadMoreOcc.disabled = false;
      els.btnLoadMoreOcc.classList.remove("is-hidden");
      els.btnLoadMoreOcc.textContent = `Load more (+${fmtInt(nextBatch)})`;
      els.drawerOccFooterMeta.textContent = `${fmtInt(remaining)} more in history`;
    } else {
      els.btnLoadMoreOcc.classList.add("is-hidden");
      els.drawerOccFooterMeta.textContent = total > 0 ? "All matching occurrences visible" : "";
    }
    els.drawerOccFooter.classList.toggle("is-hidden", !hasMore && !hasPrev);
  }

  async function reloadDrawerOccurrencesPage(newOffset) {
    if (!state.activeProblemId || state.activeOccLoadingMore) return;
    const problemId = state.activeProblemId;
    const seq = ++state.detailReqSeq;
    const targetOffset = Math.max(0, newOffset);
    state.activeOccLoadingMore = true;
    try {
      const qs = buildDetailQueryParams(targetOffset, state.activeDetailIgnoreFilters);
      const data = await apiFetchJson(`/api/problems/${encodeURIComponent(problemId)}?${qs}`);
      if (seq !== state.detailReqSeq || state.activeProblemId !== problemId) return;
      const occs = Array.isArray(data.recentOccurrences) ? data.recentOccurrences : [];
      state.activeOccPageStart = targetOffset;
      state.activeOccurrences = [...occs];
      state.activeTotalOccurrences = asNumber(data.totalOccurrences, occs.length);
      state.activeOccOffset = targetOffset + occs.length;
      clear(els.drawerOccurrencesList);
      if (occs.length === 0) {
        els.drawerOccurrencesList.appendChild(
          el("div", "muted-text", state.activeOccQuery ? "No occurrences match your search." : "No occurrences on this page.")
        );
      } else {
        appendOccurrenceCards(occs, 0);
      }
      const explicitHasMore = typeof data.hasMore === "boolean" ? data.hasMore : undefined;
      updateOccurrencesFooter(explicitHasMore);
    } catch (err) {
      toast(`Failed to load occurrences: ${err.message || err}`, "error");
    } finally {
      state.activeOccLoadingMore = false;
    }
  }

  async function handleLoadMoreOccurrences() {
    if (!state.activeProblemId || state.activeOccLoadingMore) return;
    const problemId = state.activeProblemId;
    const seq = state.detailReqSeq;
    const offset = state.activeOccOffset;
    state.activeOccLoadingMore = true;
    els.btnLoadMoreOcc.disabled = true;
    els.btnLoadMoreOcc.textContent = "Loading…";
    try {
      const qs = buildDetailQueryParams(offset, state.activeDetailIgnoreFilters);
      const data = await apiFetchJson(`/api/problems/${encodeURIComponent(problemId)}?${qs}`);
      if (seq !== state.detailReqSeq || state.activeProblemId !== problemId) return;
      const nextOccs = Array.isArray(data.recentOccurrences) ? data.recentOccurrences : [];
      if (typeof data.totalOccurrences === "number") {
        state.activeTotalOccurrences = data.totalOccurrences;
      }
      if (nextOccs.length === 0) {
        updateOccurrencesFooter(false);
        return;
      }
      const prevLen = state.activeOccurrences.length;
      state.activeOccurrences.push(...nextOccs);
      state.activeOccOffset = offset + nextOccs.length;
      appendOccurrenceCards(nextOccs, prevLen);
      const explicitHasMore = typeof data.hasMore === "boolean" ? data.hasMore : undefined;
      updateOccurrencesFooter(explicitHasMore);
    } catch (err) {
      toast(`Failed to load more occurrences: ${err.message || err}`, "error");
      updateOccurrencesFooter(undefined);
    } finally {
      state.activeOccLoadingMore = false;
    }
  }

  async function fetchBriefMarkdown(id) {
    if (state.activeBriefMd && state.activeProblemId === id) return state.activeBriefMd;
    const qs = buildActiveScopeParams(state.activeDetailIgnoreFilters).toString();
    const url = `/api/problems/${encodeURIComponent(id)}/brief.md${qs ? "?" + qs : ""}`;
    const text = await apiFetchText(url);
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
    els.projectModalScope.textContent = `Scope: ${formatVersionScope(state.filters.version)} · ${formatWindowScope(state.filters.window)} · ${state.filters.hide_ephemeral ? "hiding temp/ephemeral" : "incl. temp/ephemeral"}`;
    clear(els.projectModalBody);
    els.projectModalBody.appendChild(el("div", "muted-text", "Loading project detail…"));

    const params = new URLSearchParams();
    params.set("root", root);
    params.set("hide_ephemeral", state.filters.hide_ephemeral ? "1" : "0");
    if (state.filters.version) params.set("version", state.filters.version);
    if (state.filters.window && state.filters.window !== "all") params.set("window", state.filters.window);

    try {
      const data = await apiFetchJson(`/api/projects/detail?${params.toString()}`);
      renderProjectModal(root, data);
    } catch (err) {
      clear(els.projectModalBody);
      els.projectModalBody.appendChild(el("div", "banner banner-error", `Failed to load project detail: ${err.message || err}`));
    }
  }

  function renderProjectModal(root, data) {
    clear(els.projectModalBody);
    const ov = data.overview || {};
    const gain = data.gain || null;
    const routing = data.routing || {};
    const topCauses = Array.isArray(data.topCauses) ? data.topCauses : [];
    const problems = Array.isArray(data.problems) ? data.problems : [];

    els.projectModalTitle.textContent = projectShortName(root, ov.projectName || ov.name);

    const modalActions = el("div", "project-modal-actions");
    const viewProjLogsBtn = el("button", "btn btn-secondary btn-sm", "View all raw logs for this project →");
    viewProjLogsBtn.type = "button";
    viewProjLogsBtn.addEventListener("click", () => {
      closeProjectModal();
      state.filters.project = root;
      openLogsView({ stream: "all", clearFingerprint: true });
    });
    modalActions.appendChild(viewProjLogsBtn);
    els.projectModalBody.appendChild(modalActions);

    const ovGrid = el("div", "kv-grid");
    ovGrid.appendChild(makeKvItem("Open Problems", fmtInt(ov.openProblems)));
    ovGrid.appendChild(makeKvItem("Regressed", fmtInt(ov.regressedProblems)));
    ovGrid.appendChild(makeKvItem("Solved", fmtInt(ov.solvedProblems)));
    const callsVal = gain
      ? `${fmtInt(gain.calls)} (${fmtInt(gain.readCalls)} read / ${fmtInt(gain.writeCalls)} write)`
      : fmtInt(ov.totalCalls);
    ovGrid.appendChild(makeKvItem("Calls", callsVal));
    if (gain) {
      const rSaved = asNumber(gain.realisticSavedCl100k, 0);
      const rTax = asNumber(gain.totalSystemicTaxCl100k, 0);
      const rNet = asNumber(gain.netEndToEndTokens, ov.netSavedTokens);
      const pVerdict = String(gain.endToEndVerdict || "—");
      const pvStyle = verdictToneClass(pVerdict, rNet);
      ovGrid.appendChild(makeKvItem("Realistic Native / AICE", `${fmtTokens(gain.realisticNativeCl100k)} / ${fmtTokens(gain.realisticAiceCl100k)}`));
      ovGrid.appendChild(makeKvItem("Realistic Saved", fmtSignedTokens(rSaved), false, rSaved > 0 ? "is-good" : rSaved < 0 ? "is-danger" : ""));
      ovGrid.appendChild(makeKvItem("Systemic Overhead", fmtTokens(rTax)));
      ovGrid.appendChild(makeKvItem("Net End-to-End Delta", fmtSignedTokens(rNet), false, rNet > 0 ? "is-good" : rNet < 0 ? "is-danger" : ""));
      ovGrid.appendChild(makeKvItem("Verdict", pVerdict, false, pvStyle));
    } else {
      ovGrid.appendChild(makeKvItem("Net End-to-End Delta", fmtSignedTokens(ov.netSavedTokens)));
    }
    const actFb = asNumber(routing.actionableFallbackOps ?? routing.fallbackOps ?? ov.fallbackOps, 0);
    const expBp = asNumber(routing.expectedBypassOps, 0);
    ovGrid.appendChild(
      makeKvItem("Actionable Fallbacks", expBp > 0 ? `${fmtInt(actFb)} (${fmtInt(expBp)} expected bypasses)` : fmtInt(actFb))
    );
    els.projectModalBody.appendChild(ovGrid);

    // All recurring causes (zero hidden cap!)
    const causeSec = el("section", "drawer-section");
    causeSec.appendChild(el("h3", "", `All Recurring Causes (${fmtInt(topCauses.length)})`));
    const causeList = el("div", "mini-list");
    if (topCauses.length === 0) {
      causeList.appendChild(el("div", "muted-text", "No recurring causes recorded for this project."));
    } else {
      topCauses.forEach((c) => {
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

    // All problems (zero hidden cap!)
    const probSec = el("section", "drawer-section");
    probSec.appendChild(el("h3", "", `All Problems (${fmtInt(problems.length)})`));
    const probList = el("div", "mini-list");
    if (problems.length === 0) {
      probList.appendChild(el("div", "muted-text", "No problems recorded for this project."));
    } else {
      problems.forEach((p) => {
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
      if (newId) await openProblemDrawer(newId, { ignoreFilters: true });
    } catch (err) {
      els.manualError.textContent = `Failed to create problem: ${err.message || err}`;
      els.manualError.classList.remove("is-hidden");
    } finally {
      els.manualSubmit.disabled = false;
    }
  }

  /* ---------------- Bulk-Solve Historical Problems Modal ---------------- */

  function renderBulkSolveScopeSummary() {
    const targetVer = els.bulkSolveVersion.value.trim().replace(/^v/i, "") || state.bulkTargetVersion || "current";
    const hideEph = els.bulkSolveHideEphemeral.checked;
    const projScope = state.filters.project ? `Project ${projectShortName(state.filters.project)}` : "All projects";
    const winScope = formatWindowScope(state.filters.window);
    const ephScope = hideEph ? "excluding temp/ephemeral" : "including temp/ephemeral";
    const scopeLine = `Scope: ${projScope} · ${winScope} · ${ephScope}.`;
    const matchesPreview = targetVer === state.bulkTargetVersion && hideEph === state.filters.hide_ephemeral;
    const sharedNote = state.filters.project
      ? (matchesPreview && state.bulkSkippedSharedCount > 0
          ? ` ${fmtInt(state.bulkSkippedSharedCount)} shared cross-project fingerprint(s) also seen in other projects are skipped to prevent cross-project wipeout.`
          : " Only fingerprints exclusive to this project are archived; shared cross-project fingerprints are skipped.")
      : "";
    if (matchesPreview) {
      els.bulkSolveSummary.textContent = `${scopeLine} Exactly ${fmtInt(state.bulkEligibleCount)} open historical problem(s) prior to v${targetVer} will be archived as solved (${fmtInt(state.bulkSkippedActiveCount)} active v${targetVer}+ / post-rollout kept open).${sharedNote} Any archived problem auto-reopens as REGRESSED if it recurs.`;
    } else {
      els.bulkSolveSummary.textContent = `${scopeLine} All open historical problems strictly prior to v${targetVer} in this scope will be archived as solved (active v${targetVer}+ & post-rollout live issues stay open, and recurrences auto-reopen as REGRESSED).${sharedNote}`;
    }
  }

  function openBulkSolveModal() {
    const targetVer = state.bulkTargetVersion || state.serverVersion || state.availableVersions[0] || "";
    els.bulkSolveError.classList.add("is-hidden");
    els.bulkSolveError.textContent = "";
    els.bulkSolveVersion.value = targetVer;
    els.bulkSolveHideEphemeral.checked = state.filters.hide_ephemeral;
    els.bulkSolveNote.value = targetVer ? `Archived pre-v${targetVer} historical issues` : "Archived historical issues";
    renderBulkSolveScopeSummary();
    els.bulkSolveModal.classList.remove("is-hidden");
    els.bulkSolveConfirm.focus();
  }

  function closeBulkSolveModal() {
    els.bulkSolveModal.classList.add("is-hidden");
  }

  async function handleBulkSolveSubmit(ev) {
    ev.preventDefault();
    const beforeVersion = els.bulkSolveVersion.value.trim().replace(/^v/i, "");
    if (!beforeVersion) {
      els.bulkSolveError.textContent = "Please enter a target version (e.g. 0.9.62).";
      els.bulkSolveError.classList.remove("is-hidden");
      return;
    }
    els.bulkSolveError.classList.add("is-hidden");
    els.bulkSolveConfirm.disabled = true;
    try {
      const payload = {
        beforeVersion,
        hideEphemeral: els.bulkSolveHideEphemeral.checked,
        project: state.filters.project || null,
        window: state.filters.window || "all",
        note: els.bulkSolveNote.value.trim(),
      };
      const res = await apiFetchJson("/api/problems/bulk-solve", {
        method: "POST",
        body: JSON.stringify(payload),
      });
      closeBulkSolveModal();
      const solved = asNumber(res.solvedCount, 0);
      const skipped = asNumber(res.skippedActiveCount, 0);
      const skippedShared = asNumber(res.skippedSharedCrossProjectCount, 0);
      const sharedToast = skippedShared > 0 ? `, ${fmtInt(skippedShared)} shared cross-project skipped` : "";
      toast(
        `Archived ${fmtInt(solved)} pre-v${beforeVersion} problem${solved === 1 ? "" : "s"} (${fmtInt(skipped)} active kept open${sharedToast}).`,
        "success"
      );
      state.statsLoaded = false;
      await loadProblems();
    } catch (err) {
      els.bulkSolveError.textContent = `Archive failed: ${err.message || err}`;
      els.bulkSolveError.classList.remove("is-hidden");
    } finally {
      els.bulkSolveConfirm.disabled = false;
    }
  }

  /* ---------------- Telemetry & Gain Tab ---------------- */

  function verdictToneClass(verdictStr, netSaved) {
    const v = String(verdictStr || "").toUpperCase();
    if (v.includes("CONSUM") || asNumber(netSaved, 0) < 0) return "is-danger";
    if (v.includes("OUTLIER-SKEWED") || v.includes("MAJORITY LOSING")) return "is-danger";
    if (v.includes("HIGH SPLICE ERR")) return "is-warn";
    if (v.includes("REDUC")) return "is-good";
    return "";
  }

  function renderLegacyMixBanner(data) {
    const warn = data && typeof data.legacyMixWarning === "string" ? data.legacyMixWarning.trim() : "";
    clear(els.statsLegacyMixBanner);
    if (!warn) {
      els.statsLegacyMixBanner.classList.add("is-hidden");
      return;
    }
    const textWrap = el("span", "", `Legacy Era Mix Warning: ${warn}`);
    els.statsLegacyMixBanner.appendChild(textWrap);
    const actions = el("div", "banner-warn-actions");
    const latestVer = state.availableVersions[0] || state.serverVersion;
    if (latestVer && state.filters.version !== latestVer) {
      const verBtn = el("button", "btn btn-secondary btn-sm", `Filter v${latestVer}`);
      verBtn.type = "button";
      verBtn.addEventListener("click", () => {
        state.filters.version = latestVer;
        state.problemsDirty = true;
        syncUrlFromFilters();
        applyFiltersToControls();
        loadStats();
      });
      actions.appendChild(verBtn);
    }
    if (state.filters.window !== "7d") {
      const winBtn = el("button", "btn btn-secondary btn-sm", "Last 7d");
      winBtn.type = "button";
      winBtn.addEventListener("click", () => {
        state.filters.window = "7d";
        state.problemsDirty = true;
        syncUrlFromFilters();
        applyFiltersToControls();
        loadStats();
      });
      actions.appendChild(winBtn);
    }
    if (actions.childNodes.length > 0) els.statsLegacyMixBanner.appendChild(actions);
    els.statsLegacyMixBanner.classList.remove("is-hidden");
  }

  async function loadStats() {
    const seq = ++state.statsReqSeq;
    syncUrlFromFilters();
    applyFiltersToControls();
    els.statsLoading.classList.remove("is-hidden");
    els.statsContent.classList.add("is-hidden");
    const params = new URLSearchParams();
    params.set("hide_ephemeral", state.filters.hide_ephemeral ? "1" : "0");
    if (state.filters.project) params.set("project", state.filters.project);
    if (state.filters.version) params.set("version", state.filters.version);
    if (state.filters.window && state.filters.window !== "all") params.set("window", state.filters.window);
    els.statsScopeNote.textContent = `Scope: ${statsScopeLabel()}`;
    try {
      const data = await apiFetchJson(`/api/stats?${params.toString()}`);
      if (seq !== state.statsReqSeq) return;
      showGlobalError("");
      state.statsLoaded = true;
      if (Array.isArray(data.availableVersions)) {
        syncVersionSelectors(data.availableVersions);
      }
      if (Array.isArray(data.projects)) {
        syncProjectSelectors(data.projects);
      }
      renderStats(data);
      els.statsContent.classList.remove("is-hidden");
    } catch (err) {
      if (seq !== state.statsReqSeq) return;
      showGlobalError(`Failed to load telemetry stats: ${err.message || err}`);
    } finally {
      if (seq === state.statsReqSeq) {
        els.statsLoading.classList.add("is-hidden");
      }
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

  function renderByCommandTable(rows, totalOperations) {
    clear(els.statsByCommandTbody);
    const list = Array.isArray(rows) ? rows.filter((r) => asNumber(r && r.calls, 0) > 0) : [];
    if (list.length === 0) {
      els.statsByCommandMeta.textContent = "No command calls in active scope";
      const tr = document.createElement("tr");
      const td = el("td", "muted-text", "No command operations recorded in this scope.");
      td.colSpan = 8;
      tr.appendChild(td);
      els.statsByCommandTbody.appendChild(tr);
      return;
    }

    let totCalls = 0;
    let totNative = 0;
    let totAice = 0;
    let totDelta = 0;
    let totWins = 0;
    let totErrs = 0;

    list.forEach((r) => {
      const calls = asNumber(r.calls, 0);
      const rNat = asNumber(r.realisticNativeCl100k, 0);
      const rAice = asNumber(r.aiceCl100k, 0);
      const rDelta = asNumber(r.netDeltaCl100k, rNat - rAice);
      const winPct = asNumber(r.winPct, 0);
      const errPct = asNumber(r.errPct, 0);
      const deltaPct = asNumber(r.deltaPct, 0);

      totCalls += calls;
      totNative += rNat;
      totAice += rAice;
      totDelta += rDelta;
      totWins += asNumber(r.winCalls, 0);
      totErrs += asNumber(r.errorCalls, 0);

      const tr = document.createElement("tr");
      tr.appendChild(el("td", "mono", String(r.command || "other")));
      tr.appendChild(el("td", "num", fmtInt(calls)));
      tr.appendChild(el("td", `num${winPct < 50 ? " is-warn" : " is-pos"}`, fmtPct(winPct)));
      tr.appendChild(el("td", `num${errPct > 5 ? " is-neg" : ""}`, fmtPct(errPct)));
      tr.appendChild(el("td", "num", fmtTokens(rNat)));
      tr.appendChild(el("td", "num", fmtTokens(rAice)));
      tr.appendChild(el("td", `num${rDelta > 0 ? " is-pos" : rDelta < 0 ? " is-neg" : ""}`, fmtSignedTokens(rDelta)));
      tr.appendChild(el("td", `num${deltaPct > 0 ? " is-pos" : deltaPct < 0 ? " is-neg" : ""}`, fmtPct(deltaPct)));
      els.statsByCommandTbody.appendChild(tr);
    });

    const totWinPct = totCalls > 0 ? (totWins * 100) / totCalls : 0;
    const totErrPct = totCalls > 0 ? (totErrs * 100) / totCalls : 0;
    const totDeltaPct = totNative > 0 ? (totDelta * 100) / totNative : 0;
    const totalRow = document.createElement("tr");
    totalRow.className = "is-total";
    totalRow.appendChild(el("td", "mono", "Total (SUM)"));
    totalRow.appendChild(el("td", "num", fmtInt(totCalls)));
    totalRow.appendChild(el("td", "num", fmtPct(totWinPct)));
    totalRow.appendChild(el("td", `num${totErrPct > 5 ? " is-neg" : ""}`, fmtPct(totErrPct)));
    totalRow.appendChild(el("td", "num", fmtTokens(totNative)));
    totalRow.appendChild(el("td", "num", fmtTokens(totAice)));
    totalRow.appendChild(el("td", `num${totDelta > 0 ? " is-pos" : totDelta < 0 ? " is-neg" : ""}`, fmtSignedTokens(totDelta)));
    totalRow.appendChild(el("td", `num${totDeltaPct > 0 ? " is-pos" : totDeltaPct < 0 ? " is-neg" : ""}`, fmtPct(totDeltaPct)));
    els.statsByCommandTbody.appendChild(totalRow);
    const baseOps = asNumber(totalOperations, NaN);
    const unmatchedErrs = Number.isFinite(baseOps) && totCalls > baseOps ? totCalls - baseOps : 0;
    const callsSummary = unmatchedErrs > 0
      ? `${fmtInt(totCalls)} total calls (includes +${fmtInt(unmatchedErrs)} unmatched error rows)`
      : `${fmtInt(totCalls)} total calls`;
    els.statsByCommandMeta.textContent = `${callsSummary} · SUM(commands) = ${fmtTokens(totNative)} native − ${fmtTokens(totAice)} AICE = ${fmtSignedTokens(totDelta)}`;
  }

  function renderRoutingCard(routing) {
    clear(els.statsRoutingBody);
    clear(els.statsRoutingReasons);
    if (!routing || typeof routing !== "object") {
      els.statsRoutingMeta.textContent = "";
      els.statsRoutingBody.appendChild(el("div", "muted-text", "No routing metrics available."));
      return;
    }
    const directOps = asNumber(routing.directOps, 0);
    const hookRoutedOps = asNumber(routing.hookRoutedOps, 0);
    const hookBlockedOps = asNumber(routing.hookBlockedOps, 0);
    const actionableOps = asNumber(routing.actionableFallbackOps ?? routing.fallbackOps, 0);
    const expectedBypassOps = asNumber(routing.expectedBypassOps, 0);
    const totalFallbackOps = asNumber(routing.totalFallbackOps, actionableOps + expectedBypassOps);
    const actionablePct = asNumber(routing.actionableFallbackPct ?? routing.fallbackPct, 0);
    const directPct = asNumber(routing.directPct, 0);
    const nonVolPct = asNumber(routing.nonVoluntaryPct, 0);
    const winStartMs = parseTimestampMs(routing.routingWindowStartMs);

    els.statsRoutingMeta.textContent = winStartMs > 0
      ? `Aligned routing window since ${fmtDateUtc(winStartMs)}`
      : "Aligned routing ledger window";

    const fbStatus = actionablePct > 15 ? "is-danger" : actionablePct > 5 ? "is-warn" : "is-good";
    els.statsRoutingBody.appendChild(makeKvItem("Direct AICE Ops", `${fmtInt(directOps)} (${fmtPct(directPct)})`));
    els.statsRoutingBody.appendChild(makeKvItem("Hook-Routed Ops", `${fmtInt(hookRoutedOps)} (${fmtPct(nonVolPct)} non-vol)`));
    els.statsRoutingBody.appendChild(makeKvItem("Hook-Blocked Ops", fmtInt(hookBlockedOps)));
    els.statsRoutingBody.appendChild(
      makeKvItem("Actionable Fallbacks", `${fmtInt(actionableOps)} (${fmtPct(actionablePct)})`, false, fbStatus)
    );
    els.statsRoutingBody.appendChild(makeKvItem("Expected / Configured Bypasses", fmtInt(expectedBypassOps)));
    els.statsRoutingBody.appendChild(makeKvItem("Total Fallback Events", fmtInt(totalFallbackOps)));

    const actMap = routing.actionableFallbackReasons && typeof routing.actionableFallbackReasons === "object"
      ? Object.entries(routing.actionableFallbackReasons).filter(([, c]) => asNumber(c, 0) > 0)
      : [];
    const expMap = routing.expectedBypassReasons && typeof routing.expectedBypassReasons === "object"
      ? Object.entries(routing.expectedBypassReasons).filter(([, c]) => asNumber(c, 0) > 0)
      : [];

    const actBlock = el("div", "routing-subblock");
    actBlock.appendChild(el("div", "routing-subhead is-actionable", `Actionable Fallback Reasons (${fmtInt(actionableOps)})`));
    const actList = el("div", "routing-reason-list");
    if (actMap.length === 0) {
      actList.appendChild(el("span", "muted-text", "None in active scope"));
    } else {
      actMap.sort((a, b) => asNumber(b[1], 0) - asNumber(a[1], 0)).forEach(([reason, count]) => {
        const chip = el("span", "routing-reason-chip is-actionable");
        chip.appendChild(el("span", "", reason));
        chip.appendChild(el("strong", "", fmtInt(count)));
        actList.appendChild(chip);
      });
    }
    actBlock.appendChild(actList);
    els.statsRoutingReasons.appendChild(actBlock);

    const expBlock = el("div", "routing-subblock");
    expBlock.appendChild(el("div", "routing-subhead", `Expected / Configured Bypasses (${fmtInt(expectedBypassOps)})`));
    const expList = el("div", "routing-reason-list");
    if (expMap.length === 0) {
      expList.appendChild(el("span", "muted-text", "None in active scope"));
    } else {
      expMap.sort((a, b) => asNumber(b[1], 0) - asNumber(a[1], 0)).forEach(([reason, count]) => {
        const chip = el("span", "routing-reason-chip");
        chip.appendChild(el("span", "", reason));
        chip.appendChild(el("strong", "", fmtInt(count)));
        expList.appendChild(chip);
      });
    }
    expBlock.appendChild(expList);
    els.statsRoutingReasons.appendChild(expBlock);
  }

  function renderHonestDistribution(data, gain) {
    const hd = data.honestDistribution
      || data.honest_distribution
      || (gain && (gain.honestDistribution || gain.honest_distribution))
      || null;

    els.statsHonestCard.classList.remove("is-danger", "is-warn", "is-healthy");
    els.statsHonestVerdict.className = "honest-badge is-hidden";
    els.statsHonestCallout.className = "honest-callout is-hidden";
    els.statsHonestCallout.textContent = "";
    els.statsHonestBarWrap.classList.add("is-hidden");
    clear(els.statsHonestBody);

    if (!hd || typeof hd !== "object") {
      els.statsHonestMeta.textContent = "Rule 12 anti-illusion distribution";
      els.statsHonestBody.appendChild(
        el("div", "muted-text", "Honest per-call distribution metrics unavailable for this snapshot.")
      );
      return;
    }

    const totalCalls = asNumber(hd.totalCalls ?? hd.total_calls, 0);
    const p50 = asNumber(hd.medianDeltaCl100k ?? hd.median_delta_cl100k, NaN);
    const p75 = asNumber(hd.p75DeltaCl100k ?? hd.p75_delta_cl100k, NaN);
    const losingCount = asNumber(hd.losingCallsCount ?? hd.losing_calls_count, 0);
    const losingPct = asNumber(hd.losingCallsPct ?? hd.losing_calls_pct, NaN);
    const neutralCount = asNumber(hd.neutralCallsCount ?? hd.neutral_calls_count, 0);
    const winningCount = Math.max(0, totalCalls - losingCount - neutralCount);
    const winPct = totalCalls > 0 ? (winningCount * 100) / totalCalls : 0;
    const neutralPct = totalCalls > 0 ? (neutralCount * 100) / totalCalls : 0;
    const slicedCalls = asNumber(hd.slicedReadCalls ?? hd.sliced_read_calls, 0);
    const slicedWinPct = asNumber(hd.slicedReadWinPct ?? hd.sliced_read_win_pct, NaN);
    const slicedLosingCalls = asNumber(hd.slicedReadLosingCalls ?? hd.sliced_read_losing_calls, 0);
    const slicedMedOverhead = asNumber(hd.slicedReadMedianOverheadCl100k ?? hd.sliced_read_median_overhead_cl100k, 0);
    const writeCalls = asNumber(hd.writeCalls ?? hd.write_calls, 0);
    const writeWinPct = asNumber(hd.writeWinPct ?? hd.write_win_pct, NaN);
    const mcpCalls = asNumber(hd.mcpCalls ?? hd.mcp_calls, 0);
    const cliCalls = asNumber(hd.cliCalls ?? hd.cli_calls, 0);
    const outlierSharePct = asNumber(hd.top50OutlierSharePct ?? hd.top50_outlier_share_pct, NaN);

    const scopeText = statsScopeLabel();
    els.statsHonestMeta.textContent = totalCalls > 0
      ? `Rule 12 · ${fmtInt(totalCalls)} calls · ${scopeText}`
      : `Rule 12 · ${scopeText}`;

    const surfaceTotal = mcpCalls + cliCalls;
    const mcpPct = surfaceTotal > 0 ? (mcpCalls * 100) / surfaceTotal : 0;
    const cliPct = surfaceTotal > 0 ? (cliCalls * 100) / surfaceTotal : 0;

    const gainVerdictUpper = String((gain && gain.endToEndVerdict) || "").toUpperCase();
    const isOutlierSkewed = gainVerdictUpper.includes("OUTLIER-SKEWED") || gainVerdictUpper.includes("MAJORITY LOSING");
    const isHighSpliceWarn = gainVerdictUpper.includes("HIGH SPLICE ERR");
    const isConsuming = gainVerdictUpper.includes("CONSUM");
    const spliceErrPct = asNumber(gain && (gain.spliceErrorRatePct ?? gain.errorRatePct), 0);

    const isDanger = totalCalls > 0 && (
      isOutlierSkewed
      || isConsuming
      || (Number.isFinite(losingPct) && losingPct >= 50)
      || (Number.isFinite(p50) && p50 < 0)
    );
    const isWarn = totalCalls > 0 && !isDanger && (
      (Number.isFinite(p50) && p50 <= 0)
      || (Number.isFinite(losingPct) && losingPct >= 30)
      || (Number.isFinite(outlierSharePct) && outlierSharePct >= 75)
    );

    if (totalCalls === 0) {
      els.statsHonestVerdict.textContent = "NO CALLS IN SCOPE";
      els.statsHonestVerdict.className = "honest-badge is-neutral";
    } else if (isOutlierSkewed) {
      els.statsHonestCard.classList.add("is-danger");
      els.statsHonestVerdict.textContent = "OUTLIER-SKEWED (MAJORITY LOSING)";
      els.statsHonestVerdict.className = "honest-badge is-danger";
      els.statsHonestCallout.textContent = `Aggregate net delta is positive, but median call delta is ${fmtSignedTokens(p50)} tok and ${fmtPct(losingPct)} of calls lost tokens (rs < 0). Top 50 calls drive ${fmtPct(outlierSharePct)} of gross savings.`;
      els.statsHonestCallout.className = "honest-callout is-danger";
    } else if (isDanger) {
      els.statsHonestCard.classList.add("is-danger");
      els.statsHonestVerdict.textContent = isConsuming
        ? "TOKEN-CONSUMING"
        : Number.isFinite(losingPct) && losingPct >= 50
          ? "MAJORITY LOSING (≥50%)"
          : "NEGATIVE MEDIAN (p50 < 0)";
      els.statsHonestVerdict.className = "honest-badge is-danger";
      els.statsHonestCallout.textContent = `Median call delta is ${fmtSignedTokens(p50)} tok and ${fmtPct(losingPct)} of calls lost tokens (rs < 0). Do not rely on gross averages alone.`;
      els.statsHonestCallout.className = "honest-callout is-danger";
    } else if (isWarn) {
      els.statsHonestCard.classList.add("is-warn");
      els.statsHonestVerdict.textContent = Number.isFinite(p50) && p50 <= 0
        ? "NON-POSITIVE MEDIAN (p50 ≤ 0)"
        : "OUTLIER-SKEWED";
      els.statsHonestVerdict.className = "honest-badge is-warn";
      els.statsHonestCallout.textContent = `Watch distribution skew: median p50 is ${fmtSignedTokens(p50)} tok, ${fmtPct(losingPct)} losing calls, top 50 calls = ${fmtPct(outlierSharePct)} of gross savings.`;
      els.statsHonestCallout.className = "honest-callout is-warn";
    } else if (isHighSpliceWarn) {
      els.statsHonestCard.classList.add("is-warn");
      els.statsHonestVerdict.textContent = "PER-CALL OK · HIGH SPLICE ERR";
      els.statsHonestVerdict.className = "honest-badge is-warn";
      els.statsHonestCallout.textContent = `Per-call savings are healthy (median ${fmtSignedTokens(p50)} tok), while overall verdict is NET-POSITIVE (HIGH SPLICE ERR) due to ${fmtPct(spliceErrPct)} splice error rate (> 5.0%) in this scope.`;
      els.statsHonestCallout.className = "honest-callout is-warn";
    } else if (Number.isFinite(p50) || Number.isFinite(losingPct)) {
      els.statsHonestCard.classList.add("is-healthy");
      els.statsHonestVerdict.textContent = "DISTRIBUTION HEALTHY";
      els.statsHonestVerdict.className = "honest-badge is-healthy";
    }

    if (totalCalls > 0 && Number.isFinite(losingPct)) {
      els.statsHonestWinLabel.textContent = `Winning: ${fmtPct(winPct)} (${fmtInt(winningCount)})`;
      els.statsHonestNeutralLabel.textContent = `Neutral (0 tok): ${fmtPct(neutralPct)} (${fmtInt(neutralCount)})`;
      els.statsHonestLossLabel.textContent = `Losing (rs < 0): ${fmtPct(losingPct)} (${fmtInt(losingCount)})`;
      els.statsHonestNeutralBar.dataset.level = pctLevel(neutralPct);
      els.statsHonestLossBar.dataset.level = pctLevel(losingPct);
      els.statsHonestBarWrap.classList.remove("is-hidden");
    }

    const p50Status = Number.isFinite(p50) ? (p50 < 0 ? "is-danger" : p50 === 0 ? "is-warn" : "is-good") : "";
    const p75Status = Number.isFinite(p75) ? (p75 < 0 ? "is-danger" : p75 === 0 ? "is-warn" : "is-good") : "";
    const lossStatus = Number.isFinite(losingPct) ? (losingPct >= 50 ? "is-danger" : losingPct >= 30 ? "is-warn" : "is-good") : "";
    const slicedStatus = slicedCalls > 0 && Number.isFinite(slicedWinPct)
      ? (slicedWinPct < 50 ? "is-danger" : slicedWinPct < 70 ? "is-warn" : "is-good")
      : "";
    const writeStatus = writeCalls > 0 && Number.isFinite(writeWinPct)
      ? (writeWinPct < 50 ? "is-danger" : writeWinPct < 70 ? "is-warn" : "is-good")
      : "";
    const outlierStatus = Number.isFinite(outlierSharePct)
      ? (outlierSharePct >= 80 ? "is-danger" : outlierSharePct >= 60 ? "is-warn" : "")
      : "";

    els.statsHonestBody.appendChild(makeKvItem("Median Delta (p50)", `${fmtSignedTokens(p50)} tok`, false, p50Status));
    els.statsHonestBody.appendChild(makeKvItem("p75 Delta", `${fmtSignedTokens(p75)} tok`, false, p75Status));
    els.statsHonestBody.appendChild(
      makeKvItem("% Calls Losing Tokens (rs < 0)", `${fmtPct(losingPct)} (${fmtInt(losingCount)} calls)`, false, lossStatus)
    );
    els.statsHonestBody.appendChild(
      makeKvItem("Neutral Calls (0 tok)", `${fmtPct(neutralPct)} (${fmtInt(neutralCount)} calls · ${fmtInt(winningCount)} winning)`, false, "")
    );
    const slicedDetail = slicedCalls > 0
      ? (slicedLosingCalls > 0
        ? `${fmtPct(slicedWinPct)} (${fmtInt(slicedCalls)} calls · ${fmtInt(slicedLosingCalls)} losing, med +${fmtTokens(slicedMedOverhead)}t)`
        : `${fmtPct(slicedWinPct)} (${fmtInt(slicedCalls)} calls)`)
      : "— (0 calls)";
    els.statsHonestBody.appendChild(
      makeKvItem("Sliced Read Win%", slicedDetail, false, slicedStatus)
    );
    els.statsHonestBody.appendChild(
      makeKvItem(
        "Write Win%",
        writeCalls > 0 ? `${fmtPct(writeWinPct)} (${fmtInt(writeCalls)} calls)` : "— (0 calls)",
        false,
        writeStatus
      )
    );
    els.statsHonestBody.appendChild(
      makeKvItem(
        "MCP vs CLI Split",
        surfaceTotal > 0
          ? `MCP ${fmtInt(mcpCalls)} (${fmtPct(mcpPct)}) / CLI ${fmtInt(cliCalls)} (${fmtPct(cliPct)})`
          : "0 MCP / 0 CLI",
        false,
        ""
      )
    );
    els.statsHonestBody.appendChild(
      makeKvItem(
        "Outlier Concentration",
        `Top 50 calls = ${fmtPct(outlierSharePct)} of gross savings`,
        false,
        outlierStatus
      )
    );
  }

  function renderStats(data) {
    const gain = data.globalGain || {};
    const routing = data.routing || {};
    const pCounts = data.problemCounts || {};
    const topCats = Array.isArray(data.topCategories) ? data.topCategories : [];
    const anomalies = Array.isArray(data.anomalies) ? data.anomalies : [];
    const projects = Array.isArray(data.projects) ? data.projects : [];

    state.lastCounts = pCounts;
    updateTopbarBadges(pCounts);
    renderHistoryCoverage(data.historyCoverage || data.history_coverage, els.statsHistoryBanner, pCounts, data.ephemeralExcluded);
    updateEphemeralToggleLabel(els.statsToggleHideEphemeralLabel, data.ephemeralExcluded);
    renderLegacyMixBanner(data);
    if (data.systemHealth !== undefined || data.system_health !== undefined) {
      renderSystemHealth(data.systemHealth ?? data.system_health);
    }

    // Reconciled additive economics fields
    const totalOps = asNumber(gain.totalOperations ?? gain.totalOps ?? gain.ops, 0);
    const realNative = asNumber(gain.totalRealisticNativeCl100k, 0);
    const realAice = asNumber(gain.totalRealisticAiceCl100k ?? gain.aiceCl100k, 0);
    const realSaved = asNumber(gain.totalRealisticSavedCl100k, realNative - realAice);
    const realSavedPct = asNumber(gain.realisticSavedCl100kPct, realNative > 0 ? (realSaved * 100) / realNative : 0);
    const measuredTax = asNumber(gain.measuredSystemicTaxCl100k, 0);
    const modeledTax = asNumber(gain.modeledReplayTaxCl100k, 0);
    const totalTax = asNumber(gain.totalSystemicTaxCl100k, measuredTax + modeledTax);
    const netSaved = asNumber(gain.netEndToEndSavedCl100k, realSaved - totalTax);

    // KPI strip
    clear(els.statsKpiStrip);
    const errRate = gain.spliceErrorRatePct ?? gain.errorRatePct ?? gain.errorRate;
    const actionableFb = asNumber(routing.actionableFallbackOps ?? routing.fallbackOps, 0);
    const expectedBp = asNumber(routing.expectedBypassOps, 0);
    const fbRate = routing.actionableFallbackPct ?? routing.fallbackPct ?? routing.fallbackRatePct;
    const routingTotal = asNumber(routing.directOps, 0) + asNumber(routing.hookRoutedOps, 0) + asNumber(routing.hookBlockedOps, 0) + actionableFb;
    const verdictStr = gain.endToEndVerdict ? String(gain.endToEndVerdict) : "";
    const verdictUpper = verdictStr.toUpperCase();
    const isOutlierSkewed = verdictUpper.includes("OUTLIER-SKEWED") || verdictUpper.includes("MAJORITY LOSING");
    const isHighSpliceWarn = verdictUpper.includes("HIGH SPLICE ERR");
    const isConsuming = verdictUpper.includes("CONSUM");
    const isReducing = verdictUpper.includes("REDUC") && !isOutlierSkewed;
    const errRateNum = asNumber(errRate, 0);
    const cwNetNum = asNumber(gain.costWeightedNetDeltaCl100k, 1);

    const hd = data.honestDistribution || data.honest_distribution || (gain && (gain.honestDistribution || gain.honest_distribution)) || null;
    const hdLosingPct = hd ? asNumber(hd.losingCallsPct ?? hd.losing_calls_pct, 0) : 0;
    const hdP50 = hd ? asNumber(hd.medianDeltaCl100k ?? hd.median_delta_cl100k, 0) : 0;
    const isMajorityLosing = hd && asNumber(hd.totalCalls ?? hd.total_calls, 0) > 0 && (hdLosingPct >= 50 || hdP50 < 0);
    const directSub = `Direct: ${fmtSignedTokens(realSaved)} (${fmtPct(realSavedPct)}) − Overhead: ${fmtTokens(totalTax)}`;
    let savedSub = directSub;
    if (isOutlierSkewed) {
      savedSub = `Verdict: OUTLIER-SKEWED (MAJORITY LOSING) · ${directSub}`;
    } else if (isHighSpliceWarn) {
      const mlNote = isMajorityLosing ? "; majority losing" : "";
      savedSub = `Verdict: NET-POSITIVE (HIGH SPLICE ERR: ${fmtPct(errRateNum)} > 5.0%${mlNote}) · ${directSub}`;
    } else if (isConsuming && netSaved > 0 && cwNetNum <= 0) {
      savedSub = `Verdict: TOKEN-CONSUMING (cost-weighted net ${fmtSignedTokens(cwNetNum)})`;
    } else if (verdictStr) {
      savedSub = `Verdict: ${verdictStr} · ${directSub}`;
    }

    const savedKpiCls = (isConsuming || netSaved < 0)
      ? "kpi-regressed"
      : (isOutlierSkewed || isHighSpliceWarn)
        ? "kpi-open"
        : isReducing
          ? "kpi-solved"
          : "";

    const kpis = [
      { label: "Net End-to-End Saved", val: fmtSignedTokens(netSaved), sub: savedSub, cls: savedKpiCls },
      { label: "Total Operations", val: fmtInt(totalOps), sub: `${fmtInt(pCounts.open ?? 0)} open · ${fmtInt(pCounts.regressed ?? 0)} regressed`, cls: "" },
      { label: "Splice Error Rate", val: errRate !== undefined ? fmtPct(errRate) : "—", sub: `${fmtInt(pCounts.errors ?? 0)} error clusters`, cls: errRateNum > 5.0 ? "kpi-open" : "" },
      {
        label: "Actionable Fallback Rate",
        val: fbRate !== undefined ? fmtPct(fbRate) : fmtInt(actionableFb),
        sub: `${fmtInt(actionableFb)} actionable / ${fmtInt(routingTotal)} routed · ${fmtInt(expectedBp)} expected bypasses`,
        cls: "kpi-repeating",
      },
    ];
    kpis.forEach((k) => {
      const card = el("div", `kpi-card is-static ${k.cls}`);
      card.appendChild(el("span", "kpi-label", k.label));
      card.appendChild(el("span", "kpi-value", k.val));
      card.appendChild(el("span", "kpi-sub", k.sub));
      els.statsKpiStrip.appendChild(card);
    });

    // Left Card: Token Savings & Operations (unified verdict + exact additive math!)
    els.statsGainCard.classList.remove("card-gain-danger", "card-gain-warn", "card-gain-healthy");
    if (verdictStr) {
      els.statsGainVerdict.textContent = verdictStr;
      if (isConsuming || isOutlierSkewed) {
        els.statsGainVerdict.className = "honest-badge is-danger";
        els.statsGainCard.classList.add("card-gain-danger");
      } else if (isHighSpliceWarn) {
        els.statsGainVerdict.className = "honest-badge is-warn";
        els.statsGainCard.classList.add("card-gain-warn");
      } else if (isReducing) {
        els.statsGainVerdict.className = "honest-badge is-healthy";
        els.statsGainCard.classList.add("card-gain-healthy");
      } else {
        els.statsGainVerdict.className = "honest-badge is-neutral";
      }
    } else {
      els.statsGainVerdict.className = "honest-badge is-hidden";
      els.statsGainVerdict.textContent = "";
    }
    els.statsGainMeta.textContent = `Scope: ${statsScopeLabel()}`;
    els.statsGainReconcile.textContent = `Reconciled: ${fmtTokens(realNative)} Native − ${fmtTokens(realAice)} AICE = ${fmtSignedTokens(realSaved)} Direct; ${fmtSignedTokens(realSaved)} − ${fmtTokens(totalTax)} Overhead = ${fmtSignedTokens(netSaved)} Net`;
    els.statsGainReconcile.classList.remove("is-hidden");

    clear(els.statsGainBody);
    const verdictKvClass = verdictToneClass(verdictStr, netSaved);
    const curatedGain = [
      ["Realistic Native", fmtTokens(realNative), ""],
      ["AICE Total (incl. write wire)", fmtTokens(realAice), ""],
      ["Direct Token Delta (Realistic Saved)", `${fmtSignedTokens(realSaved)} (${fmtPct(realSavedPct)})`, realSaved > 0 ? "is-good" : realSaved < 0 ? "is-danger" : ""],
      ["Systemic Overhead (Total)", fmtTokens(totalTax), ""],
      ["Measured Overhead", fmtTokens(measuredTax), ""],
      ["Modeled 0.1× Replay", fmtTokens(modeledTax), ""],
      ["Net End-to-End Delta", fmtSignedTokens(netSaved), netSaved < 0 ? "is-danger" : (isOutlierSkewed || isHighSpliceWarn || isMajorityLosing) ? "is-warn" : netSaved > 0 ? "is-good" : ""],
      ["End-to-End Verdict", verdictStr || "—", verdictKvClass],
      ["Total Operations", `${fmtInt(totalOps)} (${fmtInt(gain.readOperations)} read / ${fmtInt(gain.writeOperations)} write)`, ""],
      ["Truncated Calls", fmtInt(gain.truncatedCalls), ""],
      ["Repeat Read / Overhead Calls", `${fmtInt(gain.repeatReadCalls)} / ${fmtInt(gain.overheadOperations ?? gain.overheadCalls)}`, ""],
      ["Turn Efficiency / Est. Saved", `${gain.turnEfficiencyVerdict || "—"} (${fmtInt(gain.estimatedTurnsSaved)} turns)`, ""],
    ];
    curatedGain.forEach(([k, v, cls]) => els.statsGainBody.appendChild(makeKvItem(k, v, false, cls)));

    const oldRaw = els.statsGainBody.parentElement && els.statsGainBody.parentElement.querySelector(".raw-details");
    if (oldRaw) oldRaw.remove();
    if (els.statsGainBody.parentElement) {
      const details = document.createElement("details");
      details.className = "raw-details";
      details.appendChild(el("summary", "", "Show raw gain diagnostics"));
      const rawGrid = el("div", "kv-grid");
      renderKvObject(rawGrid, gain, "No global gain metrics available.");
      details.appendChild(rawGrid);
      els.statsGainBody.parentElement.appendChild(details);
    }

    renderHonestDistribution(data, gain);
    renderByCommandTable(gain.byCommand, totalOps);
    renderRoutingCard(routing);

    // All Categories (zero hidden 10-item cap!)
    const totalCats = Math.max(topCats.length, asNumber(data.totalCategories, topCats.length));
    if (els.statsCategoriesMeta) {
      els.statsCategoriesMeta.textContent = `Showing ${fmtInt(topCats.length)} of ${fmtInt(totalCats)} categories · Click to filter`;
    }
    clear(els.statsCategoriesBody);
    if (topCats.length === 0) {
      els.statsCategoriesBody.appendChild(el("div", "muted-text", "No recurring categories recorded."));
    } else {
      const maxCat = Math.max(1, ...topCats.map((c) => asNumber(c.count ?? c.occurrences, 0)));
      topCats.forEach((c) => {
        const name = c.category || c.name || "unknown";
        const count = asNumber(c.count ?? c.occurrences, 0);
        const btn = el("button", "bar-item");
        btn.type = "button";
        const top = el("div", "bar-item-top");
        const dMeta = detectorMeta(name);
        top.appendChild(el("span", "mono", dMeta ? `${dMeta.label} (${name})` : name));
        top.appendChild(el("strong", "", `${fmtInt(count)}×`));
        btn.appendChild(top);
        const track = el("div", "bar-track");
        const fill = el("div", "bar-fill");
        fill.dataset.level = barLevel(count, maxCat);
        track.appendChild(fill);
        btn.appendChild(track);
        btn.addEventListener("click", () => {
          state.filters.tab = "problems";
          state.filters.category = name;
          state.filters.q = "";
          state.filters.status = "all";
          state.filters.kind = "all";
          state.filters.regressed = false;
          state.filters.repeating = false;
          state.filters.surface = "";
          state.filters.operation = "";
          state.filters.agent = "";
          loadProblems();
        });
        els.statsCategoriesBody.appendChild(btn);
      });
    }

    // All Anomalies (zero hidden 12-item cap!)
    const totalAnom = Math.max(anomalies.length, asNumber(data.totalAnomalies, anomalies.length));
    els.statsAnomaliesMeta.textContent = `Showing ${fmtInt(anomalies.length)} of ${fmtInt(totalAnom)} anomalies`;
    clear(els.statsAnomaliesBody);
    if (anomalies.length === 0) {
      els.statsAnomaliesBody.appendChild(el("div", "muted-text", "No unclassified session anomalies detected."));
    } else {
      anomalies.forEach((a) => {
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
          if (a.aiceVersion) parts.push(`v${a.aiceVersion}`);
          if (a.timestampMs) parts.push(fmtDateUtc(a.timestampMs));
          if (parts.length) item.appendChild(el("div", "anomaly-meta", parts.join(" · ")));
        }
        els.statsAnomaliesBody.appendChild(item);
      });
    }

    // Per-project table (ZERO hidden PROJECT_CAP — ALL projects rendered!)
    clear(els.statsProjectsTbody);
    els.btnStatsShowAllProjects.classList.add("is-hidden");
    if (projects.length === 0) {
      els.statsProjectsMeta.textContent = "No projects recorded.";
      const tr = document.createElement("tr");
      const td = el("td", "muted-text", "No projects recorded.");
      td.colSpan = 7;
      tr.appendChild(td);
      els.statsProjectsTbody.appendChild(tr);
    } else {
      els.statsProjectsMeta.textContent = `Showing ${fmtInt(projects.length)} of ${fmtInt(projects.length)} projects · Click any row to filter Problems`;
      const frag = document.createDocumentFragment();
      projects.forEach((p) => {
        const root = p.projectRoot || p.root || "";
        const tr = document.createElement("tr");
        tr.className = "is-clickable";
        tr.title = `Jump to problems for ${root}`;
        const nameTd = document.createElement("td");
        const nameRow = el("div", "stats-proj-name-row");
        nameRow.appendChild(el("span", "", projectShortName(root, p.projectName || p.name)));
        const logsJump = el("button", "btn btn-link btn-xs", "Logs →");
        logsJump.type = "button";
        logsJump.title = `Open Complete Log filtered to ${root}`;
        logsJump.addEventListener("click", (ev) => {
          ev.stopPropagation();
          state.filters.project = root;
          state.problemsDirty = true;
          openLogsView({ stream: "all", clearFingerprint: true });
        });
        nameRow.appendChild(logsJump);
        nameTd.appendChild(nameRow);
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
          state.statsLoaded = false;
          if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
          loadProblems();
        });
        frag.appendChild(tr);
      });
      els.statsProjectsTbody.appendChild(frag);
    }
  }

  /* ---------------- Filter Actions & Events ---------------- */

  function resetFilters() {
    const tab = state.filters.tab;
    state.filters = { ...DEFAULT_FILTERS, tab };
    state.statsLoaded = false;
    loadProblems();
  }

  function switchTab(tab) {
    state.filters.tab = tab === "stats" ? "stats" : (tab === "logs" ? "logs" : "problems");
    syncUrlFromFilters();
    applyFiltersToControls();
    if (state.filters.tab === "stats" && !state.statsLoaded) {
      loadStats();
    } else if (state.filters.tab === "logs" && window.AiceMonitorLogs) {
      window.AiceMonitorLogs.refreshIfNeeded();
    } else if (state.filters.tab === "problems" && state.problemsDirty) {
      loadProblems();
    }
  }

  function bindEvents() {
    els.tabProblems.addEventListener("click", () => switchTab("problems"));
    if (els.tabLogs) els.tabLogs.addEventListener("click", () => switchTab("logs"));
    els.tabStats.addEventListener("click", () => switchTab("stats"));
    els.statsFilterProject.addEventListener("change", () => {
      state.filters.project = els.statsFilterProject.value;
      state.problemsDirty = true;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      syncUrlFromFilters();
      applyFiltersToControls();
      loadStats();
    });
    els.statsToggleHideEphemeral.addEventListener("change", () => {
      state.filters.hide_ephemeral = els.statsToggleHideEphemeral.checked;
      state.problemsDirty = true;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      syncUrlFromFilters();
      applyFiltersToControls();
      loadStats();
    });
    els.statsFilterVersion.addEventListener("change", () => {
      state.filters.version = els.statsFilterVersion.value;
      state.problemsDirty = true;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      syncUrlFromFilters();
      applyFiltersToControls();
      loadStats();
    });
    els.statsFilterWindow.addEventListener("change", () => {
      state.filters.window = els.statsFilterWindow.value;
      state.problemsDirty = true;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      syncUrlFromFilters();
      applyFiltersToControls();
      loadStats();
    });

    els.btnRefresh.addEventListener("click", () => {
      loadHealth();
      if (state.filters.tab === "stats") {
        loadStats();
      } else if (state.filters.tab === "logs" && window.AiceMonitorLogs) {
        window.AiceMonitorLogs.load();
      } else {
        state.statsLoaded = false;
        if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
        loadProblems();
      }
    });
    els.btnRetry.addEventListener("click", () => {
      loadHealth();
      if (state.filters.tab === "stats") loadStats();
      else if (state.filters.tab === "logs" && window.AiceMonitorLogs) window.AiceMonitorLogs.load();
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
      state.statsLoaded = false;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      loadProblems();
    });
    els.filterCategory.addEventListener("change", () => {
      state.filters.category = els.filterCategory.value;
      loadProblems();
    });
    els.btnToggleHealthBanner.addEventListener("click", () => {
      state.healthBannerCollapsed = !state.healthBannerCollapsed;
      els.systemHealthList.classList.toggle("is-hidden", state.healthBannerCollapsed);
      els.btnToggleHealthBanner.textContent = state.healthBannerCollapsed ? "Show" : "Hide";
      els.btnToggleHealthBanner.setAttribute("aria-expanded", String(!state.healthBannerCollapsed));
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
    els.filterVersion.addEventListener("change", () => {
      state.filters.version = els.filterVersion.value;
      state.statsLoaded = false;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
      loadProblems();
    });
    els.filterWindow.addEventListener("change", () => {
      state.filters.window = els.filterWindow.value;
      state.statsLoaded = false;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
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
      state.statsLoaded = false;
      if (window.AiceMonitorLogs) window.AiceMonitorLogs.markDirty();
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
    els.btnBulkSolve.addEventListener("click", openBulkSolveModal);
    els.bulkSolveClose.addEventListener("click", closeBulkSolveModal);
    els.bulkSolveCancel.addEventListener("click", closeBulkSolveModal);
    els.bulkSolveVersion.addEventListener("input", renderBulkSolveScopeSummary);
    els.bulkSolveHideEphemeral.addEventListener("change", renderBulkSolveScopeSummary);
    els.bulkSolveForm.addEventListener("submit", handleBulkSolveSubmit);
    els.bulkSolveModal.addEventListener("click", (ev) => {
      if (ev.target === els.bulkSolveModal) closeBulkSolveModal();
    });

    // Drawer
    els.drawerClose.addEventListener("click", closeDrawer);
    els.drawerBackdrop.addEventListener("click", closeDrawer);
    els.btnCopyBrief.addEventListener("click", handleCopyBrief);
    els.btnPreviewBrief.addEventListener("click", handlePreviewBrief);
    if (els.btnDrawerViewLogs) {
      els.btnDrawerViewLogs.addEventListener("click", () => {
        const s = state.activeProblemSummary;
        if (!s) return;
        closeDrawer();
        openLogsView({
          stream: "all",
          fingerprint: s.fingerprint || "",
          problemId: s.id || "",
          problemLabel: s.title || s.category || s.id || "",
        });
      });
    }
    if (els.btnDrawerToggleFiles) {
      els.btnDrawerToggleFiles.addEventListener("click", () => {
        state.activeShowAllFiles = !state.activeShowAllFiles;
        renderDrawerAffectedFiles();
      });
    }
    if (els.drawerOccSearch) {
      els.drawerOccSearch.addEventListener("input", () => {
        state.activeOccQuery = els.drawerOccSearch.value;
        window.clearTimeout(state.activeOccSearchDebounce);
        state.activeOccSearchDebounce = window.setTimeout(() => {
          reloadDrawerOccurrencesPage(0);
        }, 200);
      });
    }
    if (els.drawerOccSort) {
      els.drawerOccSort.addEventListener("change", () => {
        state.activeOccSort = els.drawerOccSort.value || "newest";
        reloadDrawerOccurrencesPage(0);
      });
    }
    if (els.drawerOccLimit) {
      els.drawerOccLimit.addEventListener("change", () => {
        const parsed = Number.parseInt(els.drawerOccLimit.value, 10);
        state.activeOccLimit = Number.isFinite(parsed) && parsed >= 1 ? Math.min(500, parsed) : DETAIL_PAGE_SIZE;
        reloadDrawerOccurrencesPage(0);
      });
    }
    if (els.btnDrawerOccPrev) {
      els.btnDrawerOccPrev.addEventListener("click", () => {
        if (state.activeOccPageStart <= 0) return;
        reloadDrawerOccurrencesPage(Math.max(0, state.activeOccPageStart - state.activeOccLimit));
      });
    }
    if (els.btnDrawerOccNext) {
      els.btnDrawerOccNext.addEventListener("click", () => {
        if (state.activeOccOffset >= state.activeTotalOccurrences) return;
        reloadDrawerOccurrencesPage(state.activeOccOffset);
      });
    }
    els.btnDrawerQuickToggle.addEventListener("click", () => {
      if (!state.activeProblemSummary) return;
      const solved = normStatus(state.activeProblemSummary.status) === "solved";
      quickToggleStatus(state.activeProblemSummary, solved ? "open" : "solved", els.btnDrawerQuickToggle);
    });
    els.triageForm.addEventListener("submit", handleSaveTriage);
    els.btnLoadMoreOcc.addEventListener("click", handleLoadMoreOccurrences);

    // Keyboard shortcuts
    document.addEventListener("keydown", (ev) => {
      if (ev.key === "Escape") {
        if (!els.bulkSolveModal.classList.contains("is-hidden")) closeBulkSolveModal();
        else if (!els.manualModal.classList.contains("is-hidden")) closeManualModal();
        else if (!els.projectModal.classList.contains("is-hidden")) closeProjectModal();
        else if (isDrawerOpen()) closeDrawer();
        return;
      }
      if (ev.key === "/" && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        const tag = (document.activeElement && document.activeElement.tagName || "").toLowerCase();
        if (tag !== "input" && tag !== "textarea" && tag !== "select") {
          ev.preventDefault();
          if (state.filters.tab === "logs" && window.AiceMonitorLogs) {
            window.AiceMonitorLogs.focusSearch();
          } else {
            if (state.filters.tab !== "problems") switchTab("problems");
            els.filterQ.focus();
          }
        }
      }
    });
  }

  function init() {
    if (window.AiceMonitorLogs) {
      window.AiceMonitorLogs.init({
        el,
        clear,
        asNumber,
        fmtInt,
        fmtTokens,
        fmtSignedTokens,
        fmtTimeExact,
        fmtTimeRel,
        projectShortName,
        makeKvItem,
        populateSelectPreserve,
        syncVersionSelectors,
        apiFetchJson,
        copyTextSafe,
        toast,
        showGlobalError,
        renderHistoryCoverage,
        openProblemDrawer,
        syncUrlFromFilters,
        getSharedFilters: () => state.filters,
        setSharedFilter: (key, val) => {
          state.filters[key] = val;
          state.problemsDirty = true;
          state.statsLoaded = false;
          syncUrlFromFilters();
          applyFiltersToControls();
        },
        resetSharedFiltersFromLogs: () => {
          state.filters.project = "";
          state.filters.version = "";
          state.filters.window = "all";
          state.filters.hide_ephemeral = true;
          state.problemsDirty = true;
          state.statsLoaded = false;
          syncUrlFromFilters();
          applyFiltersToControls();
        },
      });
    }
    readFiltersFromUrl();
    bindEvents();
    applyFiltersToControls();
    loadHealth();
    loadProblems();
    if (state.filters.tab === "stats") {
      loadStats();
    } else if (state.filters.tab === "logs" && window.AiceMonitorLogs) {
      window.AiceMonitorLogs.load();
    }
  }

  init();
})();
