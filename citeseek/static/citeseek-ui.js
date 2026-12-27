/* CiteSeek UI helpers — load with <script src="/static/assets/citeseek-ui.js" defer></script> */
(() => {
  const $ = (s, r = document) => r.querySelector(s);

  // 1. Auto-grow textareas (composer)
  document.querySelectorAll(".composer-box textarea").forEach((ta) => {
    const fit = () => {
      ta.style.height = "auto";
      ta.style.height = Math.min(ta.scrollHeight, window.innerHeight * 0.4) + "px";
    };
    ta.addEventListener("input", fit);
    // programmatic value changes (chips, clear after send)
    const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
    Object.defineProperty(ta, "value", {
      get() { return desc.get.call(this); },
      set(v) { desc.set.call(this, v); fit(); },
    });
    fit();
  });

  // 2. Chat only: Enter sends on desktop, Shift+Enter = newline
  const chatForm = $("#chat-form");
  if (chatForm) {
    const ta = $("#message");
    const coarse = matchMedia("(pointer: coarse)").matches;
    ta.addEventListener("keydown", (e) => {
      if (e.key === "Enter" && !e.shiftKey && !e.isComposing && !coarse) {
        e.preventDefault();
        chatForm.requestSubmit();
      }
    });
    const hint = $("#progress");
    if (hint && !coarse && /Ctrl\+Enter/.test(hint.textContent)) {
      hint.textContent = "Enter untuk kirim · Shift+Enter baris baru";
    }

    // 3. Busy indicator + auto-scroll to newest turn + copy buttons
    const send = $("#send-button");
    new MutationObserver(() =>
      document.body.classList.toggle("is-busy", send.disabled)
    ).observe(send, { attributes: true, attributeFilter: ["disabled"] });

    const convo = $("#conversation");
    new MutationObserver(() => {
      convo.querySelectorAll(".turn-ai:not([data-copy])").forEach((turn) => {
        turn.dataset.copy = "1";
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "copy-btn";
        btn.textContent = "Salin";
        btn.addEventListener("click", async () => {
          const text = turn.querySelector("pre.answer")?.textContent || "";
          try { await navigator.clipboard.writeText(text); btn.textContent = "Tersalin ✓"; }
          catch { btn.textContent = "Gagal menyalin"; }
          setTimeout(() => (btn.textContent = "Salin"), 1600);
        });
        turn.appendChild(btn);
      });
      const last = convo.lastElementChild;
      if (last) last.scrollIntoView({ behavior: "smooth", block: "start" });
    }).observe(convo, { childList: true });
  }

  // 4. Close bottom-sheet / modal on Escape
  document.addEventListener("keydown", (e) => {
    if (e.key !== "Escape") return;
    const panel = $("#quote-panel");
    if (panel && !panel.hidden) panel.hidden = true;
  });

  // 5. Keep rail active item visible if the bar overflows on tiny phones
  $(".rail-link.active")?.scrollIntoView({ inline: "center", block: "nearest" });
})();