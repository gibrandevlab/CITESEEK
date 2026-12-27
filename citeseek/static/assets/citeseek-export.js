/* CiteSeek citation export dialog + shared notifications.
   Loaded by index.html and collections.html before their inline scripts. */
(function (global) {
  "use strict";

  var FORMAT_LABELS = { apa: "APA", ieee: "IEEE", bibtex: "BibTeX" };
  var FORMAT_FILENAMES = {
    apa: "citations-apa.txt",
    ieee: "citations-ieee.txt",
    bibtex: "citations.bib",
  };
  var STYLE_ID = "cs-export-style";

  var backdrop = null;
  var modal = null;
  var titleEl = null;
  var subtitleEl = null;
  var statusEl = null;
  var preEl = null;
  var copyBtn = null;
  var downloadBtn = null;
  var retryBtn = null;
  var closeBtn = null;

  var state = null;
  var seq = 0;
  var lastFocused = null;
  var toastStack = null;

  function ensureStyle() {
    if (document.getElementById(STYLE_ID)) return;
    var style = document.createElement("style");
    style.id = STYLE_ID;
    style.textContent =
      ".cs-export-backdrop{position:fixed;inset:0;display:grid;place-items:center;padding:1rem;background:rgba(0,0,0,.48);z-index:70;}" +
      ".cs-export-backdrop[hidden]{display:none;}" +
      ".cs-export-modal{width:min(42rem,100%);max-height:min(82dvh,48rem);display:flex;flex-direction:column;gap:.35rem;padding:1.15rem 1.2rem;background:var(--surface);color:var(--text);border:1px solid var(--line);border-radius:16px;box-shadow:var(--shadow);}" +
      ".cs-export-modal h3{margin:0;font-size:1.05rem;line-height:1.35;}" +
      ".cs-export-subtitle{margin:0;color:var(--muted);font-size:.84rem;line-height:1.45;overflow-wrap:anywhere;}" +
      ".cs-export-text{margin:.6rem 0 0;padding:12px 14px;min-height:5rem;max-height:45dvh;overflow:auto;background:var(--bg);color:var(--text);border:1px solid var(--line);border-radius:10px;font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;font-size:.85rem;line-height:1.55;white-space:pre-wrap;overflow-wrap:anywhere;user-select:text;}" +
      ".cs-export-status{margin:.45rem 0 0;min-height:1.3rem;font-size:.85rem;line-height:1.45;color:var(--muted);overflow-wrap:anywhere;}" +
      ".cs-export-status[data-state='error']{color:var(--danger);}" +
      ".cs-export-status[data-state='success']{color:#2e9f63;}" +
      ".cs-export-actions{display:flex;flex-wrap:wrap;justify-content:flex-end;gap:.5rem;margin-top:.75rem;}" +
      ".cs-export-actions [hidden]{display:none !important;}" +
      ".cs-export-btn{padding:7px 13px;background:var(--surface);color:var(--text);border:1px solid var(--line);border-radius:99px;font:inherit;font-size:.83rem;line-height:1.35;cursor:pointer;text-decoration:none;}" +
      ".cs-export-btn:hover:not(:disabled){border-color:var(--accent);background:var(--surface-hover);}" +
      ".cs-export-btn:disabled{opacity:.55;cursor:default;}" +
      ".cs-export-btn.primary{background:var(--accent);border-color:var(--accent);color:var(--primary-fg);font-weight:600;}" +
      ".cs-export-btn.primary:hover:not(:disabled){background:var(--accent-hover);border-color:var(--accent-hover);}" +
      ".cs-export-trigger{padding:4px 12px;font-size:.78rem;}" +
      ".cs-toast-stack{position:fixed;right:16px;bottom:16px;z-index:75;display:grid;gap:8px;width:min(24rem,calc(100vw - 32px));pointer-events:none;}" +
      ".cs-toast{pointer-events:auto;display:flex;align-items:flex-start;gap:8px;padding:10px 12px;background:var(--surface);color:var(--text);border:1px solid var(--line);border-left:3px solid var(--accent);border-radius:10px;box-shadow:var(--shadow);font-size:.85rem;line-height:1.45;}" +
      ".cs-toast[data-severity='success']{border-left-color:#2e9f63;}" +
      ".cs-toast[data-severity='warning']{border-left-color:var(--warning);}" +
      ".cs-toast[data-severity='error']{border-left-color:var(--danger);}" +
      ".cs-toast-close{margin-left:auto;padding:0 4px;border:0;background:transparent;color:var(--muted);font-size:1rem;line-height:1;cursor:pointer;}";
    document.head.appendChild(style);
  }

  function ensureToastStack() {
    if (toastStack && toastStack.isConnected) return toastStack;
    toastStack = document.querySelector("#toast-stack, .toast-stack");
    if (toastStack) return toastStack;
    toastStack = document.createElement("div");
    toastStack.id = "cs-toast-stack";
    toastStack.className = "cs-toast-stack";
    toastStack.setAttribute("aria-live", "polite");
    document.body.appendChild(toastStack);
    return toastStack;
  }

  function notify(message, severity, timeout) {
    if (!message) return;
    ensureStyle();
    var stack = ensureToastStack();
    var toast = document.createElement("div");
    toast.className = "cs-toast";
    toast.dataset.severity = severity || "info";
    toast.setAttribute("role", severity === "error" ? "alert" : "status");
    var text = document.createElement("span");
    text.textContent = String(message);
    var close = document.createElement("button");
    close.type = "button";
    close.className = "cs-toast-close";
    close.textContent = "×";
    close.setAttribute("aria-label", "Tutup notifikasi");
    close.addEventListener("click", function () {
      toast.remove();
    });
    toast.appendChild(text);
    toast.appendChild(close);
    stack.appendChild(toast);
    while (stack.children.length > 5) stack.firstChild.remove();
    var ms = typeof timeout === "number" ? timeout : severity === "error" ? 9000 : 5000;
    global.setTimeout(function () {
      if (toast.isConnected) toast.remove();
    }, ms);
  }

  function formatLabel(format) {
    var key = String(format || "").toLowerCase();
    return FORMAT_LABELS[key] || key.toUpperCase() || "Sitasi";
  }

  function fallbackFilename(format) {
    return FORMAT_FILENAMES[String(format || "").toLowerCase()] || "citations.txt";
  }

  function setStatus(message, kind) {
    if (!statusEl) return;
    statusEl.textContent = message || "";
    statusEl.dataset.state = kind || "info";
  }

  function buildModal() {
    if (modal) return;
    ensureStyle();
    backdrop = document.createElement("div");
    backdrop.className = "cs-export-backdrop";
    backdrop.hidden = true;

    modal = document.createElement("div");
    modal.className = "cs-export-modal";
    modal.setAttribute("role", "dialog");
    modal.setAttribute("aria-modal", "true");
    modal.setAttribute("aria-labelledby", "cs-export-title");
    modal.tabIndex = -1;

    titleEl = document.createElement("h3");
    titleEl.id = "cs-export-title";
    subtitleEl = document.createElement("p");
    subtitleEl.className = "cs-export-subtitle";
    statusEl = document.createElement("p");
    statusEl.className = "cs-export-status";
    statusEl.setAttribute("role", "status");
    statusEl.setAttribute("aria-live", "polite");

    preEl = document.createElement("pre");
    preEl.className = "cs-export-text";
    preEl.tabIndex = 0;
    preEl.setAttribute("aria-label", "Teks sitasi");
    preEl.hidden = true;

    var actions = document.createElement("div");
    actions.className = "cs-export-actions";

    copyBtn = document.createElement("button");
    copyBtn.type = "button";
    copyBtn.className = "cs-export-btn primary";
    copyBtn.textContent = "Salin";
    copyBtn.hidden = true;
    copyBtn.addEventListener("click", copyCurrent);

    downloadBtn = document.createElement("button");
    downloadBtn.type = "button";
    downloadBtn.className = "cs-export-btn";
    downloadBtn.textContent = "Unduh";
    downloadBtn.hidden = true;
    downloadBtn.addEventListener("click", downloadCurrent);

    retryBtn = document.createElement("button");
    retryBtn.type = "button";
    retryBtn.className = "cs-export-btn primary";
    retryBtn.textContent = "Coba lagi";
    retryBtn.hidden = true;
    retryBtn.addEventListener("click", function () {
      if (state) loadCitation();
    });

    closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "cs-export-btn";
    closeBtn.textContent = "Tutup";
    closeBtn.addEventListener("click", closeExport);

    actions.appendChild(copyBtn);
    actions.appendChild(downloadBtn);
    actions.appendChild(retryBtn);
    actions.appendChild(closeBtn);

    modal.appendChild(titleEl);
    modal.appendChild(subtitleEl);
    modal.appendChild(preEl);
    modal.appendChild(statusEl);
    modal.appendChild(actions);
    backdrop.appendChild(modal);
    document.body.appendChild(backdrop);

    backdrop.addEventListener("click", function (event) {
      if (event.target === backdrop) closeExport();
    });
    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && backdrop && !backdrop.hidden) {
        event.preventDefault();
        closeExport();
      }
    });
  }

  function closeExport() {
    if (state && state.controller) {
      try {
        state.controller.abort();
      } catch (err) {
        /* already finished */
      }
    }
    state = null;
    seq += 1;
    if (backdrop) backdrop.hidden = true;
    if (lastFocused && typeof lastFocused.focus === "function") {
      try {
        lastFocused.focus();
      } catch (err) {
        /* element may be gone */
      }
    }
    lastFocused = null;
  }

  function resetContent() {
    preEl.textContent = "";
    preEl.hidden = true;
    copyBtn.hidden = true;
    copyBtn.disabled = false;
    copyBtn.textContent = "Salin";
    downloadBtn.hidden = true;
    downloadBtn.disabled = false;
    retryBtn.hidden = true;
    retryBtn.disabled = false;
    closeBtn.disabled = false;
  }

  function openExport(options) {
    ensureStyle();
    buildModal();
    var opts = options || {};
    var label = formatLabel(opts.format);

    if (state && state.controller) {
      try {
        state.controller.abort();
      } catch (err) {
        /* already finished */
      }
    }

    lastFocused = document.activeElement;
    seq += 1;
    state = { opts: opts, controller: new AbortController(), seq: seq, content: "", filename: "" };

    titleEl.textContent = "Ekspor sitasi " + label;
    subtitleEl.textContent = opts.subtitle || (opts.title ? "Untuk: " + String(opts.title) : "Siapkan sitasi untuk artikel ini.");
    resetContent();
    backdrop.hidden = false;
    closeBtn.focus();
    loadCitation();
  }

  async function loadCitation() {
    var current = state;
    if (!current) return;
    resetContent();
    var label = formatLabel(current.opts.format);
    setStatus("Menyiapkan sitasi " + label + "…", "info");

    var body = { format: String(current.opts.format || "").toLowerCase() };
    if (current.opts.paper) body.paper = current.opts.paper;
    if (current.opts.paperId) body.paper_id = current.opts.paperId;
    if (current.opts.collectionId) body.collection_id = current.opts.collectionId;

    try {
      var response;
      try {
        response = await fetch("/api/export/citations", {
          method: "POST",
          headers: { "Content-Type": "application/json", Accept: "application/json" },
          body: JSON.stringify(body),
          signal: current.controller.signal,
        });
      } catch (err) {
        if (err && err.name === "AbortError") return;
        throw new Error(
          "Tidak dapat terhubung ke server CiteSeek. Pastikan aplikasi masih berjalan, lalu coba lagi."
        );
      }

      var raw = await response.text();
      var data = null;
      if (raw && raw.trim()) {
        try {
          data = JSON.parse(raw);
        } catch (err) {
          data = null;
        }
      }
      if (seq !== current.seq || state !== current) return;

      if (!response.ok) {
        var detail = data && typeof data.error === "string" ? data.error.trim() : "";
        var message;
        if (response.status === 404) {
          message = detail || "Artikel untuk ekspor tidak ditemukan di penyimpanan CiteSeek.";
        } else if (response.status === 400) {
          message = detail || "Permintaan ekspor tidak valid.";
        } else if (response.status >= 500) {
          message =
            "Server gagal membuat sitasi (HTTP " + response.status + ")" +
            (detail ? ": " + detail : ". Silakan coba lagi.");
        } else {
          message = detail || "Ekspor sitasi gagal (HTTP " + response.status + ").";
        }
        throw new Error(message);
      }

      if (!data || typeof data.content !== "string" || !data.content.trim()) {
        throw new Error(
          "Server tidak mengembalikan teks sitasi. Coba lagi atau periksa kelengkapan metadata artikel."
        );
      }

      current.content = data.content;
      current.filename = data.filename || fallbackFilename(current.opts.format);
      preEl.textContent = data.content;
      preEl.hidden = false;
      copyBtn.hidden = false;
      downloadBtn.hidden = false;
      downloadBtn.textContent =
        String(current.opts.format).toLowerCase() === "bibtex" ? "Unduh .bib" : "Unduh .txt";
      retryBtn.hidden = true;
      setStatus(
        "Sitasi " + label + " berhasil dibuat. Salin ke papan klip atau unduh berkas " + current.filename + ".",
        "success"
      );
      notify("Sitasi " + label + " berhasil dibuat.", "success");
    } catch (err) {
      if (err && err.name === "AbortError") return;
      if (seq !== current.seq || state !== current) return;
      var errorMessage = err instanceof Error ? err.message : String(err);
      resetContent();
      retryBtn.hidden = false;
      setStatus(errorMessage, "error");
      notify(errorMessage, "error");
    }
  }

  function fallbackCopy(text) {
    var area = document.createElement("textarea");
    area.value = text;
    area.setAttribute("readonly", "");
    area.style.position = "fixed";
    area.style.top = "-1000px";
    area.style.opacity = "0";
    document.body.appendChild(area);
    area.select();
    var ok = false;
    try {
      ok = document.execCommand("copy");
    } catch (err) {
      ok = false;
    }
    area.remove();
    return ok;
  }

  async function copyCurrent() {
    var current = state;
    if (!current || !current.content) return;
    copyBtn.disabled = true;
    var copied = false;
    try {
      if (global.navigator && global.navigator.clipboard && global.isSecureContext) {
        await global.navigator.clipboard.writeText(current.content);
        copied = true;
      }
    } catch (err) {
      copied = false;
    }
    if (!copied) copied = fallbackCopy(current.content);

    if (copied) {
      copyBtn.textContent = "Tersalin ✓";
      setStatus("Sitasi berhasil disalin ke papan klip.", "success");
      notify("Sitasi disalin ke papan klip.", "success");
      global.setTimeout(function () {
        if (state === current) copyBtn.textContent = "Salin";
      }, 2000);
    } else {
      try {
        var range = document.createRange();
        range.selectNodeContents(preEl);
        var selection = global.getSelection();
        selection.removeAllRanges();
        selection.addRange(range);
        preEl.focus();
      } catch (err) {
        /* selection is a best-effort fallback */
      }
      var message =
        "Gagal menyalin otomatis. Teks sitasi sudah dipilih—tekan Ctrl+C (atau Cmd+C) untuk menyalin.";
      setStatus(message, "error");
      notify(message, "error");
    }
    copyBtn.disabled = false;
  }

  function downloadCurrent() {
    var current = state;
    if (!current || !current.content) return;
    try {
      var isBib = /\.bib$/i.test(current.filename);
      var blob = new Blob([current.content], {
        type: isBib ? "application/x-bibtex;charset=utf-8" : "text/plain;charset=utf-8",
      });
      var url = URL.createObjectURL(blob);
      var link = document.createElement("a");
      link.href = url;
      link.download = current.filename;
      link.rel = "noopener";
      link.style.display = "none";
      document.body.appendChild(link);
      link.click();
      link.remove();
      global.setTimeout(function () {
        URL.revokeObjectURL(url);
      }, 1000);
      setStatus("Berkas " + current.filename + " diunduh.", "success");
      notify("Berkas " + current.filename + " diunduh.", "success");
    } catch (err) {
      var message =
        "Unduhan gagal: " +
        (err instanceof Error ? err.message : String(err)) +
        ". Gunakan tombol Salin sebagai gantinya.";
      setStatus(message, "error");
      notify(message, "error");
    }
  }

  global.CiteSeekExport = {
    open: openExport,
    close: closeExport,
    notify: notify,
    formatLabel: formatLabel,
  };
})(window);
