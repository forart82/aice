"use strict";

(() => {
  const DEFAULT_LOG_STATE = Object.freeze({
    stream: "all",
    surface: "",
    op: "",
    category: "",
    fingerprint: "",
    problemId: "",
    problemLabel: "",
    status: "",
    q: "",
    sort: "newest",
    offset: 0,
    limit: 100,
  });

  const STREAM_DEFS = Object.freeze([
    { id: "all", label: "All Events", countKey: "all" },
    { id: "errors", label: "Raw Errors", countKey: "errors" },
    { id: "silent", label: "Silent Hits", countKey: "silent" },
    { id: "problems", label: "All Problem Hits", countKey: "problems" },
    { id: "gains", label: "Operations / Gains", countKey: "gains" },
    { id: "routing", label: "Hook Routing", countKey: "routing" },
    { id: "manual", label: "Manual", countKey: "manual" },
  ]);

  const logState = {
    ...DEFAULT_LOG_STATE,
    loaded: false,
    dirty: false,
    reqSeq: 0,
    totalMatched: 0,
    hasMore: false,
    streamCounts: null,
    ephemeralExcluded: null,
    lastData: null,
    expandedIds: new Set(),
    searchDebounce: null,
  };

  let host = null;
  let els = null;

  const $ = (id) => document.getElementById(id);

  function grabEls() {
    return {
      panel: $("panel-logs"),
      tabBadge: $("tab-logs-count"),
      historyBanner: $("logs-history-banner"),
      streamStrip: $("logs-stream-pills"),
      filterQ: $("logs-filter-q"),
      filterProject: $("logs-filter-project"),
      filterVersion: $("logs-filter-version"),
      filterWindow: $("logs-filter-window"),
      filterSurface: $("logs-filter-surface"),
      filterOp: $("logs-filter-op"),
      filterCategory: $("logs-filter-category"),
      filterStatus: $("logs-filter-status"),
      filterSort: $("logs-filter-sort"),
      filterLimit: $("logs-filter-limit"),
      toggleHideEph: $("logs-toggle-hide-ephemeral"),
      toggleHideEphLabel: $("logs-toggle-hide-ephemeral-label"),
      fpChip: $("logs-fp-chip"),
      fpChipText: $("logs-fp-chip-text"),
      btnClearFp: $("btn-logs-clear-fp"),
      btnExportCsv: $("btn-logs-export-csv"),
      btnExportNdjson: $("btn-logs-export-ndjson"),
      btnExportJson: $("btn-logs-export-json"),
      btnReset: $("btn-logs-reset"),
      summaryTop: $("logs-results-summary"),
      btnPrevTop: $("btn-logs-prev"),
      pageInput: $("logs-page-input"),
      pageTotal: $("logs-page-total"),
      btnNextTop: $("btn-logs-next"),
      list: $("logs-list"),
      pagerBottom: $("logs-pager-bottom"),
      summaryBottom: $("logs-results-summary-bottom"),
      btnPrevBottom: $("btn-logs-prev-bottom"),
      pageInfoBottom: $("logs-page-info-bottom"),
      btnNextBottom: $("btn-logs-next-bottom"),
    };
  }

  function buildQueryParams(includePaging) {
    const shared = host.getSharedFilters();
    const p = new URLSearchParams();
    p.set("stream", logState.stream || "all");
    if (shared.project) p.set("project", shared.project);
    if (shared.version) p.set("version", shared.version);
    if (shared.window && shared.window !== "all") p.set("window", shared.window);
    if (logState.surface) p.set("surface", logState.surface);
    if (logState.op) p.set("op", logState.op);
    if (logState.category) p.set("category", logState.category);
    if (logState.fingerprint) p.set("fingerprint", logState.fingerprint);
    if (logState.problemId && !logState.fingerprint) p.set("problem_id", logState.problemId);
    if (logState.status) p.set("status", logState.status);
    if (logState.q.trim()) p.set("q", logState.q.trim());
    p.set("hide_ephemeral", shared.hide_ephemeral ? "1" : "0");
    p.set("sort", logState.sort || "newest");
    if (includePaging) {
      p.set("offset", String(Math.max(0, logState.offset)));
      p.set("limit", String(logState.limit || 100));
    }
    return p;
  }

  function hasNonDefaultFilters() {
    const shared = host.getSharedFilters();
    return Boolean(
      logState.stream !== "all" ||
      shared.project ||
      shared.version ||
      (shared.window && shared.window !== "all") ||
      !shared.hide_ephemeral ||
      logState.surface ||
      logState.op ||
      logState.category ||
      logState.fingerprint ||
      logState.problemId ||
      logState.status ||
      logState.q.trim() ||
      logState.sort !== "newest"
    );
  }

  function applyControls() {
    if (!els || !host) return;
    const shared = host.getSharedFilters();
    els.filterQ.value = logState.q;
    els.filterProject.value = shared.project || "";
    els.filterVersion.value = shared.version || "";
    els.filterWindow.value = shared.window || "all";
    els.filterSurface.value = logState.surface;
    els.filterOp.value = logState.op;
    els.filterCategory.value = logState.category;
    els.filterStatus.value = logState.status;
    els.filterSort.value = logState.sort;
    els.filterLimit.value = String(logState.limit);
    els.toggleHideEph.checked = Boolean(shared.hide_ephemeral);

    els.streamStrip.querySelectorAll("[data-log-stream]").forEach((btn) => {
      btn.classList.toggle("is-active", btn.dataset.logStream === logState.stream);
    });

    if (logState.fingerprint || logState.problemId) {
      const label = logState.problemLabel
        ? `Pattern: ${logState.problemLabel}`
        : `Fingerprint: ${logState.fingerprint || logState.problemId}`;
      els.fpChipText.textContent = label;
      els.fpChip.title = logState.fingerprint || logState.problemId;
      els.fpChip.classList.remove("is-hidden");
    } else {
      els.fpChip.classList.add("is-hidden");
      els.fpChipText.textContent = "";
    }
    els.btnReset.classList.toggle("is-hidden", !hasNonDefaultFilters());
  }

  function updateEphemeralLabel(eph) {
    if (!els) return;
    const shared = host.getSharedFilters();
    const total = host.asNumber(eph && eph.total, 0);
    const projs = host.asNumber(eph && eph.projects, 0);
    if (shared.hide_ephemeral && total > 0) {
      const projTxt = projs > 0 ? ` · ${host.fmtInt(projs)} temp projects` : "";
      els.toggleHideEphLabel.textContent = `Hide temp/ephemeral (${host.fmtInt(total)} excluded${projTxt})`;
    } else if (!shared.hide_ephemeral) {
      els.toggleHideEphLabel.textContent = "Hide temp/ephemeral (showing 100% incl. ephemeral)";
    } else {
      els.toggleHideEphLabel.textContent = "Hide temp/ephemeral (0 excluded)";
    }
  }

  function updateStreamPills(counts) {
    if (!els || !counts) return;
    const benign = host.asNumber(counts.benignErrors, 0);
    STREAM_DEFS.forEach((def) => {
      const btn = els.streamStrip.querySelector(`[data-log-stream="${def.id}"]`);
      if (!btn) return;
      const badge = btn.querySelector(".stream-pill-count");
      const val = host.asNumber(counts[def.countKey], 0);
      if (badge) badge.textContent = host.fmtInt(val);
      if (def.id === "errors" && benign > 0) {
        btn.title = `${host.fmtInt(val)} total raw error rows (includes ${host.fmtInt(benign)} benign probes)`;
      } else {
        btn.title = `${def.label}: ${host.fmtInt(val)} matching rows`;
      }
    });
    if (els.tabBadge) {
      els.tabBadge.textContent = host.fmtInt(host.asNumber(counts.all, 0));
      els.tabBadge.classList.remove("is-loading");
      els.tabBadge.removeAttribute("aria-label");
    }
  }

  function updatePagers(offset, limit, shownCount, totalMatched) {
    const totalPages = Math.max(1, Math.ceil(totalMatched / Math.max(1, limit)));
    const currentPage = Math.min(totalPages, Math.floor(offset / Math.max(1, limit)) + 1);
    const startNum = totalMatched === 0 ? 0 : offset + 1;
    const endNum = totalMatched === 0 ? 0 : offset + shownCount;
    const summary = totalMatched === 0
      ? "Showing 0 of 0 matching events"
      : `Showing ${host.fmtInt(startNum)}–${host.fmtInt(endNum)} of ${host.fmtInt(totalMatched)} events (0 capped)`;

    els.summaryTop.textContent = summary;
    els.summaryBottom.textContent = summary;
    els.pageInput.value = String(currentPage);
    els.pageInput.max = String(totalPages);
    els.pageTotal.textContent = host.fmtInt(totalPages);
    els.pageInfoBottom.textContent = `Page ${host.fmtInt(currentPage)} of ${host.fmtInt(totalPages)}`;

    const atStart = offset <= 0;
    const atEnd = offset + shownCount >= totalMatched;
    els.btnPrevTop.disabled = atStart;
    els.btnPrevBottom.disabled = atStart;
    els.btnNextTop.disabled = atEnd;
    els.btnNextBottom.disabled = atEnd;
    els.pagerBottom.classList.toggle("is-hidden", totalMatched === 0);
  }

  function streamBadgeInfo(item) {
    if (item.stream === "errors" && item.benign) {
      return { cls: "stream-benign", text: "BENIGN" };
    }
    switch (item.stream) {
      case "errors": return { cls: "stream-errors", text: "ERROR" };
      case "silent": return { cls: "stream-silent", text: "SILENT" };
      case "gains": return { cls: "stream-gains", text: "GAIN" };
      case "routing": return { cls: "stream-routing", text: "ROUTING" };
      case "manual": return { cls: "stream-manual", text: "MANUAL" };
      default: return { cls: "stream-other", text: String(item.stream || "LOG").toUpperCase() };
    }
  }

  function formatMetricsSummary(item) {
    const m = item.metrics || {};
    const parts = [];
    if (item.stream === "gains") {
      if (typeof m.realisticSavedCl100k === "number") {
        parts.push(`${host.fmtSignedTokens(m.realisticSavedCl100k)} tok`);
      }
      if (typeof m.realisticNativeCl100k === "number" && typeof m.aiceCl100k === "number") {
        parts.push(`${host.fmtTokens(m.realisticNativeCl100k)}→${host.fmtTokens(m.aiceCl100k)}`);
      }
      if (m.isTruncated) parts.push("truncated");
      if (item.outcome) parts.push(item.outcome);
    } else if (item.stream === "routing") {
      if (m.routingAction) parts.push(m.routingAction);
      if (m.routingReason) parts.push(m.routingReason);
      if (m.isExpectedBypass) parts.push("expected bypass");
    } else {
      if (typeof m.wastedTokens === "number" && m.wastedTokens > 0) {
        parts.push(`${host.fmtTokens(m.wastedTokens)} wasted`);
      }
      if (typeof m.extraTurns === "number" && m.extraTurns > 0) {
        parts.push(`+${host.fmtInt(m.extraTurns)} turns`);
      }
      if (item.problemStatus) parts.push(item.problemStatus);
      else if (item.outcome) parts.push(item.outcome);
    }
    return parts.join(" · ") || item.outcome || "—";
  }

  function formatRowPreview(item) {
    const raw = (item.message || item.title || "").replace(/\s+/g, " ").trim();
    if (raw) {
      return raw.length > 180 ? `${raw.slice(0, 180)}…` : raw;
    }
    const m = item.metrics || {};
    if (item.stream === "gains") {
      const flags = Array.isArray(m.readFlags) && m.readFlags.length ? ` [${m.readFlags.join(", ")}]` : "";
      return `${item.operation || "op"} ${item.filePath || ""}${flags}`.trim();
    }
    if (item.stream === "routing") {
      return `${m.tool || item.operation || "hook"} → ${m.routingAction || ""} (${m.routingReason || ""})`.trim();
    }
    return item.category || item.logId || "—";
  }

  function buildLogDetailPanel(item) {
    const el = host.el;
    const panel = el("div", "log-row-detail");

    if (item.legacyTruncated) {
      panel.appendChild(
        el(
          "div",
          "log-legacy-banner",
          "Legacy 1,000-char write cap (pre-v0.9.64): original error text beyond 1,000 characters was discarded when this row was written."
        )
      );
    }

    const actions = el("div", "log-detail-actions");
    if (item.problemId) {
      const openBtn = el("button", "btn btn-primary btn-sm", "Inspect Problem Cluster →");
      openBtn.type = "button";
      openBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        host.openProblemDrawer(item.problemId, { ignoreFilters: true });
      });
      actions.appendChild(openBtn);
    }
    if (item.fingerprint && logState.fingerprint !== item.fingerprint) {
      const fpBtn = el("button", "btn btn-secondary btn-sm", "Filter by this fingerprint");
      fpBtn.type = "button";
      fpBtn.addEventListener("click", (ev) => {
        ev.stopPropagation();
        logState.fingerprint = item.fingerprint;
        logState.problemId = item.problemId || "";
        logState.problemLabel = item.title || item.fingerprint;
        logState.offset = 0;
        load();
      });
      actions.appendChild(fpBtn);
    }
    if (item.message) {
      const copyMsgBtn = el("button", "btn btn-secondary btn-sm", "Copy full message");
      copyMsgBtn.type = "button";
      copyMsgBtn.addEventListener("click", async (ev) => {
        ev.stopPropagation();
        try {
          await host.copyTextSafe(item.message);
          host.toast("Full message copied.", "success");
        } catch (err) {
          host.toast(`Copy failed: ${err.message || err}`, "error");
        }
      });
      actions.appendChild(copyMsgBtn);
    }
    const copyJsonBtn = el("button", "btn btn-secondary btn-sm", "Copy raw JSON");
    copyJsonBtn.type = "button";
    copyJsonBtn.addEventListener("click", async (ev) => {
      ev.stopPropagation();
      try {
        await host.copyTextSafe(JSON.stringify(item, null, 2));
        host.toast("Raw event JSON copied.", "success");
      } catch (err) {
        host.toast(`Copy failed: ${err.message || err}`, "error");
      }
    });
    actions.appendChild(copyJsonBtn);
    panel.appendChild(actions);

    const metaGrid = el("div", "kv-grid log-detail-grid");
    const addKv = (k, v, mono = false) => {
      if (v === null || v === undefined || v === "") return;
      metaGrid.appendChild(host.makeKvItem(k, String(v), mono));
    };
    addKv("Log ID", item.logId, true);
    addKv("Timestamp (UTC)", host.fmtTimeExact(item.timestampMs), true);
    addKv("Stream / Outcome", `${item.stream} · ${item.outcome}${item.benign ? " (benign probe)" : ""}`);
    addKv("Project", item.projectRoot || item.projectName, true);
    if (item.rawProjectRoot && item.rawProjectRoot !== item.projectRoot) {
      addKv("Raw Project Path", item.rawProjectRoot, true);
    }
    addKv("Ephemeral", item.isEphemeral ? "Yes (temp/ephemeral)" : "No (real repo)");
    addKv("Surface / Agent", `${item.surface || "—"} / ${item.agent || "—"}`);
    addKv("Operation", item.operation, true);
    addKv("AICE Version", item.aiceVersion ? `v${item.aiceVersion}` : "unversioned", true);
    addKv("File / Target", item.filePath, true);
    addKv("Category", item.category, true);
    addKv("Fingerprint", item.fingerprint, true);
    if (item.problemId) {
      addKv("Problem Cluster", `${item.problemId} (${item.problemStatus || "open"})`, true);
    }

    const m = item.metrics || {};
    if (typeof m.wastedTokens === "number") addKv("Wasted Tokens", host.fmtInt(m.wastedTokens));
    if (typeof m.extraTurns === "number") addKv("Extra Turns", host.fmtInt(m.extraTurns));
    if (typeof m.nativeChars === "number") addKv("Native / AICE Chars", `${host.fmtInt(m.nativeChars)} / ${host.fmtInt(m.aiceChars)}`);
    if (typeof m.nativeCl100k === "number") addKv("Native / AICE Tokens", `${host.fmtInt(m.nativeCl100k)} / ${host.fmtInt(m.aiceCl100k)}`);
    if (typeof m.realisticNativeCl100k === "number") addKv("Realistic Native Tokens", host.fmtInt(m.realisticNativeCl100k));
    if (typeof m.realisticSavedCl100k === "number") addKv("Realistic Saved Tokens", host.fmtSignedTokens(m.realisticSavedCl100k));
    if (m.routingAction) addKv("Routing Action", m.routingAction, true);
    if (m.routingReason) addKv("Routing Reason", m.routingReason, true);
    if (m.tool) addKv("Tool", m.tool, true);
    if (m.language) addKv("Language", m.language, true);
    if (typeof m.voluntary === "boolean") addKv("Voluntary", m.voluntary ? "Yes" : "No");
    if (typeof m.hookRouted === "boolean") addKv("Hook Routed", m.hookRouted ? "Yes" : "No");
    if (typeof m.isExpectedBypass === "boolean") addKv("Expected Bypass", m.isExpectedBypass ? "Yes" : "No");
    if (typeof m.isTruncated === "boolean") addKv("Output Truncated", m.isTruncated ? "Yes" : "No");
    if (Array.isArray(m.readFlags) && m.readFlags.length) addKv("Read Flags", m.readFlags.join(", "), true);
    if (Array.isArray(m.multiFiles) && m.multiFiles.length) addKv("Batch Files", m.multiFiles.join(", "), true);
    if (m.contentHash) addKv("Content Hash", m.contentHash, true);
    panel.appendChild(metaGrid);

    const msgBlock = el("div", "log-detail-message-wrap");
    const msgLabel = item.message
      ? `Full Untruncated Message (${host.fmtInt(item.message.length)} chars)`
      : "Title / Event Summary";
    msgBlock.appendChild(el("div", "log-detail-subhead", msgLabel));
    msgBlock.appendChild(el("pre", "code-block log-full-message", item.message || item.title || "(no raw message)"));
    panel.appendChild(msgBlock);

    if (Array.isArray(item.turnReplay) && item.turnReplay.length > 0) {
      const repWrap = el("div", "log-detail-replay");
      repWrap.appendChild(el("div", "log-detail-subhead", `Turn Replay (${host.fmtInt(item.turnReplay.length)} steps)`));
      const stepsWrap = el("div", "replay-steps");
      item.turnReplay.forEach((step) => {
        const card = el("div", "replay-step");
        const sh = el("div", "replay-step-head");
        sh.appendChild(el("span", "replay-turn-num", `Turn ${step.turn ?? "?"}`));
        if (step.role) sh.appendChild(el("span", "category-tag", step.role));
        if (step.tool) sh.appendChild(el("span", "occ-tag", step.tool));
        card.appendChild(sh);
        if (step.summary) card.appendChild(el("div", "replay-summary", step.summary));
        stepsWrap.appendChild(card);
      });
      repWrap.appendChild(stepsWrap);
      panel.appendChild(repWrap);
    }

    const rawDetails = document.createElement("details");
    rawDetails.className = "occ-details";
    rawDetails.appendChild(el("summary", "", "Complete raw JSON payload"));
    rawDetails.appendChild(el("pre", "code-block", JSON.stringify(item, null, 2)));
    panel.appendChild(rawDetails);

    return panel;
  }

  function renderItems(items) {
    const el = host.el;
    host.clear(els.list);
    if (!Array.isArray(items) || items.length === 0) {
      const empty = el("div", "empty-state");
      empty.appendChild(el("h3", "", "No matching log events"));
      empty.appendChild(
        el(
          "p",
          "",
          hasNonDefaultFilters()
            ? "Try broadening your stream or filters, or unchecking 'Hide temp/ephemeral'."
            : "No telemetry events have been recorded yet."
        )
      );
      if (hasNonDefaultFilters()) {
        const resetBtn = el("button", "btn btn-secondary btn-sm", "Reset log filters");
        resetBtn.type = "button";
        resetBtn.addEventListener("click", resetFilters);
        empty.appendChild(resetBtn);
      }
      els.list.appendChild(empty);
      return;
    }

    const frag = document.createDocumentFragment();
    items.forEach((item) => {
      const wrap = el("article", "log-item-wrap");
      const expanded = logState.expandedIds.has(item.logId);
      const row = el("div", `log-row${expanded ? " is-expanded" : ""}`);
      row.tabIndex = 0;
      row.setAttribute("role", "button");
      row.setAttribute("aria-expanded", String(expanded));
      row.dataset.logId = item.logId;

      const timeCol = el("div", "log-col-time");
      const rel = el("span", "log-time-rel", host.fmtTimeRel(item.timestampMs));
      rel.title = host.fmtTimeExact(item.timestampMs);
      timeCol.appendChild(rel);
      timeCol.appendChild(el("span", "log-time-exact muted-text mono", host.fmtTimeExact(item.timestampMs).slice(5, 19)));
      row.appendChild(timeCol);

      const streamCol = el("div", "log-col-stream");
      const sb = streamBadgeInfo(item);
      streamCol.appendChild(el("span", `log-stream-badge ${sb.cls}`, sb.text));
      if (item.isEphemeral) streamCol.appendChild(el("span", "log-flag-badge is-eph", "EPH"));
      if (item.legacyTruncated) {
        const lb = el("span", "log-flag-badge is-legacy", "1k cap");
        lb.title = "Legacy 1,000-char write cap (pre-v0.9.64)";
        streamCol.appendChild(lb);
      }
      row.appendChild(streamCol);

      const projCol = el("div", "log-col-project");
      if (item.projectRoot || item.projectName) {
        const pBtn = el("button", "project-chip", host.projectShortName(item.projectRoot, item.projectName));
        pBtn.type = "button";
        pBtn.title = `Filter Complete Log by ${item.projectRoot || item.projectName}`;
        pBtn.addEventListener("click", (ev) => {
          ev.stopPropagation();
          host.setSharedFilter("project", item.projectRoot || item.projectName);
          logState.offset = 0;
          load();
        });
        projCol.appendChild(pBtn);
      } else {
        projCol.appendChild(el("span", "muted-text", "—"));
      }
      row.appendChild(projCol);

      const opCol = el("div", "log-col-op");
      const opTop = el("div", "log-op-top");
      if (item.operation) opTop.appendChild(el("span", "occ-tag", item.operation));
      if (item.surface) opTop.appendChild(el("span", "muted-text", item.surface));
      if (item.aiceVersion) opTop.appendChild(el("span", "muted-text mono", `v${item.aiceVersion}`));
      opCol.appendChild(opTop);
      if (item.category) opCol.appendChild(el("div", "log-cat-sub muted-text", item.category));
      row.appendChild(opCol);

      const fileCol = el("div", "log-col-file mono", item.filePath || "—");
      fileCol.title = item.filePath || "";
      row.appendChild(fileCol);

      const metricsCol = el("div", "log-col-metrics");
      metricsCol.appendChild(el("span", "log-metrics-text", formatMetricsSummary(item)));
      row.appendChild(metricsCol);

      const msgCol = el("div", "log-col-msg");
      msgCol.appendChild(el("span", "log-msg-preview", formatRowPreview(item)));
      const chev = el("span", "log-expand-chevron", expanded ? "▾ Hide" : "▸ Detail");
      msgCol.appendChild(chev);
      row.appendChild(msgCol);

      let detailNode = expanded ? buildLogDetailPanel(item) : null;
      const toggleExpand = () => {
        const nowOpen = !logState.expandedIds.has(item.logId);
        if (nowOpen) {
          logState.expandedIds.add(item.logId);
          row.classList.add("is-expanded");
          row.setAttribute("aria-expanded", "true");
          chev.textContent = "▾ Hide";
          if (!detailNode) detailNode = buildLogDetailPanel(item);
          wrap.appendChild(detailNode);
        } else {
          logState.expandedIds.delete(item.logId);
          row.classList.remove("is-expanded");
          row.setAttribute("aria-expanded", "false");
          chev.textContent = "▸ Detail";
          if (detailNode && detailNode.parentNode === wrap) {
            detailNode.remove();
          }
        }
      };

      row.addEventListener("click", toggleExpand);
      row.addEventListener("keydown", (ev) => {
        if (ev.key === "Enter" || ev.key === " ") {
          ev.preventDefault();
          toggleExpand();
        }
      });

      wrap.appendChild(row);
      if (detailNode) wrap.appendChild(detailNode);
      frag.appendChild(wrap);
    });
    els.list.appendChild(frag);
  }

  function syncFacets(facets) {
    if (!facets || !els) return;
    const surfaces = Array.isArray(facets.surfaces) ? facets.surfaces : [];
    const ops = Array.isArray(facets.operations) ? facets.operations : [];
    const cats = Array.isArray(facets.categories) ? facets.categories : [];
    host.populateSelectPreserve(
      els.filterSurface,
      surfaces.map((s) => ({ value: s, label: s })),
      "All surfaces"
    );
    host.populateSelectPreserve(
      els.filterOp,
      ops.map((s) => ({ value: s, label: s })),
      "All operations"
    );
    host.populateSelectPreserve(
      els.filterCategory,
      cats.map((s) => ({ value: s, label: s })),
      "All categories"
    );
    if (Array.isArray(facets.versions)) {
      host.syncVersionSelectors(facets.versions);
    }
    applyControls();
  }

  async function load() {
    if (!host || !els) return;
    const seq = ++logState.reqSeq;
    host.syncUrlFromFilters();
    applyControls();
    if (!logState.loaded) {
      els.summaryTop.textContent = "Loading complete log…";
    }
    try {
      const qs = buildQueryParams(true).toString();
      const data = await host.apiFetchJson(`/api/logs?${qs}`);
      if (seq !== logState.reqSeq) return;
      host.showGlobalError("");
      logState.loaded = true;
      logState.dirty = false;
      logState.lastData = data;
      logState.totalMatched = host.asNumber(data.totalMatched, 0);
      logState.hasMore = Boolean(data.hasMore);
      logState.streamCounts = data.streamCounts || null;
      logState.ephemeralExcluded = data.ephemeralExcluded || null;

      host.renderHistoryCoverage(data.historyCoverage, els.historyBanner, null);
      updateStreamPills(data.streamCounts);
      updateEphemeralLabel(data.ephemeralExcluded);
      syncFacets(data.facets);
      const items = Array.isArray(data.items) ? data.items : [];
      updatePagers(host.asNumber(data.offset, 0), host.asNumber(data.limit, logState.limit), items.length, logState.totalMatched);
      renderItems(items);
    } catch (err) {
      if (seq !== logState.reqSeq) return;
      host.showGlobalError(`Failed to load complete log: ${err.message || err}`);
      els.summaryTop.textContent = "Error loading complete log";
    }
  }

  function triggerExport(format) {
    const p = buildQueryParams(false);
    p.set("format", format);
    const url = `/api/logs/export?${p.toString()}`;
    const a = document.createElement("a");
    a.href = url;
    a.download = `aice-logs.${format}`;
    a.className = "sr-only";
    document.body.appendChild(a);
    a.click();
    a.remove();
    host.toast(`Downloading ${format.toUpperCase()} export (all matching rows)…`, "info");
  }

  function resetFilters() {
    logState.stream = "all";
    logState.surface = "";
    logState.op = "";
    logState.category = "";
    logState.fingerprint = "";
    logState.problemId = "";
    logState.problemLabel = "";
    logState.status = "";
    logState.q = "";
    logState.sort = "newest";
    logState.offset = 0;
    logState.expandedIds.clear();
    host.resetSharedFiltersFromLogs();
    load();
  }

  function jumpToPage(pageNum) {
    const totalPages = Math.max(1, Math.ceil(logState.totalMatched / Math.max(1, logState.limit)));
    const clamped = Math.max(1, Math.min(totalPages, Math.floor(pageNum)));
    logState.offset = (clamped - 1) * logState.limit;
    logState.expandedIds.clear();
    load();
  }

  function bindEvents() {
    els.streamStrip.querySelectorAll("[data-log-stream]").forEach((btn) => {
      btn.addEventListener("click", () => {
        logState.stream = btn.dataset.logStream || "all";
        logState.offset = 0;
        logState.expandedIds.clear();
        load();
      });
    });

    els.filterQ.addEventListener("input", () => {
      logState.q = els.filterQ.value;
      logState.offset = 0;
      window.clearTimeout(logState.searchDebounce);
      logState.searchDebounce = window.setTimeout(() => load(), 180);
    });
    els.filterProject.addEventListener("change", () => {
      host.setSharedFilter("project", els.filterProject.value);
      logState.offset = 0;
      load();
    });
    els.filterVersion.addEventListener("change", () => {
      host.setSharedFilter("version", els.filterVersion.value);
      logState.offset = 0;
      load();
    });
    els.filterWindow.addEventListener("change", () => {
      host.setSharedFilter("window", els.filterWindow.value);
      logState.offset = 0;
      load();
    });
    els.filterSurface.addEventListener("change", () => {
      logState.surface = els.filterSurface.value;
      logState.offset = 0;
      load();
    });
    els.filterOp.addEventListener("change", () => {
      logState.op = els.filterOp.value;
      logState.offset = 0;
      load();
    });
    els.filterCategory.addEventListener("change", () => {
      logState.category = els.filterCategory.value;
      logState.offset = 0;
      load();
    });
    els.filterStatus.addEventListener("change", () => {
      logState.status = els.filterStatus.value;
      logState.offset = 0;
      load();
    });
    els.filterSort.addEventListener("change", () => {
      logState.sort = els.filterSort.value;
      logState.offset = 0;
      load();
    });
    els.filterLimit.addEventListener("change", () => {
      const parsed = Number.parseInt(els.filterLimit.value, 10);
      logState.limit = Number.isFinite(parsed) && parsed >= 1 ? Math.min(500, parsed) : 100;
      logState.offset = 0;
      load();
    });
    els.toggleHideEph.addEventListener("change", () => {
      host.setSharedFilter("hide_ephemeral", els.toggleHideEph.checked);
      logState.offset = 0;
      load();
    });
    els.btnClearFp.addEventListener("click", () => {
      logState.fingerprint = "";
      logState.problemId = "";
      logState.problemLabel = "";
      logState.offset = 0;
      load();
    });

    els.btnExportCsv.addEventListener("click", () => triggerExport("csv"));
    els.btnExportNdjson.addEventListener("click", () => triggerExport("ndjson"));
    els.btnExportJson.addEventListener("click", () => triggerExport("json"));
    els.btnReset.addEventListener("click", resetFilters);

    const onPrev = () => {
      if (logState.offset <= 0) return;
      logState.offset = Math.max(0, logState.offset - logState.limit);
      logState.expandedIds.clear();
      load();
    };
    const onNext = () => {
      if (logState.offset + logState.limit >= logState.totalMatched) return;
      logState.offset += logState.limit;
      logState.expandedIds.clear();
      load();
    };
    els.btnPrevTop.addEventListener("click", onPrev);
    els.btnPrevBottom.addEventListener("click", onPrev);
    els.btnNextTop.addEventListener("click", onNext);
    els.btnNextBottom.addEventListener("click", onNext);
    els.pageInput.addEventListener("change", () => {
      const v = Number.parseInt(els.pageInput.value, 10);
      if (Number.isFinite(v)) jumpToPage(v);
    });
    els.pageInput.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") {
        const v = Number.parseInt(els.pageInput.value, 10);
        if (Number.isFinite(v)) jumpToPage(v);
      }
    });
  }

  function readFromUrl(params) {
    const stream = (params.get("stream") || "all").trim().toLowerCase();
    const validStreams = new Set(["all", "errors", "silent", "problems", "gains", "routing", "manual"]);
    logState.stream = validStreams.has(stream) ? stream : "all";
    logState.surface = params.get("log_surface") || (params.get("tab") === "logs" ? (params.get("surface") || "") : "");
    logState.op = params.get("log_op") || (params.get("tab") === "logs" ? (params.get("op") || "") : "");
    logState.category = params.get("log_category") || (params.get("tab") === "logs" ? (params.get("category") || "") : "");
    logState.fingerprint = params.get("fingerprint") || "";
    logState.problemId = params.get("problem_id") || "";
    logState.status = params.get("log_status") || "";
    logState.q = params.get("log_q") || "";
    const sort = (params.get("log_sort") || "newest").trim().toLowerCase();
    logState.sort = sort === "oldest" ? "oldest" : "newest";
    const off = Number.parseInt(params.get("offset") || "0", 10);
    logState.offset = Number.isFinite(off) && off >= 0 ? off : 0;
    const lim = Number.parseInt(params.get("limit") || "100", 10);
    logState.limit = Number.isFinite(lim) && lim >= 1 ? Math.min(500, lim) : 100;
  }

  function writeToUrl(params, isLogsTab) {
    if (!isLogsTab) return;
    if (logState.stream !== "all") params.set("stream", logState.stream);
    if (logState.surface) params.set("log_surface", logState.surface);
    if (logState.op) params.set("log_op", logState.op);
    if (logState.category) params.set("log_category", logState.category);
    if (logState.fingerprint) params.set("fingerprint", logState.fingerprint);
    if (logState.problemId && !logState.fingerprint) params.set("problem_id", logState.problemId);
    if (logState.status) params.set("log_status", logState.status);
    if (logState.q) params.set("log_q", logState.q);
    if (logState.sort !== "newest") params.set("log_sort", logState.sort);
    if (logState.offset > 0) params.set("offset", String(logState.offset));
    if (logState.limit !== 100) params.set("limit", String(logState.limit));
  }

  function openWith(opts = {}) {
    if (opts.stream !== undefined) logState.stream = opts.stream || "all";
    if (opts.fingerprint !== undefined) logState.fingerprint = opts.fingerprint || "";
    if (opts.problemId !== undefined) logState.problemId = opts.problemId || "";
    if (opts.problemLabel !== undefined) logState.problemLabel = opts.problemLabel || "";
    if (opts.surface !== undefined) logState.surface = opts.surface || "";
    if (opts.op !== undefined) logState.op = opts.op || "";
    if (opts.category !== undefined) logState.category = opts.category || "";
    if (opts.status !== undefined) logState.status = opts.status || "";
    if (opts.q !== undefined) logState.q = opts.q || "";
    if (opts.clearFingerprint) {
      logState.fingerprint = "";
      logState.problemId = "";
      logState.problemLabel = "";
    }
    logState.offset = 0;
    logState.expandedIds.clear();
    load();
  }

  function syncProjects(projOptions) {
    if (!els || !host) return;
    host.populateSelectPreserve(els.filterProject, projOptions, "All project folders");
    els.filterProject.value = host.getSharedFilters().project || "";
  }

  function syncVersions(verItems) {
    if (!els || !host) return;
    host.populateSelectPreserve(els.filterVersion, verItems, "All versions");
    els.filterVersion.value = host.getSharedFilters().version || "";
  }

  window.AiceMonitorLogs = {
    init(bridge) {
      host = bridge;
      els = grabEls();
      bindEvents();
      applyControls();
    },
    readFromUrl,
    writeToUrl,
    applyControls,
    load,
    openWith,
    syncProjects,
    syncVersions,
    markDirty() {
      logState.dirty = true;
    },
    refreshIfNeeded() {
      if (!logState.loaded || logState.dirty) load();
    },
    focusSearch() {
      if (els && els.filterQ) els.filterQ.focus();
    },
    updateTabBadge(total) {
      if (!els || !els.tabBadge || !host) return;
      if (logState.streamCounts) return;
      els.tabBadge.textContent = host.fmtInt(total);
      els.tabBadge.classList.remove("is-loading");
      els.tabBadge.removeAttribute("aria-label");
    },
  };
})();
