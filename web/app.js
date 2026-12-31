(() => {
  const SESSION_TOKEN = document.body.dataset.token || "";
  const STATIC_SNAPSHOT = window.__STATIC_SNAPSHOT__ || null;
  const IS_STATIC = Boolean(STATIC_SNAPSHOT);

  const CATEGORY_COLORS = {
    Folder: "#4f8cff",
    Video: "#ec4899",
    Images: "#10b981",
    Audio: "#8b5cf6",
    Archives: "#f59e0b",
    "Disk Images": "#ef4444",
    Applications: "#06b6d4",
    "Code & Dev": "#3b82f6",
    Documents: "#14b8a6",
    Other: "#64748b",
  };

  const FOLDER_PALETTE = [
    "#3b82f6",
    "#0ea5e9",
    "#14b8a6",
    "#10b981",
    "#6366f1",
    "#8b5cf6",
    "#ec4899",
    "#f59e0b",
    "#f97316",
    "#ef4444",
  ];

  const state = {
    info: null,
    currentId: 0,
    currentNode: null,
    currentSummary: null,
    activeView: "treemap",
    selectedItem: null,
    pendingTrash: null,
  };

  const el = {
    rootMeta: document.getElementById("root-meta"),
    snapshotBadge: document.getElementById("snapshot-badge"),
    btnExport: document.getElementById("btn-export"),
    warningsBadge: document.getElementById("warnings-badge"),
    btnWarnings: document.getElementById("btn-warnings"),
    btnRescan: document.getElementById("btn-rescan"),
    btnUp: document.getElementById("btn-up"),
    breadcrumbs: document.getElementById("breadcrumbs"),
    currentStats: document.getElementById("current-stats"),
    selectionBar: document.getElementById("selection-bar"),
    selectionLabel: document.getElementById("selection-label"),
    btnSelOpen: document.getElementById("btn-sel-open"),
    btnSelFinder: document.getElementById("btn-sel-finder"),
    btnSelTrash: document.getElementById("btn-sel-trash"),
    btnSelClear: document.getElementById("btn-sel-clear"),
    treemapContainer: document.getElementById("treemap-container"),
    sunburstContainer: document.getElementById("sunburst-container"),
    sunburstLegend: document.getElementById("sunburst-legend"),
    listFilter: document.getElementById("list-filter"),
    listSort: document.getElementById("list-sort"),
    listTbody: document.getElementById("list-tbody"),
    listFooter: document.getElementById("list-footer"),
    categoryStacked: document.getElementById("category-stacked"),
    categoryTbody: document.getElementById("category-tbody"),
    largestTbody: document.getElementById("largest-tbody"),
    scanOverlay: document.getElementById("scan-overlay"),
    scanRoot: document.getElementById("scan-root"),
    scanBytes: document.getElementById("scan-bytes"),
    scanFiles: document.getElementById("scan-files"),
    scanDirs: document.getElementById("scan-dirs"),
    scanElapsed: document.getElementById("scan-elapsed"),
    scanCurrentPath: document.getElementById("scan-current-path"),
    tooltip: document.getElementById("tooltip"),
    trashModal: document.getElementById("trash-modal"),
    trashName: document.getElementById("trash-name"),
    trashSize: document.getElementById("trash-size"),
    trashPath: document.getElementById("trash-path"),
    btnTrashCancel: document.getElementById("btn-trash-cancel"),
    btnTrashConfirm: document.getElementById("btn-trash-confirm"),
    warningsModal: document.getElementById("warnings-modal"),
    excludedList: document.getElementById("excluded-list"),
    skippedCount: document.getElementById("skipped-count"),
    skippedList: document.getElementById("skipped-list"),
    btnWarningsClose: document.getElementById("btn-warnings-close"),
    toast: document.getElementById("toast"),
  };

  function formatBytes(bytes) {
    if (!bytes || bytes <= 0) return "0 B";
    const units = ["B", "KB", "MB", "GB", "TB", "PB"];
    let val = bytes;
    let idx = 0;
    while (val >= 1000 && idx < units.length - 1) {
      val /= 1000;
      idx++;
    }
    return idx === 0 ? `${bytes} B` : `${val.toFixed(val >= 100 ? 0 : val >= 10 ? 1 : 2)} ${units[idx]}`;
  }

  function formatNumber(n) {
    return (n || 0).toLocaleString();
  }

  function hashColor(name, isDir, category) {
    if (!isDir) {
      return CATEGORY_COLORS[category] || CATEGORY_COLORS.Other;
    }
    let h = 0;
    for (let i = 0; i < name.length; i++) {
      h = (h * 31 + name.charCodeAt(i)) >>> 0;
    }
    return FOLDER_PALETTE[h % FOLDER_PALETTE.length];
  }

  function showToast(message, isError = false) {
    el.toast.textContent = message;
    el.toast.classList.toggle("error", isError);
    el.toast.classList.remove("hidden");
    clearTimeout(showToast._timer);
    showToast._timer = setTimeout(() => {
      el.toast.classList.add("hidden");
    }, 3500);
  }

  function showTooltip(evt, title, lines) {
    el.tooltip.innerHTML = "";
    const t = document.createElement("div");
    t.className = "tooltip-title";
    t.textContent = title;
    el.tooltip.appendChild(t);
    for (const line of lines) {
      const m = document.createElement("div");
      m.className = "tooltip-meta";
      m.textContent = line;
      el.tooltip.appendChild(m);
    }
    el.tooltip.classList.remove("hidden");
    moveTooltip(evt);
  }

  function moveTooltip(evt) {
    const pad = 14;
    const rect = el.tooltip.getBoundingClientRect();
    let x = evt.clientX + pad;
    let y = evt.clientY + pad;
    if (x + rect.width > window.innerWidth - 8) {
      x = evt.clientX - rect.width - pad;
    }
    if (y + rect.height > window.innerHeight - 8) {
      y = evt.clientY - rect.height - pad;
    }
    el.tooltip.style.left = `${Math.max(8, x)}px`;
    el.tooltip.style.top = `${Math.max(8, y)}px`;
  }

  function hideTooltip() {
    el.tooltip.classList.add("hidden");
  }

  async function apiGet(url) {
    const res = await fetch(url);
    if (!res.ok) {
      const body = await res.json().catch(() => ({}));
      throw new Error(body.error || `Request failed (${res.status})`);
    }
    return res.json();
  }

  async function apiPost(url, payload) {
    const res = await fetch(url, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        "X-Session-Token": SESSION_TOKEN,
      },
      body: JSON.stringify(payload),
    });
    const body = await res.json().catch(() => ({}));
    if (!res.ok) {
      throw new Error(body.error || `Request failed (${res.status})`);
    }
    return body;
  }

  // --- Static snapshot indexing ---
  const staticIndex = new Map();
  if (IS_STATIC && STATIC_SNAPSHOT.tree) {
    const rootPath = STATIC_SNAPSHOT.info.root_path || "/";
    const sep = rootPath.includes("\\") ? "\\" : "/";
    function indexNode(node, parent, path, crumbs) {
      const nextCrumbs = [...crumbs, { id: node.id, name: node.name }];
      if (node.id != null) {
        staticIndex.set(node.id, { node, parent, path, breadcrumbs: nextCrumbs });
      }
      if (node.children) {
        for (const child of node.children) {
          const childPath = path.endsWith(sep) ? `${path}${child.name}` : `${path}${sep}${child.name}`;
          indexNode(child, node, childPath, nextCrumbs);
        }
      }
    }
    indexNode(STATIC_SNAPSHOT.tree, null, rootPath, []);
  }

  function queryStaticNode(id) {
    const entry = staticIndex.get(id);
    if (!entry) throw new Error(`Node ${id} not found in snapshot.`);
    const { node, path, breadcrumbs } = entry;
    const sep = path.includes("\\") ? "\\" : "/";
    const parentSize = Math.max(node.size || 0, 1);
    const children = node.children || [];
    const rows = children
      .filter((c) => !c.is_other && c.id != null)
      .map((c) => ({
        id: c.id,
        name: c.name,
        path: path.endsWith(sep) ? `${path}${c.name}` : `${path}${sep}${c.name}`,
        is_dir: c.is_dir,
        size: c.size,
        apparent_size: c.apparent_size,
        percent: node.size > 0 ? (c.size / parentSize) * 100 : 0,
        file_count: c.file_count,
        dir_count: c.dir_count || 0,
        category: c.category,
        can_delete: false,
      }));

    return {
      id: node.id,
      name: node.name,
      path,
      is_dir: node.is_dir,
      size: node.size,
      apparent_size: node.apparent_size,
      file_count: node.file_count,
      dir_count: node.dir_count || 0,
      breadcrumbs,
      chart: node,
      rows,
      total_children: rows.length,
    };
  }

  function queryStaticSummary(id) {
    if (id === 0 && STATIC_SNAPSHOT.summary) {
      return STATIC_SNAPSHOT.summary;
    }
    const entry = staticIndex.get(id);
    if (!entry) return STATIC_SNAPSHOT.summary;
    const rootNode = entry.node;
    const catTotals = new Map();
    const files = [];
    const sep = entry.path.includes("\\") ? "\\" : "/";

    function walk(n, p) {
      if (n.is_dir && n.children) {
        for (const c of n.children) {
          const cp = p.endsWith(sep) ? `${p}${c.name}` : `${p}${sep}${c.name}`;
          walk(c, cp);
        }
      } else if (!n.is_dir) {
        const cat = n.category || "Other";
        const cur = catTotals.get(cat) || { size: 0, file_count: 0 };
        cur.size += n.size || 0;
        cur.file_count += n.file_count || 1;
        catTotals.set(cat, cur);
        if (!n.is_other && n.id != null) {
          files.push({
            id: n.id,
            name: n.name,
            path: p,
            size: n.size,
            apparent_size: n.apparent_size,
            category: cat,
            can_delete: false,
          });
        }
      }
    }
    walk(rootNode, entry.path);
    files.sort((a, b) => b.size - a.size);
    const total = rootNode.size || 0;
    const denom = Math.max(total, 1);
    const categories = [...catTotals.entries()]
      .map(([category, v]) => ({
        category,
        size: v.size,
        file_count: v.file_count,
        percent: total > 0 ? (v.size / denom) * 100 : 0,
      }))
      .sort((a, b) => b.size - a.size);

    return {
      node_id: id,
      total_size: total,
      largest_files: files.slice(0, 50),
      categories,
    };
  }

  async function loadInfo() {
    state.info = IS_STATIC ? STATIC_SNAPSHOT.info : await apiGet("/api/info");
    const info = state.info;
    const secs = (info.scan_duration_ms / 1000).toFixed(2);
    const exportedSuffix = info.exported_at_unix
      ? ` • Snapshot ${new Date(info.exported_at_unix * 1000).toLocaleString()}`
      : "";
    el.rootMeta.textContent = `${info.root_path} — ${formatBytes(info.size)} (${formatNumber(info.file_count)} files, ${secs}s, ${info.size_mode} size)${exportedSuffix}`;
    el.warningsBadge.textContent = formatNumber(info.skipped_total);
    el.warningsBadge.classList.toggle("has-warnings", info.skipped_total > 0);
  }

  async function loadNode(id) {
    state.currentId = id;
    clearSelection();
    const [nodeData, summaryData] = IS_STATIC
      ? [queryStaticNode(id), queryStaticSummary(id)]
      : await Promise.all([
          apiGet(`/api/node/${id}?depth=4&max_children=70&max_rows=500`),
          apiGet(`/api/summary/${id}?limit=50`),
        ]);
    state.currentNode = nodeData;
    state.currentSummary = summaryData;
    renderAll();
  }

  function setSelection(item) {
    state.selectedItem = item;
    if (!item || item.id == null) {
      el.selectionBar.classList.add("hidden");
      return;
    }
    el.selectionLabel.textContent = `${item.name} (${formatBytes(item.size)})`;
    el.btnSelOpen.classList.toggle("hidden", !item.is_dir);
    el.btnSelFinder.classList.toggle("hidden", IS_STATIC);
    el.btnSelTrash.classList.toggle("hidden", IS_STATIC);
    el.btnSelTrash.disabled = IS_STATIC || item.can_delete === false;
    el.selectionBar.classList.remove("hidden");
  }

  function clearSelection() {
    setSelection(null);
  }

  function renderAll() {
    renderBreadcrumbs();
    if (state.activeView === "treemap") renderTreemap();
    if (state.activeView === "sunburst") renderSunburst();
    if (state.activeView === "list") renderList();
    if (state.activeView === "summary") renderSummary();
  }

  function renderBreadcrumbs() {
    const node = state.currentNode;
    if (!node) return;

    el.breadcrumbs.innerHTML = "";
    node.breadcrumbs.forEach((crumb, idx) => {
      if (idx > 0) {
        const sep = document.createElement("span");
        sep.className = "crumb-sep";
        sep.textContent = "/";
        el.breadcrumbs.appendChild(sep);
      }
      const btn = document.createElement("button");
      btn.className = "crumb" + (idx === node.breadcrumbs.length - 1 ? " current" : "");
      btn.textContent = crumb.name;
      if (idx < node.breadcrumbs.length - 1) {
        btn.addEventListener("click", () => loadNode(crumb.id));
      }
      el.breadcrumbs.appendChild(btn);
    });

    el.btnUp.disabled = node.breadcrumbs.length <= 1;
    el.currentStats.textContent = `${formatBytes(node.size)} • ${formatNumber(node.file_count)} files • ${formatNumber(node.dir_count)} folders`;
  }

  // --- Squarified Treemap ---
  function squarify(items, x, y, w, h) {
    const results = [];
    const total = items.reduce((s, it) => s + it.size, 0);
    if (total <= 0 || w <= 1 || h <= 1) return results;

    const scale = (w * h) / total;
    const scaled = items
      .filter((it) => it.size > 0)
      .map((it) => ({ item: it, area: it.size * scale }));

    let rx = x;
    let ry = y;
    let rw = w;
    let rh = h;
    let row = [];

    function worstAspect(r, side) {
      if (r.length === 0 || side <= 0) return Infinity;
      let sum = 0;
      let maxA = 0;
      let minA = Infinity;
      for (const n of r) {
        sum += n.area;
        if (n.area > maxA) maxA = n.area;
        if (n.area < minA) minA = n.area;
      }
      const s2 = sum * sum;
      const w2 = side * side;
      return Math.max((w2 * maxA) / s2, s2 / (w2 * minA));
    }

    function layoutRow(r) {
      const sum = r.reduce((s, n) => s + n.area, 0);
      if (rw >= rh) {
        const colW = rh > 0 ? sum / rh : 0;
        let cy = ry;
        for (const n of r) {
          const itemH = colW > 0 ? n.area / colW : 0;
          results.push({ item: n.item, x: rx, y: cy, w: colW, h: itemH });
          cy += itemH;
        }
        rx += colW;
        rw = Math.max(0, rw - colW);
      } else {
        const rowH = rw > 0 ? sum / rw : 0;
        let cx = rx;
        for (const n of r) {
          const itemW = rowH > 0 ? n.area / rowH : 0;
          results.push({ item: n.item, x: cx, y: ry, w: itemW, h: rowH });
          cx += itemW;
        }
        ry += rowH;
        rh = Math.max(0, rh - rowH);
      }
    }

    for (const next of scaled) {
      const side = Math.min(rw, rh);
      if (row.length === 0 || worstAspect([...row, next], side) <= worstAspect(row, side)) {
        row.push(next);
      } else {
        layoutRow(row);
        row = [next];
      }
    }
    if (row.length > 0) {
      layoutRow(row);
    }

    return results;
  }

  function renderTreemap() {
    const node = state.currentNode;
    if (!node) return;

    const container = el.treemapContainer;
    container.innerHTML = "";
    const width = Math.max(container.clientWidth || 800, 320);
    const height = Math.max(container.clientHeight || 500, 460);

    const children = node.chart.children || [];
    if (children.length === 0) {
      container.innerHTML = `<div style="padding:24px;color:var(--muted)">This folder is empty.</div>`;
      return;
    }

    const svgNS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("viewBox", `0 0 ${width} ${height}`);

    const rects = squarify(children, 0, 0, width, height);
    const rowById = new Map(node.rows.map((r) => [r.id, r]));

    for (const r of rects) {
      if (r.w < 1.5 || r.h < 1.5) continue;
      const item = r.item;
      const g = document.createElementNS(svgNS, "g");

      const rect = document.createElementNS(svgNS, "rect");
      rect.setAttribute("x", r.x.toFixed(1));
      rect.setAttribute("y", r.y.toFixed(1));
      rect.setAttribute("width", Math.max(0, r.w).toFixed(1));
      rect.setAttribute("height", Math.max(0, r.h).toFixed(1));
      rect.setAttribute("fill", item.is_other ? "#334155" : hashColor(item.name, item.is_dir, item.category));
      rect.setAttribute("class", "tm-rect");

      const pct = node.size > 0 ? ((item.size / node.size) * 100).toFixed(1) : "0.0";
      const metaLines = [
        `${formatBytes(item.size)} (${pct}%)`,
        item.is_dir ? `${formatNumber(item.file_count)} files • Click to zoom in` : `${item.category} • Click to select`,
      ];

      rect.addEventListener("mouseenter", (evt) => showTooltip(evt, item.name, metaLines));
      rect.addEventListener("mousemove", moveTooltip);
      rect.addEventListener("mouseleave", hideTooltip);
      rect.addEventListener("click", () => {
        hideTooltip();
        if (item.is_other || item.id == null) return;
        const rowInfo = rowById.get(item.id);
        if (item.is_dir) {
          loadNode(item.id);
        } else {
          setSelection({
            id: item.id,
            name: item.name,
            size: item.size,
            path: rowInfo ? rowInfo.path : `${node.path}/${item.name}`,
            is_dir: false,
            can_delete: rowInfo ? rowInfo.can_delete : true,
          });
        }
      });

      g.appendChild(rect);

      if (r.w > 54 && r.h > 26) {
        const clipId = `clip-${Math.random().toString(36).slice(2, 9)}`;
        const clip = document.createElementNS(svgNS, "clipPath");
        clip.setAttribute("id", clipId);
        const clipRect = document.createElementNS(svgNS, "rect");
        clipRect.setAttribute("x", (r.x + 4).toFixed(1));
        clipRect.setAttribute("y", (r.y + 3).toFixed(1));
        clipRect.setAttribute("width", Math.max(0, r.w - 8).toFixed(1));
        clipRect.setAttribute("height", Math.max(0, r.h - 6).toFixed(1));
        clip.appendChild(clipRect);
        svg.appendChild(clip);

        const text = document.createElementNS(svgNS, "text");
        text.setAttribute("x", (r.x + 7).toFixed(1));
        text.setAttribute("y", (r.y + 18).toFixed(1));
        text.setAttribute("class", "tm-label");
        text.setAttribute("clip-path", `url(#${clipId})`);
        text.textContent = item.is_dir ? `${item.name}/` : item.name;
        g.appendChild(text);

        if (r.h > 40) {
          const sub = document.createElementNS(svgNS, "text");
          sub.setAttribute("x", (r.x + 7).toFixed(1));
          sub.setAttribute("y", (r.y + 34).toFixed(1));
          sub.setAttribute("class", "tm-sublabel");
          sub.setAttribute("clip-path", `url(#${clipId})`);
          sub.textContent = `${formatBytes(item.size)} (${pct}%)`;
          g.appendChild(sub);
        }
      }

      svg.appendChild(g);
    }

    container.appendChild(svg);
  }

  // --- Sunburst Chart ---
  function polarToCartesian(cx, cy, r, angle) {
    return {
      x: cx + r * Math.cos(angle - Math.PI / 2),
      y: cy + r * Math.sin(angle - Math.PI / 2),
    };
  }

  function arcPath(cx, cy, rInner, rOuter, startAngle, endAngle) {
    const span = Math.min(endAngle - startAngle, Math.PI * 1.9999);
    const ea = startAngle + span;
    const largeArc = span > Math.PI ? 1 : 0;

    const p1 = polarToCartesian(cx, cy, rOuter, startAngle);
    const p2 = polarToCartesian(cx, cy, rOuter, ea);
    const p3 = polarToCartesian(cx, cy, rInner, ea);
    const p4 = polarToCartesian(cx, cy, rInner, startAngle);

    return [
      `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)}`,
      `A ${rOuter} ${rOuter} 0 ${largeArc} 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`,
      `L ${p3.x.toFixed(2)} ${p3.y.toFixed(2)}`,
      `A ${rInner} ${rInner} 0 ${largeArc} 0 ${p4.x.toFixed(2)} ${p4.y.toFixed(2)}`,
      "Z",
    ].join(" ");
  }

  function renderSunburst() {
    const node = state.currentNode;
    if (!node) return;

    const container = el.sunburstContainer;
    const legend = el.sunburstLegend;
    container.innerHTML = "";
    legend.innerHTML = "";

    const rootChart = node.chart;
    if (!rootChart.children || rootChart.children.length === 0) {
      container.innerHTML = `<div style="color:var(--muted)">This folder is empty.</div>`;
      return;
    }

    const size = 540;
    const cx = size / 2;
    const cy = size / 2;
    const innerR = 72;
    const maxLevels = 4;
    const ringW = (size / 2 - innerR - 14) / maxLevels;

    const svgNS = "http://www.w3.org/2000/svg";
    const svg = document.createElementNS(svgNS, "svg");
    svg.setAttribute("viewBox", `0 0 ${size} ${size}`);

    const centerGroup = document.createElementNS(svgNS, "g");
    centerGroup.setAttribute("class", "sb-center");

    const centerCircle = document.createElementNS(svgNS, "circle");
    centerCircle.setAttribute("cx", cx);
    centerCircle.setAttribute("cy", cy);
    centerCircle.setAttribute("r", innerR - 3);
    centerCircle.setAttribute("fill", "#1f2430");
    centerCircle.setAttribute("stroke", "#2b3142");
    centerGroup.appendChild(centerCircle);

    const centerTitle = document.createElementNS(svgNS, "text");
    centerTitle.setAttribute("x", cx);
    centerTitle.setAttribute("y", cy - 6);
    centerTitle.setAttribute("text-anchor", "middle");
    centerTitle.setAttribute("fill", "#e6eaf2");
    centerTitle.setAttribute("font-size", "13");
    centerTitle.setAttribute("font-weight", "600");
    centerGroup.appendChild(centerTitle);

    const centerSub = document.createElementNS(svgNS, "text");
    centerSub.setAttribute("x", cx);
    centerSub.setAttribute("y", cy + 14);
    centerSub.setAttribute("text-anchor", "middle");
    centerSub.setAttribute("fill", "#94a0b8");
    centerSub.setAttribute("font-size", "12");
    centerGroup.appendChild(centerSub);

    function setCenterText(title, sub) {
      centerTitle.textContent = title.length > 16 ? title.slice(0, 15) + "…" : title;
      centerSub.textContent = sub;
    }

    setCenterText(node.name, formatBytes(node.size));

    centerGroup.addEventListener("click", () => {
      if (node.breadcrumbs.length > 1) {
        loadNode(node.breadcrumbs[node.breadcrumbs.length - 2].id);
      }
    });

    const rowById = new Map(node.rows.map((r) => [r.id, r]));

    function drawRing(items, level, startAngle, endAngle, inheritedColor) {
      if (level > maxLevels || !items || items.length === 0) return;
      const total = items.reduce((s, it) => s + it.size, 0);
      if (total <= 0) return;

      const span = endAngle - startAngle;
      let cursor = startAngle;
      const r0 = innerR + (level - 1) * ringW;
      const r1 = r0 + ringW - 1.5;

      for (const item of items) {
        const angle = (item.size / total) * span;
        const nextCursor = cursor + angle;
        if (angle >= 0.012) {
          const fill =
            level === 1
              ? item.is_other
                ? "#334155"
                : hashColor(item.name, item.is_dir, item.category)
              : item.is_other
                ? "#334155"
                : inheritedColor;

          const path = document.createElementNS(svgNS, "path");
          path.setAttribute("d", arcPath(cx, cy, r0, r1, cursor, nextCursor));
          path.setAttribute("fill", fill);
          path.setAttribute("fill-opacity", (1 - (level - 1) * 0.14).toFixed(2));
          path.setAttribute("class", "sb-arc");

          const pct = node.size > 0 ? ((item.size / node.size) * 100).toFixed(1) : "0.0";
          path.addEventListener("mouseenter", (evt) => {
            setCenterText(item.name, `${formatBytes(item.size)} (${pct}%)`);
            showTooltip(evt, item.name, [
              `${formatBytes(item.size)} (${pct}% of current folder)`,
              item.is_dir ? `${formatNumber(item.file_count)} files` : item.category,
            ]);
          });
          path.addEventListener("mousemove", moveTooltip);
          path.addEventListener("mouseleave", () => {
            hideTooltip();
            setCenterText(node.name, formatBytes(node.size));
          });
          path.addEventListener("click", () => {
            hideTooltip();
            if (item.is_other || item.id == null) return;
            if (item.is_dir) {
              loadNode(item.id);
            } else {
              const rowInfo = rowById.get(item.id);
              setSelection({
                id: item.id,
                name: item.name,
                size: item.size,
                path: rowInfo ? rowInfo.path : `${node.path}/${item.name}`,
                is_dir: false,
                can_delete: rowInfo ? rowInfo.can_delete : true,
              });
            }
          });

          svg.appendChild(path);

          if (item.children && item.children.length > 0) {
            drawRing(item.children, level + 1, cursor, nextCursor, fill);
          }
        }
        cursor = nextCursor;
      }
    }

    drawRing(rootChart.children, 1, 0, Math.PI * 2, "#4f8cff");
    svg.appendChild(centerGroup);
    container.appendChild(svg);

    // Legend for top-level items
    const heading = document.createElement("h3");
    heading.textContent = "Top items in this folder";
    legend.appendChild(heading);

    for (const item of rootChart.children.slice(0, 25)) {
      const row = document.createElement("div");
      row.className = "legend-item";
      const color = item.is_other ? "#334155" : hashColor(item.name, item.is_dir, item.category);
      row.innerHTML = `
        <div class="legend-left">
          <span class="swatch" style="background:${color}"></span>
          <span class="legend-name">${escapeHtml(item.is_dir ? item.name + "/" : item.name)}</span>
        </div>
        <span class="legend-size">${formatBytes(item.size)}</span>
      `;
      row.addEventListener("click", () => {
        if (item.is_other || item.id == null) return;
        if (item.is_dir) {
          loadNode(item.id);
        } else {
          const rowInfo = rowById.get(item.id);
          setSelection({
            id: item.id,
            name: item.name,
            size: item.size,
            path: rowInfo ? rowInfo.path : `${node.path}/${item.name}`,
            is_dir: false,
            can_delete: rowInfo ? rowInfo.can_delete : true,
          });
        }
      });
      legend.appendChild(row);
    }
  }

  // --- Folder List ---
  function renderList() {
    const node = state.currentNode;
    if (!node) return;

    const filter = (el.listFilter.value || "").trim().toLowerCase();
    const sortMode = el.listSort.value;

    let rows = node.rows.filter((r) => !filter || r.name.toLowerCase().includes(filter));
    rows = [...rows].sort((a, b) => {
      if (sortMode === "size-asc") return a.size - b.size;
      if (sortMode === "name-asc") return a.name.localeCompare(b.name);
      if (sortMode === "files-desc") return b.file_count - a.file_count;
      return b.size - a.size;
    });

    el.listTbody.innerHTML = "";
    for (const row of rows) {
      const tr = document.createElement("tr");
      const color = hashColor(row.name, row.is_dir, row.category);
      const pct = Math.min(100, Math.max(0, row.percent));

      tr.innerHTML = `
        <td>
          <button class="item-link ${row.is_dir ? "is-dir" : ""}" data-open-id="${row.id}">
            <span class="swatch" style="background:${color}"></span>
            <span>${escapeHtml(row.is_dir ? row.name + "/" : row.name)}</span>
          </button>
        </td>
        <td class="col-bar">
          <div class="bar-wrap">
            <div class="bar-track"><div class="bar-fill" style="width:${pct.toFixed(1)}%;background:${color}"></div></div>
            <span class="bar-pct">${pct.toFixed(1)}%</span>
          </div>
        </td>
        <td class="num">${formatBytes(row.size)}</td>
        <td class="num">${formatNumber(row.file_count)}</td>
        <td class="col-actions">
          ${
            IS_STATIC
              ? '<span style="color:var(--muted);font-size:12px">Read-only</span>'
              : `<button class="btn btn-xs btn-secondary" data-finder-id="${row.id}">Reveal</button>
                 <button class="btn btn-xs btn-danger" data-trash-id="${row.id}" ${row.can_delete ? "" : "disabled title='Protected path'"}>Trash</button>`
          }
        </td>
      `;

      const openBtn = tr.querySelector("[data-open-id]");
      openBtn.addEventListener("click", () => {
        if (row.is_dir) loadNode(row.id);
      });

      if (!IS_STATIC) {
        tr.querySelector("[data-finder-id]").addEventListener("click", () => revealItem(row.id));
        const trashBtn = tr.querySelector("[data-trash-id]");
        if (row.can_delete) {
          trashBtn.addEventListener("click", () => promptTrash(row));
        }
      }

      el.listTbody.appendChild(tr);
    }

    el.listFooter.textContent =
      node.total_children > node.rows.length
        ? `Showing top ${formatNumber(rows.length)} of ${formatNumber(node.total_children)} items in this folder.`
        : `${formatNumber(rows.length)} items.`;
  }

  // --- Summary ---
  function renderSummary() {
    const summary = state.currentSummary;
    if (!summary) return;

    el.categoryStacked.innerHTML = "";
    el.categoryTbody.innerHTML = "";

    for (const cat of summary.categories) {
      const color = CATEGORY_COLORS[cat.category] || CATEGORY_COLORS.Other;
      if (cat.percent >= 0.4) {
        const seg = document.createElement("div");
        seg.className = "stacked-seg";
        seg.style.width = `${cat.percent}%`;
        seg.style.background = color;
        seg.title = `${cat.category}: ${formatBytes(cat.size)} (${cat.percent.toFixed(1)}%)`;
        el.categoryStacked.appendChild(seg);
      }

      const tr = document.createElement("tr");
      tr.innerHTML = `
        <td><span class="cat-pill"><span class="swatch" style="background:${color}"></span>${escapeHtml(cat.category)}</span></td>
        <td class="num">${formatNumber(cat.file_count)}</td>
        <td class="num">${formatBytes(cat.size)}</td>
        <td class="num">${cat.percent.toFixed(1)}%</td>
      `;
      el.categoryTbody.appendChild(tr);
    }

    el.largestTbody.innerHTML = "";
    for (const file of summary.largest_files) {
      const color = CATEGORY_COLORS[file.category] || CATEGORY_COLORS.Other;
      const tr = document.createElement("tr");
      tr.innerHTML = `
        <td>
          <div>${escapeHtml(file.name)}</div>
          <span class="file-subpath" title="${escapeHtml(file.path)}">${escapeHtml(file.path)}</span>
        </td>
        <td><span class="cat-pill"><span class="swatch" style="background:${color}"></span>${escapeHtml(file.category)}</span></td>
        <td class="num">${formatBytes(file.size)}</td>
        <td class="col-actions">
          ${
            IS_STATIC
              ? '<span style="color:var(--muted);font-size:12px">Read-only</span>'
              : `<button class="btn btn-xs btn-secondary" data-finder-id="${file.id}">Reveal</button>
                 <button class="btn btn-xs btn-danger" data-trash-id="${file.id}" ${file.can_delete ? "" : "disabled"}>Trash</button>`
          }
        </td>
      `;

      if (!IS_STATIC) {
        tr.querySelector("[data-finder-id]").addEventListener("click", () => revealItem(file.id));
        const trashBtn = tr.querySelector("[data-trash-id]");
        if (file.can_delete) {
          trashBtn.addEventListener("click", () => promptTrash(file));
        }
      }
      el.largestTbody.appendChild(tr);
    }
  }

  // --- Actions ---
  async function revealItem(id) {
    try {
      const res = await apiPost("/api/reveal", { id });
      showToast(res.message);
    } catch (err) {
      showToast(err.message, true);
    }
  }

  function promptTrash(item) {
    state.pendingTrash = item;
    el.trashName.textContent = item.name;
    el.trashSize.textContent = formatBytes(item.size);
    el.trashPath.textContent = item.path || "";
    el.trashModal.classList.remove("hidden");
  }

  async function confirmTrash() {
    const item = state.pendingTrash;
    if (!item) return;
    el.btnTrashConfirm.disabled = true;
    try {
      const res = await apiPost("/api/trash", { id: item.id });
      el.trashModal.classList.add("hidden");
      state.pendingTrash = null;
      showToast(`Moved to Trash — freed ${formatBytes(res.freed_bytes || 0)}.`);
      await loadInfo();
      await loadNode(state.currentId);
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el.btnTrashConfirm.disabled = false;
    }
  }

  async function rescanCurrent() {
    el.btnRescan.disabled = true;
    el.btnRescan.textContent = "Rescanning...";
    try {
      await apiPost("/api/rescan", { id: state.currentId });
      await loadInfo();
      await loadNode(state.currentId);
      showToast("Folder rescan complete.");
    } catch (err) {
      showToast(err.message, true);
    } finally {
      el.btnRescan.disabled = false;
      el.btnRescan.textContent = "Rescan folder";
    }
  }

  function openWarningsModal() {
    const info = state.info;
    if (!info) return;
    el.excludedList.innerHTML = info.excluded_paths.length
      ? info.excluded_paths.map((p) => `<li>${escapeHtml(p)}</li>`).join("")
      : "<li>None</li>";
    el.skippedCount.textContent = formatNumber(info.skipped_total);
    el.skippedList.innerHTML = info.skipped.length
      ? info.skipped.map((s) => `<li>${escapeHtml(s.path)} — ${escapeHtml(s.reason)}</li>`).join("")
      : "<li>No unreadable paths.</li>";
    el.warningsModal.classList.remove("hidden");
  }

  function escapeHtml(str) {
    return String(str)
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");
  }

  // --- Event wiring ---
  document.querySelectorAll(".tab").forEach((tab) => {
    tab.addEventListener("click", () => {
      document.querySelectorAll(".tab").forEach((t) => t.classList.remove("active"));
      document.querySelectorAll(".view").forEach((v) => v.classList.remove("active"));
      tab.classList.add("active");
      state.activeView = tab.dataset.view;
      document.getElementById(`view-${state.activeView}`).classList.add("active");
      renderAll();
    });
  });

  el.btnUp.addEventListener("click", () => {
    const crumbs = state.currentNode?.breadcrumbs || [];
    if (crumbs.length > 1) {
      loadNode(crumbs[crumbs.length - 2].id);
    }
  });

  el.btnRescan.addEventListener("click", rescanCurrent);
  el.btnWarnings.addEventListener("click", openWarningsModal);
  el.btnWarningsClose.addEventListener("click", () => el.warningsModal.classList.add("hidden"));
  el.btnTrashCancel.addEventListener("click", () => {
    state.pendingTrash = null;
    el.trashModal.classList.add("hidden");
  });
  el.btnTrashConfirm.addEventListener("click", confirmTrash);

  el.btnSelOpen.addEventListener("click", () => {
    if (state.selectedItem && state.selectedItem.is_dir) {
      loadNode(state.selectedItem.id);
    }
  });
  el.btnSelFinder.addEventListener("click", () => {
    if (state.selectedItem) revealItem(state.selectedItem.id);
  });
  el.btnSelTrash.addEventListener("click", () => {
    if (state.selectedItem) promptTrash(state.selectedItem);
  });
  el.btnSelClear.addEventListener("click", clearSelection);

  el.listFilter.addEventListener("input", renderList);
  el.listSort.addEventListener("change", renderList);

  let resizeTimer = null;
  window.addEventListener("resize", () => {
    if (state.activeView !== "treemap") return;
    clearTimeout(resizeTimer);
    resizeTimer = setTimeout(renderTreemap, 120);
  });

  async function waitForScan() {
    while (true) {
      const prog = await apiGet("/api/progress");
      if (prog.status === "ready") {
        el.scanOverlay.classList.add("hidden");
        return;
      }
      if (prog.status === "error") {
        el.scanOverlay.classList.add("hidden");
        throw new Error(prog.error || "Scan failed.");
      }
      el.scanOverlay.classList.remove("hidden");
      el.scanRoot.textContent = prog.root_path || "";
      el.scanBytes.textContent = formatBytes(prog.bytes_scanned);
      el.scanFiles.textContent = formatNumber(prog.files_scanned);
      el.scanDirs.textContent = formatNumber(prog.dirs_scanned);
      el.scanElapsed.textContent = `${((prog.elapsed_ms || 0) / 1000).toFixed(1)}s`;
      el.scanCurrentPath.textContent = prog.current_path || "";
      await new Promise((r) => setTimeout(r, 200));
    }
  }

  // Boot
  (async function init() {
    if (IS_STATIC) {
      el.snapshotBadge.classList.remove("hidden");
      el.btnExport.classList.add("hidden");
      el.btnRescan.classList.add("hidden");
    }
    try {
      if (!IS_STATIC) {
        await waitForScan();
      }
      await loadInfo();
      await loadNode(0);
    } catch (err) {
      el.rootMeta.textContent = `Error: ${err.message}`;
      showToast(err.message, true);
    }
  })();
})();
