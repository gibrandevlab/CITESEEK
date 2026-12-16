/* CiteSeek companion script for the official pdf.js viewer.
 * Reads ?page=<n>&highlight=<text>, jumps to the page, then wraps matching
 * text-layer spans in <mark class="citeseek-highlight">.
 */
(function () {
  "use strict";

  var params = new URLSearchParams(window.location.search);
  var pageParam = parseInt(params.get("page") || "0", 10);
  var highlightRaw = params.get("highlight") || "";
  var highlight = normalize(highlightRaw).toLowerCase();
  if (!pageParam && !highlight) return;
  var pageNumber = pageParam > 0 ? pageParam : 1;
  var markedPage = null;

  function normalize(value) {
    return String(value || "").replace(/\s+/g, " ").trim();
  }

  function injectStyle() {
    if (document.getElementById("citeseek-highlight-style")) return;
    var style = document.createElement("style");
    style.id = "citeseek-highlight-style";
    style.textContent =
      "mark.citeseek-highlight{background:#ffe169;color:#111;padding:0;border-radius:2px;}" +
      "mark.citeseek-highlight span{color:#111!important;}";
    (document.head || document.documentElement).appendChild(style);
  }

  function wrapSpan(span) {
    if (!span || !span.parentNode || span.closest("mark.citeseek-highlight")) return;
    var mark = document.createElement("mark");
    mark.className = "citeseek-highlight";
    span.parentNode.insertBefore(mark, span);
    mark.appendChild(span);
  }

  function highlightSpans(spans) {
    for (var i = 0; i < spans.length; i += 1) {
      var single = normalize(spans[i].textContent).toLowerCase();
      if (!single) continue;
      if (single.indexOf(highlight) !== -1) {
        wrapSpan(spans[i]);
        return true;
      }
      var joined = single;
      for (var j = i + 1; j < spans.length; j += 1) {
        var next = normalize(spans[j].textContent).toLowerCase();
        if (!next) continue;
        joined += " " + next;
        if (joined.indexOf(highlight) !== -1) {
          for (var k = i; k <= j; k += 1) wrapSpan(spans[k]);
          return true;
        }
      }
    }
    return false;
  }

  function tryApply() {
    var app = window.PDFViewerApplication;
    if (!app || !app.pdfDocument) return;
    if (pageParam > 0) {
      try {
        if (app.pdfViewer && app.pdfViewer.currentPageNumber !== pageNumber) {
          app.page = pageNumber;
        }
      } catch (_err) {
        /* viewer not ready yet */
      }
    }
    if (!highlight) return;
    if (markedPage === pageNumber) return;
    var pageEl = document.querySelector(
      '.page[data-page-number="' + pageNumber + '"]'
    );
    if (!pageEl) return;
    var layer = pageEl.querySelector(".textLayer");
    if (!layer) return;
    var spans = Array.prototype.slice.call(layer.querySelectorAll("span"));
    if (!spans.length) return;
    if (!highlightSpans(spans)) return;
    markedPage = pageNumber;
    var mark = pageEl.querySelector("mark.citeseek-highlight");
    if (mark && mark.scrollIntoView) {
      window.setTimeout(function () {
        mark.scrollIntoView({ behavior: "smooth", block: "center" });
      }, 120);
    }
  }

  function attach(app) {
    if (!app || !app.eventBus) return;
    ["documentloaded", "pagerendered", "textlayerrendered"].forEach(function (name) {
      app.eventBus.on(name, function () {
        window.setTimeout(tryApply, 60);
      });
    });
  }

  var attached = false;
  var timer = window.setInterval(function () {
    var app = window.PDFViewerApplication;
    if (app && app.eventBus) {
      if (!attached) {
        attached = true;
        attach(app);
      }
      injectStyle();
      tryApply();
      if (markedPage === pageNumber || (!highlight && app.pdfDocument)) {
        window.clearInterval(timer);
      }
    }
  }, 250);
})();
