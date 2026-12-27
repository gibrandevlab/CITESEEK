(function () {
  const frame = document.getElementById("demo-video");
  const soundBtn = document.getElementById("sound-toggle");
  const soundLabel = document.getElementById("sound-label");
  const tabs = document.querySelectorAll(".video-tab");
  const captionEl = document.getElementById("video-caption");
  if (!frame || !soundBtn || !soundLabel) return;

  let muted = true;
  let ready = false;

  function resetSound() {
    muted = true;
    soundBtn.classList.remove("is-unmuted");
    soundBtn.setAttribute("aria-pressed", "false");
    soundBtn.setAttribute("aria-label", "Aktifkan suara video");
    soundLabel.textContent = "Nyalakan suara";
  }

  function yt(func, args) {
    if (!frame.contentWindow) return;
    frame.contentWindow.postMessage(
      JSON.stringify({ event: "command", func: func, args: args || [] }),
      "*"
    );
  }

  tabs.forEach(function (tab) {
    tab.addEventListener("click", function () {
      if (tab.getAttribute("aria-selected") === "true") return;
      tabs.forEach(function (t) { t.setAttribute("aria-selected", String(t === tab)); });
      const id = tab.dataset.video;
      ready = false;
      resetSound();
      frame.src = "https://www.youtube-nocookie.com/embed/" + id +
        "?autoplay=1&mute=1&loop=1&playlist=" + id +
        "&controls=0&modestbranding=1&rel=0&playsinline=1&iv_load_policy=3&disablekb=1&fs=0&enablejsapi=1";
      if (captionEl) captionEl.textContent = tab.dataset.caption;
    });
  });

  frame.addEventListener("load", function () {
    ready = true;
  });

  if ("IntersectionObserver" in window) {
    new IntersectionObserver(function (entries) {
      entries.forEach(function (entry) {
        if (!ready) return;
        yt(entry.isIntersecting ? "playVideo" : "pauseVideo");
      });
    }, { threshold: 0.25 }).observe(frame);
  }

  soundBtn.addEventListener("click", function () {
    muted = !muted;
    yt(muted ? "mute" : "unMute");
    if (!muted) {
      yt("setVolume", [100]);
      yt("playVideo");
    }
    soundBtn.classList.toggle("is-unmuted", !muted);
    soundBtn.setAttribute("aria-pressed", String(!muted));
    soundBtn.setAttribute("aria-label", muted ? "Aktifkan suara video" : "Matikan suara video");
    soundLabel.textContent = muted ? "Nyalakan suara" : "Matikan suara";
  });
})();
