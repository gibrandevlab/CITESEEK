/* CiteSeek shared shell: session sidebar (left), sources sidebar (right),
   loading animation helpers and the single reusable PDF viewer.
   Vanilla JS, no dependencies. Loaded by index.html and chat.html. */
(function (global) {
  "use strict";

  var WIDE_QUERY = "(min-width: 1200px)";
  var PREF_SESSIONS = "citeseek.sessions.open";
  var PREF_SOURCES = "citeseek.sources.open";

  var ICON_SEARCH =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><circle cx="11" cy="11" r="7"></circle><line x1="16.5" y1="16.5" x2="21" y2="21"></line></svg>';
  var ICON_CHAT =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"></path></svg>';
  var ICON_LEFT =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><polyline points="15 18 9 12 15 6"></polyline></svg>';
  var ICON_RIGHT =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><polyline points="9 18 15 12 9 6"></polyline></svg>';
  var ICON_SESSIONS =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><line x1="4" y1="7" x2="20" y2="7"></line><line x1="4" y1="12" x2="20" y2="12"></line><line x1="4" y1="17" x2="14" y2="17"></line></svg>';
  var ICON_SOURCES =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><line x1="4" y1="6" x2="20" y2="6"></line><line x1="4" y1="12" x2="20" y2="12"></line><line x1="4" y1="18" x2="20" y2="18"></line></svg>';

  function isWide() {
    return !!(global.matchMedia && global.matchMedia(WIDE_QUERY).matches);
  }

  function prefersReducedMotion() {
    return !!(global.matchMedia && global.matchMedia("(prefers-reduced-motion: reduce)").matches);
  }

  function readPref(key, fallback) {
    try {
      var raw = global.localStorage.getItem(key);
      if (raw === null) return fallback;
      return raw === "1";
    } catch (err) {
      return fallback;
    }
  }

  function writePref(key, value) {
    try {
      global.localStorage.setItem(key, value ? "1" : "0");
    } catch (err) {
      /* localStorage can be disabled; preference is simply not remembered. */
    }
  }

  function el(tag, text, className) {
    var node = document.createElement(tag);
    if (text !== undefined && text !== null) node.textContent = String(text);
    if (className) node.className = className;
    return node;
  }

  function clear(node) {
    while (node && node.firstChild) node.removeChild(node.firstChild);
  }

  // Remove page furniture that is commonly glued into extracted PDF text.
  // Repeated running lines are removed by the backend before chunking; these
  // patterns cover legacy chunks and snippets that already exist in history.
  function stripPageFurniture(value) {
    var text = String(value || "");
    text = text.replace(/\b\d{1,5}\s*\|\s*P\s*a\s*g\s*e\b/gi, " ");
    text = text.replace(/\|\s*P\s*a\s*g\s*e\b/gi, " ");
    text = text.replace(/\bVol\.?\s*\d+\s*(?:No\.?\s*\d+)?\s*\.?/gi, " ");
    text = text.replace(
      /\b(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|Jun(?:e)?|Jul(?:y)?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)\s*[-\u2013\u2014]\s*(?:Jan(?:uary)?|Feb(?:ruary)?|Mar(?:ch)?|Apr(?:il)?|May|Jun(?:e)?|Jul(?:y)?|Aug(?:ust)?|Sep(?:t(?:ember)?)?|Oct(?:ober)?|Nov(?:ember)?|Dec(?:ember)?)\s+\d{4}\b/gi,
      " "
    );
    text = text.replace(/\b(?:https?:\/\/|www\.|doi\.org\/)\S+/gi, " ");
    return text;
  }

  // Build a printable anchor from a citation/snippet so the PDF viewer can
  // find it in the text layer. The full citation is sent (up to ~1500 chars);
  // longer texts keep their beginning and end so the viewer can use anchors
  // at both ends. The middle is deliberately marked with an ellipsis.
  function buildHighlightAnchor(value) {
    var text = String(value || "");
    text = text.replace(/[\u2026]+/g, " ").replace(/\.{3,}/g, " ");
    text = text.replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1");
    text = text.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1");
    text = text.replace(/^\s{0,3}#{1,6}\s+/gm, " ");
    text = text.replace(/^\s{0,3}>\s?/gm, " ");
    text = text.replace(/^\s{0,3}(?:[-*+]|\d+[.)])\s+/gm, " ");
    text = text.replace(/[*_`~]{1,3}/g, " ");
    text = stripPageFurniture(text);
    text = text.replace(/\s+/g, " ").trim();
    if (!text) return "";
    var max = 1500;
    if (text.length <= max) return text;
    var marker = " \u2026 ";
    var half = Math.max(1, Math.floor((max - marker.length) / 2));
    var head = text.slice(0, half).replace(/\s+\S*$/, "").trim();
    var tail = text.slice(text.length - half).replace(/^\S*\s+/, "").trim();
    if (!head) head = text.slice(0, half).trim();
    if (!tail) tail = text.slice(text.length - half).trim();
    return head + marker + tail;
  }

  // The reused PDF iframe reports when its document (and companion script) is
  // ready. Only then is it safe to replace the highlight through postMessage.
  var viewerBridge = { key: null, rev: 0, ready: false };
  var viewerBridgeListening = false;

  function ensureViewerBridgeListener() {
    if (viewerBridgeListening) return;
    viewerBridgeListening = true;
    global.addEventListener("message", function (event) {
      var data = event.data;
      if (!data) return;
      var isReady = data.type === "citeseek:ready";
      var isMissing = data.type === "citeseek:highlight-missing";
      var isFound = data.type === "citeseek:highlight-found";
      if (!isReady && !isMissing && !isFound) return;
      var frame = document.querySelector("#cs-viewer-frame iframe");
      if (!frame || event.source !== frame.contentWindow) return;
      if (data.rev !== undefined && Number(data.rev) !== viewerBridge.rev) return;
      if (isReady) {
        viewerBridge.ready = true;
        return;
      }
      var messageEl = document.getElementById("cs-viewer-message");
      if (!messageEl) return;
      if (isMissing) {
        messageEl.textContent = data.message || "teks tidak ditemukan di halaman ini";
        messageEl.hidden = false;
      } else if (messageEl.textContent === "teks tidak ditemukan di halaman ini") {
        messageEl.textContent = "";
        messageEl.hidden = true;
      }
    });
  }

  function parseTimestamp(value) {
    if (!value) return null;
    var raw = String(value);
    // SQLite CURRENT_TIMESTAMP is UTC without a suffix; add one when missing.
    if (!/[zZ]$|[+-]\d\d:?\d\d$/.test(raw)) raw += "Z";
    var date = new Date(raw);
    return Number.isNaN(date.getTime()) ? null : date;
  }

  function relativeTime(value) {
    var date = parseTimestamp(value);
    if (!date) return "";
    var seconds = Math.max(0, Math.floor((Date.now() - date.getTime()) / 1000));
    if (seconds < 60) return "baru saja";
    var minutes = Math.floor(seconds / 60);
    if (minutes < 60) return minutes + " menit lalu";
    var hours = Math.floor(minutes / 60);
    if (hours < 24) return hours + " jam lalu";
    var days = Math.floor(hours / 24);
    if (days < 7) return days + " hari lalu";
    try {
      return date.toLocaleDateString("id-ID", { day: "numeric", month: "short", year: "numeric" });
    } catch (err) {
      return date.toISOString().slice(0, 10);
    }
  }

  function paperKey(paper) {
    if (!paper) return "paper:unknown";
    if (paper.id) return "id:" + String(paper.id);
    if (paper.doi) return "doi:" + String(paper.doi).trim().toLowerCase();
    return "title:" + String(paper.title || "").trim().toLowerCase().replace(/\s+/g, " ");
  }

  function hashKey(value) {
    var text = String(value);
    var hash = 5381;
    for (var i = 0; i < text.length; i += 1) {
      hash = ((hash << 5) + hash + text.charCodeAt(i)) >>> 0;
    }
    return hash.toString(36);
  }

  function domId(prefix, key) {
    var safe = String(key).replace(/[^A-Za-z0-9_-]/g, "_").slice(0, 48);
    return prefix + "-" + safe + "-" + hashKey(key);
  }

  function percentText(percent) {
    if (typeof percent === "number" && Number.isFinite(percent)) {
      return Math.round(Math.max(0, Math.min(1, percent)) * 100) + "%";
    }
    return "\u2026";
  }

  /** FLIP reorder shared by cards and the sources sidebar. */
  function flipReorder(container, orderedEls, animate) {
    var els = (orderedEls || []).filter(Boolean);
    if (!container || els.length === 0) return;
    var canAnimate =
      animate !== false && !prefersReducedMotion() && typeof global.Element !== "undefined" &&
      typeof global.Element.prototype.animate === "function";
    if (!canAnimate) {
      els.forEach(function (node) { container.appendChild(node); });
      return;
    }
    var first = new Map();
    els.forEach(function (node) { first.set(node, node.getBoundingClientRect()); });
    els.forEach(function (node) { container.appendChild(node); });
    els.forEach(function (node) {
      var before = first.get(node);
      if (!before) return;
      var after = node.getBoundingClientRect();
      var deltaY = before.top - after.top;
      if (Math.abs(deltaY) > 1) {
        node.animate(
          [{ transform: "translateY(" + deltaY + "px)" }, { transform: "translateY(0)" }],
          { duration: 220, easing: "cubic-bezier(0.2, 0.7, 0.2, 1)" }
        );
      }
    });
  }

  function mountSessionSidebar(options) {
    options = options || {};
    var currentKind = options.currentKind || "search";

    var aside = document.createElement("aside");
    aside.id = "cs-sessions";
    aside.className = "cs-sidebar";
    aside.setAttribute("aria-label", "Riwayat sesi");
    aside.innerHTML =
      '<div class="cs-side-head">' +
      '  <button type="button" class="cs-side-toggle" aria-expanded="false" aria-controls="cs-sessions-body" aria-label="Buka panel sesi">' + ICON_LEFT + "</button>" +
      '  <span class="cs-side-title">Sesi</span>' +
      '  <button type="button" class="cs-new-session">+ Sesi baru</button>' +
      "</div>" +
      '<div class="cs-side-body" id="cs-sessions-body">' +
      '  <div class="cs-filter" role="group" aria-label="Filter jenis sesi">' +
      '    <button type="button" data-kind="all" aria-pressed="true">Semua</button>' +
      '    <button type="button" data-kind="search" aria-pressed="false">Cari</button>' +
      '    <button type="button" data-kind="chat" aria-pressed="false">Chat</button>' +
      '    <button type="button" data-kind="relation" aria-pressed="false">Relasi</button>' +
      "  </div>" +
      '  <div class="cs-session-list" role="list"></div>' +
      '  <p class="cs-empty muted" hidden>Belum ada sesi.</p>' +
      "</div>";
    document.body.appendChild(aside);

    var backdrop = document.createElement("div");
    backdrop.id = "cs-sessions-backdrop";
    backdrop.className = "cs-backdrop";
    backdrop.hidden = true;
    document.body.appendChild(backdrop);

    var fab = document.createElement("button");
    fab.type = "button";
    fab.id = "cs-sessions-fab";
    fab.className = "cs-fab";
    fab.setAttribute("aria-label", "Buka panel sesi");
    fab.setAttribute("aria-expanded", "false");
    fab.setAttribute("aria-controls", "cs-sessions");
    fab.innerHTML = ICON_SESSIONS;
    document.body.appendChild(fab);

    var toggle = aside.querySelector(".cs-side-toggle");
    var newButton = aside.querySelector(".cs-new-session");
    var list = aside.querySelector(".cs-session-list");
    var empty = aside.querySelector(".cs-empty");
    var filterButtons = Array.prototype.slice.call(aside.querySelectorAll(".cs-filter button"));

    var sessions = [];
    var filter = "all";
    var activeId = null;
    var wide = isWide();
    var openPref = readPref(PREF_SESSIONS, true);
    var openMenu = null;

    function setOpen(open, persist) {
      if (wide) {
        aside.classList.toggle("cs-open", open);
        document.body.classList.toggle("cs-left-open", open);
        if (persist) {
          openPref = open;
          writePref(PREF_SESSIONS, open);
        }
      } else {
        aside.classList.toggle("cs-open", open);
        document.body.classList.remove("cs-left-open");
        backdrop.hidden = !open;
      }
      toggle.setAttribute("aria-expanded", String(open));
      toggle.setAttribute("aria-label", open ? "Tutup panel sesi" : "Buka panel sesi");
      fab.setAttribute("aria-expanded", String(open));
      fab.setAttribute("aria-label", open ? "Tutup panel sesi" : "Buka panel sesi");
    }

    function closeMenu() {
      if (openMenu) {
        openMenu.menu.hidden = true;
        openMenu.button.setAttribute("aria-expanded", "false");
        openMenu = null;
      }
    }

    function renderItem(session) {
      var item = el("div", null, "cs-session-item");
      item.setAttribute("role", "listitem");
      if (session.id === activeId) {
        item.classList.add("active");
        item.setAttribute("aria-current", "true");
      }

      var openButton = document.createElement("button");
      openButton.type = "button";
      openButton.className = "cs-session-open";
      openButton.setAttribute("aria-label", "Buka sesi: " + (session.title || session.question || ""));
      var icon = el("span", null, "cs-session-icon");
      icon.innerHTML = session.kind === "chat" ? ICON_CHAT : ICON_SEARCH;
      var text = el("span", null, "cs-session-text");
      text.appendChild(el("span", session.title || session.question || "(tanpa judul)", "cs-session-title"));
      text.appendChild(el("span", relativeTime(session.created_at), "cs-session-time"));
      openButton.appendChild(icon);
      openButton.appendChild(text);
      openButton.addEventListener("click", function () {
        closeMenu();
        openSession(session);
      });
      item.appendChild(openButton);

      var menuButton = document.createElement("button");
      menuButton.type = "button";
      menuButton.className = "cs-session-menu-btn";
      menuButton.setAttribute("aria-label", "Opsi sesi: " + (session.title || ""));
      menuButton.setAttribute("aria-haspopup", "true");
      menuButton.setAttribute("aria-expanded", "false");
      menuButton.textContent = "\u22ef";
      var menu = el("div", null, "cs-session-menu");
      menu.hidden = true;
      var deleteButton = el("button", "Hapus");
      deleteButton.type = "button";
      deleteButton.addEventListener("click", function (event) {
        event.stopPropagation();
        closeMenu();
        deleteSession(session, deleteButton);
      });
      menu.appendChild(deleteButton);
      menuButton.addEventListener("click", function (event) {
        event.stopPropagation();
        var willOpen = menu.hidden;
        closeMenu();
        if (willOpen) {
          menu.hidden = false;
          menuButton.setAttribute("aria-expanded", "true");
          openMenu = { menu: menu, button: menuButton };
        }
      });
      item.appendChild(menuButton);
      item.appendChild(menu);
      return item;
    }

    function render() {
      closeMenu();
      clear(list);
      var visible = sessions.filter(function (session) {
        return filter === "all" || session.kind === filter;
      });
      empty.hidden = visible.length > 0;
      if (visible.length === 0) {
        empty.textContent = sessions.length ? "Tidak ada sesi untuk filter ini." : "Belum ada sesi.";
      }
      visible.forEach(function (session) {
        list.appendChild(renderItem(session));
      });
    }

    function openSession(session) {
      activeId = session.id;
      render();
      if (session.kind !== currentKind) {
        var target = session.kind === "chat"
          ? "/chat?s=" + encodeURIComponent(session.id)
          : session.kind === "relation"
            ? "/hubungan?session=" + encodeURIComponent(session.id)
            : "/?s=" + encodeURIComponent(session.id);
        global.location.href = target;
        return;
      }
      if (!wide) setOpen(false, false);
      if (typeof options.onOpen === "function") options.onOpen(session);
    }

    async function deleteSession(session, button) {
      if (typeof global.confirm === "function" && !global.confirm("Hapus sesi ini?")) return;
      button.disabled = true;
      try {
        var response = await global.fetch("/api/sessions/" + encodeURIComponent(session.id), { method: "DELETE" });
        var data = {};
        try { data = await response.json(); } catch (err) { data = {}; }
        if (!response.ok) throw new Error(data.error || "Gagal menghapus sesi.");
        sessions = sessions.filter(function (item) { return item.id !== session.id; });
        if (activeId === session.id) activeId = null;
        if (typeof options.onDeleted === "function") options.onDeleted(session.id);
        render();
      } catch (err) {
        button.disabled = false;
        if (typeof global.alert === "function") global.alert(err instanceof Error ? err.message : String(err));
      }
    }

    async function refresh() {
      try {
        var response = await global.fetch("/api/sessions?limit=100");
        var data = await response.json();
        if (!response.ok) throw new Error(data.error || "Gagal memuat sesi.");
        sessions = Array.isArray(data.sessions) ? data.sessions : [];
        render();
      } catch (err) {
        sessions = [];
        clear(list);
        empty.hidden = false;
        empty.textContent = "Gagal memuat sesi.";
      }
      return sessions;
    }

    toggle.addEventListener("click", function () {
      setOpen(!aside.classList.contains("cs-open"), wide);
    });
    fab.addEventListener("click", function () {
      setOpen(!aside.classList.contains("cs-open"), false);
    });
    newButton.addEventListener("click", function () {
      closeMenu();
      if (!wide) setOpen(false, false);
      activeId = null;
      render();
      if (typeof options.onNew === "function") options.onNew();
    });
    backdrop.addEventListener("click", function () { setOpen(false, false); });
    filterButtons.forEach(function (button) {
      button.addEventListener("click", function () {
        filter = button.dataset.kind || "all";
        filterButtons.forEach(function (other) {
          other.setAttribute("aria-pressed", String(other === button));
        });
        render();
      });
    });
    document.addEventListener("click", function (event) {
      if (openMenu) {
        if (!openMenu.menu.contains(event.target) && !openMenu.button.contains(event.target)) closeMenu();
      }
    });

    var mq = global.matchMedia ? global.matchMedia(WIDE_QUERY) : null;
    if (mq && typeof mq.addEventListener === "function") {
      mq.addEventListener("change", function () {
        var nowWide = mq.matches;
        if (nowWide === wide) return;
        wide = nowWide;
        backdrop.hidden = true;
        setOpen(wide ? openPref : false, false);
      });
    }

    setOpen(wide ? openPref : false, false);

    return {
      refresh: refresh,
      setActive: function (id) {
        activeId = id || null;
        render();
      },
      setOpen: setOpen,
      isOpen: function () { return aside.classList.contains("cs-open"); },
      getSessions: function () { return sessions.slice(); },
      closeDrawer: function () {
        if (!wide && aside.classList.contains("cs-open")) {
          setOpen(false, false);
          return true;
        }
        return false;
      }
    };
  }

  function mountSourcesSidebar(options) {
    options = options || {};

    var aside = document.createElement("aside");
    aside.id = "cs-sources";
    aside.className = "cs-sidebar";
    aside.setAttribute("aria-label", "Sumber");
    aside.innerHTML =
      '<div class="cs-side-head">' +
      '  <button type="button" class="cs-side-toggle" aria-expanded="false" aria-controls="cs-sources-body" aria-label="Buka panel sumber">' + ICON_RIGHT + "</button>" +
      '  <span class="cs-side-title">Sumber</span>' +
      "</div>" +
      '<div class="cs-side-body" id="cs-sources-body">' +
      '  <div class="cs-src-loading" hidden>' +
      '    <div class="cs-loader"><span class="cs-spinner" aria-hidden="true"></span><span class="cs-src-phase"></span></div>' +
      '    <div class="cs-src-skeleton" aria-hidden="true"></div>' +
      "  </div>" +
      '  <div class="cs-source-list"></div>' +
      '  <p class="cs-src-empty muted" hidden>Belum ada sumber.</p>' +
      "</div>";
    document.body.appendChild(aside);

    var backdrop = document.createElement("div");
    backdrop.id = "cs-sources-backdrop";
    backdrop.className = "cs-backdrop";
    backdrop.hidden = true;
    document.body.appendChild(backdrop);

    var fab = document.createElement("button");
    fab.type = "button";
    fab.id = "cs-sources-fab";
    fab.className = "cs-fab";
    fab.setAttribute("aria-label", "Buka panel sumber");
    fab.setAttribute("aria-expanded", "false");
    fab.setAttribute("aria-controls", "cs-sources");
    fab.innerHTML = ICON_SOURCES;
    document.body.appendChild(fab);

    var toggle = aside.querySelector(".cs-side-toggle");
    var list = aside.querySelector(".cs-source-list");
    var loading = aside.querySelector(".cs-src-loading");
    var phase = aside.querySelector(".cs-src-phase");
    var skeleton = aside.querySelector(".cs-src-skeleton");
    var empty = aside.querySelector(".cs-src-empty");
    empty.hidden = false;

    var entries = new Map();
    var activeKey = null;
    var wide = isWide();
    var openPref = readPref(PREF_SOURCES, true);

    function setOpen(open, persist) {
      if (wide) {
        aside.classList.toggle("cs-open", open);
        document.body.classList.toggle("cs-right-open", open);
        if (persist) {
          openPref = open;
          writePref(PREF_SOURCES, open);
        }
      } else {
        aside.classList.toggle("cs-open", open);
        document.body.classList.remove("cs-right-open");
        backdrop.hidden = !open;
      }
      toggle.setAttribute("aria-expanded", String(open));
      toggle.setAttribute("aria-label", open ? "Tutup panel sumber" : "Buka panel sumber");
      fab.setAttribute("aria-expanded", String(open));
      fab.setAttribute("aria-label", open ? "Tutup panel sumber" : "Buka panel sumber");
    }

    function scrollToCard(cardId) {
      if (!cardId) return;
      var card = document.getElementById(cardId);
      if (!card) return;
      if (typeof card.scrollIntoView === "function") {
        card.scrollIntoView({ behavior: prefersReducedMotion() ? "auto" : "smooth", block: "center" });
      }
      card.classList.remove("cs-card-flash");
      // Restart the flash animation.
      void card.offsetWidth;
      card.classList.add("cs-card-flash");
      if (card._csFlashTimer) global.clearTimeout(card._csFlashTimer);
      card._csFlashTimer = global.setTimeout(function () {
        card.classList.remove("cs-card-flash");
      }, 1500);
    }

    function activate(key) {
      if (activeKey && entries.has(activeKey)) {
        entries.get(activeKey).button.classList.remove("active");
        entries.get(activeKey).button.removeAttribute("aria-current");
      }
      activeKey = key;
      if (activeKey && entries.has(activeKey)) {
        entries.get(activeKey).button.classList.add("active");
        entries.get(activeKey).button.setAttribute("aria-current", "true");
      }
    }

    function setPercent(entry, percent) {
      entry.percent = percent;
      entry.pctEl.textContent = percentText(percent);
      entry.pctEl.classList.toggle("pending", !(typeof percent === "number" && Number.isFinite(percent)));
    }

    function addItem(item) {
      if (!item) return null;
      var key = String(item.key);
      var entry = entries.get(key);
      if (!entry) {
        var button = document.createElement("button");
        button.type = "button";
        button.className = "cs-source-item";
        button.dataset.key = key;
        var title = el("span", item.title || "(tanpa judul)", "cs-source-title");
        title.title = item.title || "";
        var pct = el("span", "", "cs-source-pct");
        button.appendChild(title);
        button.appendChild(pct);
        entry = {
          key: key,
          cardId: item.cardId || null,
          title: item.title || "",
          percent: null,
          button: button,
          titleEl: title,
          pctEl: pct
        };
        button.addEventListener("click", function () {
          activate(key);
          scrollToCard(entry.cardId);
        });
        entries.set(key, entry);
        list.appendChild(button);
        setPercent(entry, item.percent);
      } else {
        if (item.cardId) entry.cardId = item.cardId;
        if (item.title) {
          entry.title = item.title;
          entry.titleEl.textContent = item.title;
          entry.titleEl.title = item.title;
        }
        if (item.percent !== undefined) setPercent(entry, item.percent);
      }
      empty.hidden = true;
      return entry;
    }

    function setPhase(text) {
      phase.textContent = text || "";
    }

    function setSkeleton(count) {
      clear(skeleton);
      var total = Math.max(0, Number(count) || 0);
      for (var i = 0; i < total; i += 1) {
        var row = el("div", null, "cs-skeleton");
        row.setAttribute("aria-hidden", "true");
        skeleton.appendChild(row);
      }
      skeleton.hidden = total === 0;
    }

    function startLoading(text, skeletonCount) {
      loading.hidden = false;
      setPhase(text || "");
      setSkeleton(skeletonCount || 0);
      empty.hidden = true;
    }

    function stopLoading() {
      loading.hidden = true;
      clear(skeleton);
    }

    function finalize(items, animate) {
      var orderedKeys = [];
      (items || []).forEach(function (item) {
        if (!item) return;
        var entry = addItem(item);
        if (!entry) return;
        if (item.cardId) entry.cardId = item.cardId;
        if (orderedKeys.indexOf(entry.key) === -1) orderedKeys.push(entry.key);
      });
      Array.from(entries.keys()).forEach(function (key) {
        if (orderedKeys.indexOf(key) === -1) {
          var entry = entries.get(key);
          entry.button.remove();
          entries.delete(key);
        }
      });
      flipReorder(
        list,
        orderedKeys.map(function (key) { return entries.get(key).button; }),
        animate
      );
      stopLoading();
      if (entries.size === 0) {
        empty.hidden = false;
        empty.textContent = options.emptyText || "Belum ada sumber.";
      } else {
        empty.hidden = true;
      }
      if (activeKey && !entries.has(activeKey)) {
        activeKey = null;
      }
    }

    function clearAll() {
      clear(list);
      entries = new Map();
      activeKey = null;
      stopLoading();
      empty.hidden = true;
    }

    toggle.addEventListener("click", function () {
      setOpen(!aside.classList.contains("cs-open"), wide);
    });
    fab.addEventListener("click", function () {
      setOpen(!aside.classList.contains("cs-open"), false);
    });
    backdrop.addEventListener("click", function () { setOpen(false, false); });

    var mq = global.matchMedia ? global.matchMedia(WIDE_QUERY) : null;
    if (mq && typeof mq.addEventListener === "function") {
      mq.addEventListener("change", function () {
        var nowWide = mq.matches;
        if (nowWide === wide) return;
        wide = nowWide;
        backdrop.hidden = true;
        setOpen(wide ? openPref : false, false);
      });
    }

    setOpen(wide ? openPref : false, false);

    return {
      startLoading: startLoading,
      setPhase: setPhase,
      setSkeleton: setSkeleton,
      stopLoading: stopLoading,
      addItem: addItem,
      finalize: finalize,
      clear: clearAll,
      setOpen: setOpen,
      isOpen: function () { return aside.classList.contains("cs-open"); },
      closeDrawer: function () {
        if (!wide && aside.classList.contains("cs-open")) {
          setOpen(false, false);
          return true;
        }
        return false;
      }
    };
  }

  function mountViewer() {
    if (!document.getElementById("cs-viewer")) {
      var backdrop = document.createElement("div");
      backdrop.id = "cs-viewer-backdrop";
      backdrop.className = "cs-viewer-backdrop";
      backdrop.hidden = true;
      document.body.appendChild(backdrop);

      var panel = document.createElement("aside");
      panel.id = "cs-viewer";
      panel.className = "cs-viewer";
      panel.hidden = true;
      panel.setAttribute("role", "dialog");
      panel.setAttribute("aria-modal", "false");
      panel.setAttribute("aria-labelledby", "cs-viewer-title");
      panel.innerHTML =
        '<div class="cs-viewer-head">' +
        '  <strong id="cs-viewer-title">PDF</strong>' +
        '  <span id="cs-viewer-meta" class="muted"></span>' +
        '  <button type="button" id="cs-viewer-close" aria-label="Tutup viewer PDF">\u2715</button>' +
        "</div>" +
        '<pre class="cs-viewer-quote" id="cs-viewer-quote" hidden></pre>' +
        '<p class="cs-viewer-message muted" id="cs-viewer-message" hidden></p>' +
        '<div class="cs-viewer-frame" id="cs-viewer-frame"></div>';
      document.body.appendChild(panel);
    }

    var panel = document.getElementById("cs-viewer");
    var backdrop = document.getElementById("cs-viewer-backdrop");
    var titleEl = document.getElementById("cs-viewer-title");
    var metaEl = document.getElementById("cs-viewer-meta");
    var quoteEl = document.getElementById("cs-viewer-quote");
    var messageEl = document.getElementById("cs-viewer-message");
    var frame = document.getElementById("cs-viewer-frame");
    var closeButton = document.getElementById("cs-viewer-close");
    var lastFocus = null;

    function open(opts) {
      opts = opts || {};
      if (panel.hidden) lastFocus = document.activeElement;
      titleEl.textContent = opts.title || "PDF";
      metaEl.textContent = opts.meta || "";
      quoteEl.textContent = opts.quote || "";
      quoteEl.hidden = !opts.quote;
      messageEl.textContent = opts.message || "";
      messageEl.hidden = !opts.message;
      var existing = frame.querySelector("iframe");
      if (opts.keepFrame) {
        /* Keep the current iframe document; only the surrounding panel changes. */
      } else if (opts.url) {
        if (!existing) {
          existing = document.createElement("iframe");
          existing.title = "Viewer PDF";
          frame.appendChild(existing);
        }
        existing.src = opts.url;
      } else if (existing) {
        existing.remove();
      }
      panel.hidden = false;
      backdrop.hidden = false;
      document.body.classList.add("cs-viewer-open");
      if (typeof closeButton.focus === "function") closeButton.focus();
    }

    function close() {
      if (panel.hidden) return;
      panel.hidden = true;
      backdrop.hidden = true;
      clear(frame);
      document.body.classList.remove("cs-viewer-open");
      if (lastFocus && typeof lastFocus.focus === "function" && document.contains(lastFocus)) {
        lastFocus.focus();
      }
      lastFocus = null;
    }

    closeButton.addEventListener("click", close);
    backdrop.addEventListener("click", close);

    return {
      open: open,
      close: close,
      isOpen: function () { return !panel.hidden; }
    };
  }

  function create(options) {
    options = options || {};
    var rawViewer = mountViewer();
    var sources = mountSourcesSidebar(options);
    var sessions = mountSessionSidebar({
      currentKind: options.kind || "search",
      onOpen: options.onOpenSession,
      onNew: options.onNewSession,
      onDeleted: options.onSessionDeleted
    });
    var sourcesWasOpen = false;

    function openViewer(opts) {
      if (!rawViewer.isOpen()) {
        sourcesWasOpen = sources.isOpen();
        if (sourcesWasOpen) sources.setOpen(false, false);
      }
      rawViewer.open(opts);
    }

    function closeViewer() {
      if (!rawViewer.isOpen()) return;
      rawViewer.close();
      if (sourcesWasOpen) sources.setOpen(true, false);
      sourcesWasOpen = false;
    }

    function openPdf(opts) {
      opts = opts || {};
      var page = opts.page;
      if (!page) {
        openViewer({
          title: opts.title || "PDF",
          quote: opts.quote || "",
          message: opts.message || "Nomor halaman tidak tersedia untuk kutipan ini."
        });
        return;
      }
      if (!opts.collectionId || !opts.docId) {
        openViewer({
          title: opts.title || "PDF",
          quote: opts.quote || "",
          message: opts.message || "Dokumen tidak memiliki id untuk membuka PDF."
        });
        return;
      }
      ensureViewerBridgeListener();
      var pdfUrl =
        "/api/collections/" +
        encodeURIComponent(opts.collectionId) +
        "/documents/" +
        encodeURIComponent(opts.docId) +
        "/pdf";
      var key = String(opts.collectionId) + "/" + String(opts.docId);
      var highlight = buildHighlightAnchor(opts.highlight || opts.quote || "");
      var existingFrame = document.querySelector("#cs-viewer-frame iframe");
      if (existingFrame && viewerBridge.ready && viewerBridge.key === key) {
        var nextRev = viewerBridge.rev + 1;
        viewerBridge.rev = nextRev;
        existingFrame.contentWindow.postMessage(
          {
            type: "citeseek:highlight",
            page: page,
            highlight: highlight,
            rev: nextRev
          },
          "*"
        );
        openViewer({
          keepFrame: true,
          title: opts.title || "PDF",
          meta: opts.meta || "Halaman " + page,
          quote: opts.quote || "",
          message: opts.message || ""
        });
        return;
      }
      var rev = viewerBridge.rev + 1;
      viewerBridge.key = key;
      viewerBridge.rev = rev;
      viewerBridge.ready = false;
      var viewerUrl =
        "/static/pdfjs/web/viewer.html?file=" +
        encodeURIComponent(pdfUrl) +
        "&page=" +
        encodeURIComponent(page) +
        "&highlight=" +
        encodeURIComponent(highlight) +
        "&rev=" +
        rev;
      openViewer({
        url: viewerUrl,
        title: opts.title || "PDF",
        meta: opts.meta || "Halaman " + page,
        quote: opts.quote || "",
        message: opts.message || ""
      });
    }

    document.addEventListener("keydown", function (event) {
      if (event.key !== "Escape") return;
      if (rawViewer.isOpen()) {
        event.preventDefault();
        closeViewer();
        return;
      }
      if (!isWide()) {
        var closed = false;
        if (sessions.closeDrawer()) closed = true;
        if (sources.closeDrawer()) closed = true;
        if (closed) event.preventDefault();
      }
    });

    sessions.refresh();

    return {
      sessions: sessions,
      sources: sources,
      viewer: {
        open: openViewer,
        close: closeViewer,
        isOpen: rawViewer.isOpen
      },
      openViewer: openViewer,
      closeViewer: closeViewer,
      openPdf: openPdf,
      paperKey: paperKey,
      domId: domId,
      flipReorder: flipReorder,
      relativeTime: relativeTime
    };
  }

  global.CiteSeekShell = {
    create: create,
    buildHighlightAnchor: buildHighlightAnchor,
    paperKey: paperKey,
    domId: domId,
    flipReorder: flipReorder,
    relativeTime: relativeTime
  };
})(window);
