(function () {
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");

  const groups = [
    ".hero-content > *",
    ".showcase",
    ".sources-strip",
    ".section-header",
    ".clean-grid > .clean-item",
    ".steps-grid > .step-item",
    ".mcp-steps > li",
    ".code-card",
    ".notes-wrap",
    "footer .footer-inner"
  ];

  const elements = [];
  groups.forEach(function (selector) {
    const items = document.querySelectorAll(selector);
    items.forEach(function (el, idx) {
      el.classList.add("reveal");
      const delay = Math.min(idx * 75, 420);
      el.style.setProperty("--reveal-delay", delay + "ms");
      elements.push(el);
    });
  });

  if (reduceMotion.matches || !("IntersectionObserver" in window)) {
    elements.forEach(function (el) {
      el.classList.add("is-visible");
    });
    return;
  }

  const observer = new IntersectionObserver(
    function (entries) {
      entries.forEach(function (entry) {
        if (!entry.isIntersecting) return;
        entry.target.classList.add("is-visible");
        observer.unobserve(entry.target);
      });
    },
    { threshold: 0.14, rootMargin: "0px 0px -6% 0px" }
  );

  elements.forEach(function (el) {
    observer.observe(el);
  });
})();
