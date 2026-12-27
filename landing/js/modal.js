(function () {
  /* Modal panduan unduhan */
  const modal = document.getElementById("dl-modal");
  const closeBtn = document.getElementById("dl-close");
  const doneBtn = document.getElementById("dl-done");
  const triggers = document.querySelectorAll(".js-download-trigger");

  if (modal && closeBtn && doneBtn) {
    function openModal() {
      modal.classList.add("is-open");
      modal.setAttribute("aria-hidden", "false");
      doneBtn.focus();
    }

    function closeModal() {
      modal.classList.remove("is-open");
      modal.setAttribute("aria-hidden", "true");
    }

    triggers.forEach(function (link) {
      link.addEventListener("click", openModal);
    });

    closeBtn.addEventListener("click", closeModal);
    doneBtn.addEventListener("click", closeModal);

    modal.addEventListener("click", function (event) {
      if (event.target === modal) closeModal();
    });

    document.addEventListener("keydown", function (event) {
      if (event.key === "Escape" && modal.classList.contains("is-open")) {
        closeModal();
      }
    });
  }

  /* Salin konfigurasi MCP */
  const copyBtn = document.getElementById("copy-mcp");
  if (copyBtn) {
    copyBtn.addEventListener("click", function () {
      const cfg = document.getElementById("mcp-config");
      if (!cfg) return;
      const done = function () {
        copyBtn.textContent = "Tersalin";
        setTimeout(function () { copyBtn.textContent = "Salin"; }, 1500);
      };
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(cfg.textContent).then(done, function () {});
      }
    });
  }
})();
