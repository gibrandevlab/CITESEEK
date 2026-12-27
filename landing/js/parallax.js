(function () {
  const stage = document.querySelector(".hero-visual-stage");
  const scene = document.querySelector(".px-scene");
  const word = stage ? stage.querySelector(".px-word") : null;
  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const finePointer = window.matchMedia("(hover: hover) and (pointer: fine)");
  let mouseX = 0;
  let ticking = false;

  function renderParallax() {
    ticking = false;
    if (!stage || !scene || !word) return;
    const still = reduceMotion.matches;
    const range = scene.offsetHeight - stage.offsetHeight;
    const p = still || range <= 0 ? 0 : Math.min(Math.max(-scene.getBoundingClientRect().top / range, 0), 1);

    stage.querySelectorAll(".px-layer").forEach(function (layer) {
      const x = still ? 0 : mouseX * Number(layer.dataset.depth);
      const y = p * Number(layer.dataset.move) * stage.offsetHeight;
      const size = 1 + p * Number(layer.dataset.zoom);
      layer.style.transform = "translate3d(" + x + "px," + y + "px,0) scale(" + size + ")";
    });

    const rise = Math.min(p / 0.7, 1);
    word.style.transform = "translate3d(0," + (-rise * 0.14 * stage.offsetHeight) + "px,0)";

    /* Crossfade halus saat keluar dari hero parallax menuju body */
    if (still) {
      stage.style.opacity = "1";
    } else {
      const fadeStart = 0.72;
      const t = Math.min(Math.max((p - fadeStart) / (1 - fadeStart), 0), 1);
      const eased = t * t * (3 - 2 * t);
      stage.style.opacity = String(1 - eased * 0.92);
    }
  }

  function requestParallax() {
    if (ticking) return;
    ticking = true;
    requestAnimationFrame(renderParallax);
  }

  window.addEventListener("scroll", requestParallax, { passive: true });
  window.addEventListener("resize", requestParallax);
  window.addEventListener("pointermove", function (event) {
    if (!finePointer.matches) return;
    mouseX = 0.5 - event.clientX / window.innerWidth;
    requestParallax();
  }, { passive: true });
  requestParallax();

  /* Parallax latar: hanya background yang bergerak */
  const backdrops = document.querySelectorAll(".bg-fx");
  window.addEventListener("scroll", function () {
    if (reduceMotion.matches) return;
    backdrops.forEach(function (el) {
      el.style.backgroundPosition = "0 " + (-window.scrollY * Number(el.dataset.rate)) + "px";
    });
  }, { passive: true });
})();
