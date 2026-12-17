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
    query: normalizeQuery(initialHighlight),
    rev: initialRev,
    attempt: 0,
    retryTimer: null,
    textHandler: null,
    retries: 0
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

  function normalizeQuery(value) {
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

  // Slide one text-layer page into a single normalized string while keeping a
  // map from every normalized character back to its span and original offset.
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

    // Drop line-break hyphenation ("computa- tional" -> "computational").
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
      outChars.push(joined.charAt(k));
      outMap.push(map[k]);
    }

    return { text: outChars.join(""), map: outMap, spans: spans };
  }

  function buildCandidates(query) {
    var candidates = [];
    function add(candidate) {
      candidate = String(candidate || "").replace(/^\s+|\s+$/g, "");
      if (!candidate) return;
      if (candidates.indexOf(candidate) !== -1) return;
      candidates.push(candidate);
    }

    add(query);

    var sentences = query.match(/[^.!?]+[.!?]*/g) || [];
    for (var s = 0; s < sentences.length; s += 1) {
      if (sentences[s].trim().length >= 12) add(sentences[s]);
    }

    var words = query.split(" ");
    var sizes = [8, 6, 5, 4, 3];
    for (var z = 0; z < sizes.length; z += 1) {
      var size = sizes[z];
      if (words.length <= size) continue;
      for (var start = 0; start + size <= words.length; start += 1) {
        var phrase = words.slice(start, start + size).join(" ");
        if (phrase.length >= 12) add(phrase);
      }
    }
    return candidates;
  }

  function findMatch(stream, query) {
    var candidates = buildCandidates(query);
    for (var i = 0; i < candidates.length; i += 1) {
      var index = stream.text.indexOf(candidates[i]);
      if (index !== -1) {
        return { start: index, end: index + candidates[i].length };
      }
    }
    return null;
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

  function attemptHighlight() {
    var pageEl = findPageElement(state.targetPage);
    if (!pageEl) return false;
    var layer = pageEl.querySelector(".textLayer");
    if (!layer) return false;
    var spans = collectSpans(layer);
    if (!spans.length) return false;
    var stream = buildStream(spans);
    if (!stream.text) return false;
    var match = findMatch(stream, state.query);
    if (!match) return false;
    var ranges = collectRanges(stream, match.start, match.end);
    var keys = Object.keys(ranges);
    for (var i = 0; i < keys.length; i += 1) {
      var range = ranges[keys[i]];
      wrapRange(stream.spans[Number(keys[i])], range.start, range.end);
    }
    var mark = pageEl.querySelector("mark.citeseek-highlight");
    if (mark && typeof mark.scrollIntoView === "function") {
      mark.scrollIntoView({ behavior: "smooth", block: "center" });
    }
    return !!mark;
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
    state.query = normalizeQuery(query);
    state.rev = rev;
    state.retries = 0;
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
    if (state.query) {
      startHighlight(state.targetPage, state.query, state.rev, false);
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
    state.query = normalizeQuery(query);
    if (!state.docLoaded) return;
    startHighlight(state.targetPage, state.query, state.rev, page > 0);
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
