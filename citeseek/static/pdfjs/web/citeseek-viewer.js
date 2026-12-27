/* CiteSeek companion script for the official pdf.js viewer.
 * Reads ?page=<n>&highlight=<text>&rev=<n> (or #page=<n>), jumps to the page
 * once the document is loaded, waits for the target page's text layer, then
 * wraps the matching text in <mark class="citeseek-highlight">.
 * The parent CiteSeek shell can send {type:"citeseek:highlight", page,
 * highlight, rev} through postMessage to replace the highlight in place.
 */
(function () {
  "use strict";

  var params = new URLSearchParams(window.location.search);
  var initialRev = parseRev(params.get("rev"));
  var initialPage = parsePage(params.get("page")) || parseHashPage();
  var initialHighlight = params.get("highlight") || "";

  var RETRY_MS = 500;
  var MAX_RETRIES = 8;
  var SEARCH_CHAR = /[\p{L}\p{N}]/u;

  var LIGATURES = {
    "\uFB00": "ff",
    "\uFB01": "fi",
    "\uFB02": "fl",
    "\uFB03": "ffi",
    "\uFB04": "ffl",
    "\uFB05": "st",
    "\uFB06": "st"
  };
  var CHAR_MAP = {
    "\u2018": "'",
    "\u2019": "'",
    "\u201A": "'",
    "\u201B": "'",
    "\u201C": '"',
    "\u201D": '"',
    "\u201E": '"',
    "\u2013": "-",
    "\u2014": "-",
    "\u2212": "-",
    "\u00A0": " "
  };

  var state = {
    app: null,
    eventBus: null,
    docLoaded: false,
    pageApplied: false,
    readySent: false,
    targetPage: initialPage || 0,
    rawQuery: initialHighlight,
    query: "",
    queryText: "",
    hasGap: false,
    rev: initialRev,
    attempt: 0,
    retryTimer: null,
    textHandler: null,
    retries: 0,
    missingSent: false
  };

  function parsePage(value) {
    var n = parseInt(value, 10);
    return isFinite(n) && n > 0 ? n : 0;
  }

  function parseRev(value) {
    var n = parseInt(value, 10);
    return isFinite(n) && n > 0 ? n : 0;
  }

  function parseHashPage() {
    var match = /(?:^#|&)page=(\d+)/.exec(window.location.hash || "");
    return match ? parsePage(match[1]) : 0;
  }

  function isWhitespaceChar(ch) {
    return /\s/.test(ch) || ch === "\u2026";
  }

  function foldChar(ch) {
    if (ch === "\u00AD") return "";
    if (CHAR_MAP[ch] !== undefined) ch = CHAR_MAP[ch];
    if (LIGATURES[ch]) return LIGATURES[ch];
    return ch.toLowerCase();
  }

  function isSearchChar(ch) {
    return SEARCH_CHAR.test(ch);
  }

  function normalizeQueryText(value) {
    var text = String(value || "");
    text = text.replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1");
    text = text.replace(/\[([^\]]+)\]\([^)]*\)/g, "$1");
    text = text.replace(/^\s{0,3}#{1,6}\s+/gm, " ");
    text = text.replace(/^\s{0,3}>\s?/gm, " ");
    text = text.replace(/^\s{0,3}(?:[-*+]|\d+[.)])\s+/gm, " ");
    text = text.replace(/[*_`~]{1,3}/g, " ");
    var out = "";
    var prevSpace = true;
    for (var i = 0; i < text.length; i += 1) {
      var ch = text.charAt(i);
      if (isWhitespaceChar(ch)) {
        if (!prevSpace) {
          out += " ";
          prevSpace = true;
        }
        continue;
      }
      var folded = foldChar(ch);
      if (!folded) continue;
      out += folded;
      prevSpace = false;
    }
    return out.trim().replace(/- (?=[a-z])/g, "");
  }

  function normalizeQuery(value) {
    var text = normalizeQueryText(value);
    var out = "";
    for (var i = 0; i < text.length; i += 1) {
      var ch = text.charAt(i);
      if (isSearchChar(ch)) out += ch;
    }
    return out;
  }

  function injectStyle() {
    if (document.getElementById("citeseek-highlight-style")) return;
    // The official viewer CSP is style-src 'self', so an inline <style> is
    // blocked. Load a same-origin stylesheet instead.
    var link = document.createElement("link");
    link.id = "citeseek-highlight-style";
    link.rel = "stylesheet";
    link.href = "citeseek-viewer.css";
    (document.head || document.documentElement).appendChild(link);
  }

  function findPageElement(pageNumber) {
    return document.querySelector('.page[data-page-number="' + pageNumber + '"]');
  }

  function collectSpans(layer) {
    var all = layer.querySelectorAll("span");
    var spans = [];
    for (var i = 0; i < all.length; i += 1) {
      var span = all[i];
      if (span.querySelector && span.querySelector("span")) continue;
      if (!span.textContent) continue;
      spans.push(span);
    }
    return spans;
  }

  // Slide one text-layer page into a lowercase alphanumeric-only search string
  // while keeping a map from every search character back to its span and
  // original offset. Spaces and punctuation are intentionally discarded.
  function buildStream(spans) {
    var chars = [];
    var map = [];
    var prevSpace = true;

    function pushSpace() {
      if (!prevSpace) {
        chars.push(" ");
        map.push(null);
        prevSpace = true;
      }
    }

    for (var s = 0; s < spans.length; s += 1) {
      var text = spans[s].textContent || "";
      if (!text) continue;
      if (chars.length && !prevSpace && !isWhitespaceChar(text.charAt(0))) {
        pushSpace();
      }
      for (var i = 0; i < text.length; i += 1) {
        var ch = text.charAt(i);
        if (isWhitespaceChar(ch)) {
          pushSpace();
          continue;
        }
        var folded = foldChar(ch);
        if (!folded) continue;
        if (folded === " ") {
          pushSpace();
          continue;
        }
        for (var j = 0; j < folded.length; j += 1) {
          chars.push(folded.charAt(j));
          map.push({ span: s, char: i });
        }
        prevSpace = false;
      }
    }

    var joined = chars.join("");
    if (joined.charAt(joined.length - 1) === " ") {
      joined = joined.slice(0, -1);
      map.pop();
    }

    // Drop line-break hyphenation ("computa- tional" -> "computational") and
    // then keep only letters/digits. Dropping the remaining punctuation and
    // spaces makes extraction differences such as "Re source" harmless.
    var outChars = [];
    var outMap = [];
    for (var k = 0; k < joined.length; k += 1) {
      if (
        joined.charAt(k) === "-" &&
        joined.charAt(k + 1) === " " &&
        /[a-z]/.test(joined.charAt(k + 2))
      ) {
        k += 1;
        continue;
      }
      var searchChar = joined.charAt(k);
      if (!isSearchChar(searchChar)) continue;
      outChars.push(searchChar);
      outMap.push(map[k]);
    }

    return { text: outChars.join(""), map: outMap, spans: spans };
  }

  function buildCandidates(queryText) {
    var candidates = [];
    function add(candidate) {
      var key = normalizeQuery(candidate);
      if (key.length < 25) return;
      if (candidates.indexOf(key) !== -1) return;
      candidates.push(key);
    }

    add(queryText);

    var sentences = String(queryText || "").match(/[^.!?]+[.!?]*/g) || [];
    for (var s = 0; s < sentences.length; s += 1) {
      add(sentences[s]);
    }

    var words = String(queryText || "").split(" ");
    var sizes = [12, 10, 8, 6, 5, 4, 3];
    for (var z = 0; z < sizes.length; z += 1) {
      var size = sizes[z];
      if (words.length <= size) continue;
      for (var start = 0; start + size <= words.length; start += 1) {
        var phrase = words.slice(start, start + size).join(" ");
        add(phrase);
      }
    }
    return candidates;
  }

  function findAnchorMatch(stream, query, hasGap) {
    var length = query.length;
    if (!length) return null;
    var text = stream.text;
    if (length < 80) {
      var exact = text.indexOf(query);
      return exact === -1 ? null : { start: exact, end: exact + length };
    }

    // 48 is inside the requested 40-60 character anchor range. The start and
    // end anchors bridge spacing, punctuation, and minor extraction changes
    // between lopdf and PDF.js without searching for a large exact substring.
    var size = 48;
    var startAnchor = query.slice(0, size);
    var endAnchor = query.slice(length - size);
    var maxSpan = Math.ceil(length * 1.5);
    var startPos = text.indexOf(startAnchor);
    while (startPos !== -1) {
      var endPos = text.indexOf(endAnchor, startPos + 1);
      if (endPos === -1) {
        return { start: startPos, end: Math.min(text.length, startPos + length) };
      }
      if (hasGap || endPos + size - startPos <= maxSpan) {
        return { start: startPos, end: endPos + size };
      }
      startPos = text.indexOf(startAnchor, startPos + 1);
    }
    return null;
  }

  function isWordBoundary(stream, index) {
    var mapped = stream.map[index];
    if (!mapped) return false;
    var span = stream.spans[mapped.span];
    var text = span && span.textContent ? span.textContent : "";
    if (mapped.char <= 0) return true;
    var previous = foldChar(text.charAt(mapped.char - 1));
    if (!previous) return true;
    return !isSearchChar(previous.charAt(0));
  }

  function findFallbackMatch(stream, queryText) {
    var candidates = buildCandidates(queryText);
    for (var i = 0; i < candidates.length; i += 1) {
      var from = 0;
      while (from <= stream.text.length - candidates[i].length) {
        var index = stream.text.indexOf(candidates[i], from);
        if (index === -1) break;
        if (isWordBoundary(stream, index)) {
          return { start: index, end: index + candidates[i].length };
        }
        from = index + 1;
      }
    }
    return null;
  }

  function findMatch(stream, query, queryText, hasGap) {
    var anchored = findAnchorMatch(stream, query, hasGap);
    if (anchored) return anchored;
    return findFallbackMatch(stream, queryText);
  }

  function clearHighlights(root) {
    var scope = root || document;
    var marks = scope.querySelectorAll
      ? scope.querySelectorAll("mark.citeseek-highlight")
      : [];
    for (var i = marks.length - 1; i >= 0; i -= 1) {
      var mark = marks[i];
      var parent = mark.parentNode;
      if (!parent) continue;
      while (mark.firstChild) parent.insertBefore(mark.firstChild, mark);
      parent.removeChild(mark);
    }
    var layers = scope.querySelectorAll ? scope.querySelectorAll(".textLayer span") : [];
    for (var j = 0; j < layers.length; j += 1) {
      if (typeof layers[j].normalize === "function") layers[j].normalize();
    }
  }

  function wrapTextSegment(node, start, end) {
    var range = document.createRange();
    range.setStart(node, start);
    range.setEnd(node, end);
    var mark = document.createElement("mark");
    mark.className = "citeseek-highlight";
    try {
      range.surroundContents(mark);
    } catch (_err) {
      mark.appendChild(range.extractContents());
      range.insertNode(mark);
    }
  }

  function wrapRange(span, start, end) {
    var walker = document.createTreeWalker(span, NodeFilter.SHOW_TEXT, null);
    var nodes = [];
    while (walker.nextNode()) nodes.push(walker.currentNode);
    var offset = 0;
    for (var i = 0; i < nodes.length; i += 1) {
      var node = nodes[i];
      var length = node.nodeValue.length;
      var nodeStart = offset;
      var nodeEnd = offset + length;
      offset = nodeEnd;
      var from = Math.max(start, nodeStart) - nodeStart;
      var to = Math.min(end, nodeEnd) - nodeStart;
      if (from < to) wrapTextSegment(node, from, to);
    }
  }

  function collectRanges(stream, start, end) {
    var ranges = {};
    for (var i = start; i < end; i += 1) {
      var mapped = stream.map[i];
      if (!mapped) continue;
      var range = ranges[mapped.span];
      if (!range) {
        ranges[mapped.span] = { start: mapped.char, end: mapped.char + 1 };
      } else {
        if (mapped.char < range.start) range.start = mapped.char;
        if (mapped.char + 1 > range.end) range.end = mapped.char + 1;
      }
    }
    return ranges;
  }

  function sendParentMessage(data) {
    try {
      if (window.parent && window.parent !== window) {
        window.parent.postMessage(data, "*");
      }
    } catch (_err) {
      /* hosting page is not the CiteSeek shell */
    }
  }

  function sendMissing() {
    if (state.missingSent) return;
    state.missingSent = true;
    sendParentMessage({
      type: "citeseek:highlight-missing",
      rev: state.rev,
      message: "teks tidak ditemukan di halaman ini"
    });
  }

  function sendFound() {
    sendParentMessage({ type: "citeseek:highlight-found", rev: state.rev });
  }

  function attemptHighlight() {
    var pageEl = findPageElement(state.targetPage);
    if (!pageEl) return false;
    var layer = pageEl.querySelector(".textLayer");
    if (!layer) return false;
    var spans = collectSpans(layer);
    if (!spans.length) return false;
    var stream = buildStream(spans);
    if (!stream.text) return false;
    var match = findMatch(stream, state.query, state.queryText, state.hasGap);
    if (!match) {
      sendMissing();
      return false;
    }
    var ranges = collectRanges(stream, match.start, match.end);
    var keys = Object.keys(ranges);
    for (var i = 0; i < keys.length; i += 1) {
      var range = ranges[keys[i]];
      wrapRange(stream.spans[Number(keys[i])], range.start, range.end);
    }
    var mark = pageEl.querySelector("mark.citeseek-highlight");
    if (!mark) {
      sendMissing();
      return false;
    }
    if (typeof mark.scrollIntoView === "function") {
      mark.scrollIntoView({ behavior: "smooth", block: "center" });
    }
    sendFound();
    return true;
  }

  function stopAttempt() {
    if (state.retryTimer !== null) {
      window.clearTimeout(state.retryTimer);
      state.retryTimer = null;
    }
    if (state.textHandler && state.eventBus) {
      state.eventBus.off("textlayerrendered", state.textHandler);
    }
    state.textHandler = null;
  }

  function waitForTextLayer(token) {
    if (token !== state.attempt) return;
    var pageEl = findPageElement(state.targetPage);
    if (pageEl) {
      var layer = pageEl.querySelector(".textLayer");
      if (layer && collectSpans(layer).length) {
        stopAttempt();
        // Success or failure, this attempt is over: no timers remain.
        attemptHighlight();
        return;
      }
    }

    if (!state.textHandler && state.eventBus) {
      state.textHandler = function (evt) {
        if (evt && evt.pageNumber !== undefined && evt.pageNumber !== state.targetPage) {
          return;
        }
        if (token !== state.attempt) return;
        stopAttempt();
        waitForTextLayer(token);
      };
      state.eventBus.on("textlayerrendered", state.textHandler);
    }

    if (state.retryTimer === null) {
      if (state.retries >= MAX_RETRIES) {
        stopAttempt();
        sendMissing();
        return;
      }
      state.retries += 1;
      state.retryTimer = window.setTimeout(function () {
        state.retryTimer = null;
        if (token !== state.attempt) return;
        waitForTextLayer(token);
      }, RETRY_MS);
    }
  }

  function startHighlight(page, query, rev, navigate) {
    state.attempt += 1;
    var token = state.attempt;
    stopAttempt();
    clearHighlights(document);
    state.targetPage =
      page > 0
        ? page
        : state.app && state.app.pdfViewer && state.app.pdfViewer.currentPageNumber
          ? state.app.pdfViewer.currentPageNumber
          : 1;
    var rawQuery = String(query || "");
    state.rawQuery = rawQuery;
    state.queryText = normalizeQueryText(rawQuery);
    state.query = normalizeQuery(rawQuery);
    state.hasGap = rawQuery.indexOf("\u2026") !== -1;
    state.rev = rev;
    state.retries = 0;
    state.missingSent = false;
    if (!state.docLoaded) return;
    if (navigate && state.targetPage > 0) {
      try {
        if (state.app.pdfViewer.currentPageNumber !== state.targetPage) {
          state.app.page = state.targetPage;
        }
      } catch (_err) {
        /* viewer not ready yet */
      }
    }
    if (!state.query) return;
    waitForTextLayer(token);
  }

  function sendReady() {
    if (state.readySent) return;
    state.readySent = true;
    try {
      if (window.parent && window.parent !== window) {
        window.parent.postMessage({ type: "citeseek:ready", rev: initialRev }, "*");
      }
    } catch (_err) {
      /* hosting page is not the CiteSeek shell */
    }
  }

  function onDocumentLoaded() {
    if (state.docLoaded) return;
    state.docLoaded = true;
    if (state.targetPage > 0 && !state.pageApplied) {
      state.pageApplied = true;
      try {
        if (state.app.pdfViewer.currentPageNumber !== state.targetPage) {
          state.app.page = state.targetPage;
        }
      } catch (_err) {
        /* ignore and let pdf.js keep its own page */
      }
    }
    sendReady();
    if (state.rawQuery) {
      startHighlight(state.targetPage, state.rawQuery, state.rev, false);
    }
  }

  function onMessage(event) {
    var data = event.data;
    if (!data || data.type !== "citeseek:highlight") return;
    var rev = parseRev(data.rev);
    var page = parsePage(data.page);
    var query = data.highlight || "";
    if (!page && !query) return;
    if (rev === 0) rev = state.rev + 1;
    if (rev <= state.rev) return;
    state.rev = rev;
    if (page > 0) state.targetPage = page;
    state.rawQuery = query;
    if (!state.docLoaded) return;
    startHighlight(state.targetPage, query, state.rev, page > 0);
  }

  function init() {
    injectStyle();
    var app = window.PDFViewerApplication;
    if (!app || !app.eventBus) return;
    state.app = app;
    state.eventBus = app.eventBus;
    if (app.pdfDocument) {
      onDocumentLoaded();
    } else {
      app.eventBus.on("documentloaded", onDocumentLoaded, { once: true });
    }
  }

  window.addEventListener("message", onMessage);
  injectStyle();

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init, { once: true });
  } else {
    init();
  }
})();
