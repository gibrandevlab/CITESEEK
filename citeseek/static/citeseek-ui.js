/* CiteSeek UI helpers — load with <script src="/static/assets/citeseek-ui.js" defer></script> */
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const body = document.body;
  const chatForm = $("#chat-form");
  const searchForm = $("#search-form");
  const store = {
    get(k) { try { return localStorage.getItem(k); } catch { return null; } },
    set(k, v) { try { localStorage.setItem(k, v); } catch { /* diabaikan */ } },
  };
  const svg = (d) => `<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">${d}</svg>`;
  const MENU = svg('<path d="M4 6h16M4 12h16M4 18h16"/>');
  const PANEL = svg('<rect x="3" y="4" width="18" height="16" rx="3"/><path d="M9 4v16"/>');
  const PLUS = svg('<path d="M12 5v14M5 12h14"/>');

  // 1. Sidebar (desktop) dan drawer (HP/tablet)
  const rail = $(".rail");
  if (rail) {
    rail.id = "rail";
    const brand = $(".rail-brand", rail);
    brand.append("CiteSeek");
    const head = document.createElement("div");
    head.className = "rail-head";
    const toggle = document.createElement("button");
    toggle.type = "button";
    toggle.id = "side-toggle";
    toggle.setAttribute("aria-label", "Ciutkan atau lebarkan sidebar");
    toggle.innerHTML = PANEL;
    head.append(brand, toggle);
    rail.prepend(head);
    body.classList.toggle("side-mini", store.get("citeseek-side") === "mini");
    toggle.addEventListener("click", () =>
      store.set("citeseek-side", body.classList.toggle("side-mini") ? "mini" : "full"));
    rail.querySelectorAll(".rail-link").forEach((l) => (l.title = l.title || l.textContent.trim()));

    const newHref = chatForm ? "/chat" : "/";
    const newLabel = chatForm ? "Chat baru" : "Pencarian baru";
    const fresh = document.createElement("a");
    fresh.href = newHref;
    fresh.className = "rail-link rail-new";
    fresh.title = newLabel;
    fresh.innerHTML = `${PLUS}<span>${newLabel}</span>`;
    head.after(fresh);

    const bar = document.createElement("header");
    bar.className = "topbar";
    bar.innerHTML = `<button type="button" id="menu-btn" aria-label="Buka menu" aria-controls="rail" aria-expanded="false">${MENU}</button><strong>CiteSeek</strong><a href="${newHref}" aria-label="${newLabel}">${PLUS}</a>`;
    const scrim = document.createElement("div");
    scrim.className = "scrim";
    body.prepend(bar);
    body.append(scrim);
    const menu = $("#menu-btn");
    const drawer = (open) => {
      body.classList.toggle("drawer-open", open);
      menu.setAttribute("aria-expanded", String(open));
    };
    menu.addEventListener("click", () => {
      drawer(true);
      setTimeout(() => $(".rail-new", rail).focus(), 60);
    });
    scrim.addEventListener("click", () => drawer(false));
    matchMedia("(min-width: 900px)").addEventListener("change", () => drawer(false));
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && body.classList.contains("drawer-open")) { drawer(false); menu.focus(); }
    });
  }

  // 2. Textarea otomatis meninggi
  document.querySelectorAll(".composer-box textarea").forEach((ta) => {
    const fit = () => {
      ta.style.height = "auto";
      ta.style.height = Math.min(ta.scrollHeight, window.innerHeight * 0.4) + "px";
    };
    ta.addEventListener("input", fit);
    const desc = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
    Object.defineProperty(ta, "value", {
      get() { return desc.get.call(this); },
      set(v) { desc.set.call(this, v); fit(); },
    });
    fit();
  });

  // 3. Enter = kirim, Shift+Enter = baris baru (desktop)
  const coarse = matchMedia("(pointer: coarse)").matches;
  const composer = chatForm || searchForm;
  if (composer) {
    const ta = $("textarea", composer);
    const submit = $('button[type="submit"]', composer);
    ta.addEventListener("keydown", (e) => {
      // Ctrl/Cmd+Enter di chat sudah ditangani halaman; jangan kirim dua kali.
      if (e.key !== "Enter" || e.shiftKey || e.isComposing || coarse || e.defaultPrevented) return;
      e.preventDefault();
      if (!submit.disabled) composer.requestSubmit();
    });
    document.addEventListener("keydown", (e) => {
      if (e.target === ta && e.key === "Enter" && !e.shiftKey && submit.disabled) {
        e.preventDefault();
        e.stopPropagation();
      }
    }, true);
  }

  // 4. Cari: filter disembunyikan di balik satu tombol
  if (searchForm) {
    const title = $(".search-head h1");
    if (title) title.textContent = "Apa yang ingin kamu buktikan?";
    const filters = $(".filters", searchForm);
    const btn = document.createElement("button");
    btn.type = "button";
    btn.id = "filter-btn";
    btn.setAttribute("aria-expanded", "false");
    filters.before(btn);
    filters.hidden = true;
    const count = () => {
      const n = [...filters.querySelectorAll("input, select")]
        .filter((f) => (f.type === "checkbox" ? f.checked : f.value !== "")).length;
      btn.innerHTML = svg('<path d="M4 7h16M7 12h10M10 17h4"/>').replace("<svg", '<svg width="16" height="16"') +
        "<span>Filter</span>" + (n ? `<b>${n}</b>` : "");
    };
    btn.addEventListener("click", () => {
      filters.hidden = !filters.hidden;
      btn.setAttribute("aria-expanded", String(!filters.hidden));
    });
    filters.addEventListener("input", count);
    // Sesi lama mengisi filter lewat kode, jadi hitung ulang saat hasil berubah.
    new MutationObserver(count).observe($("#papers"), { childList: true });
    // Kolom tahun yang tidak valid harus terlihat agar pesan browser muncul.
    filters.addEventListener("invalid", () => {
      filters.hidden = false;
      btn.setAttribute("aria-expanded", "true");
    }, true);
    count();
  }

  // 5. Chat: sapaan, indikator sibuk, gulir otomatis, tombol salin
  if (chatForm) {
    const h1 = $(".page-head h1");
    if (h1) h1.textContent = "Tanya apa dari koleksimu?";
    const rankTitle = $("#ranking-section h2");
    if (rankTitle) rankTitle.textContent = "Potongan teks paling relevan";

    const hint = $("#progress");
    const fixHint = () => {
      if (/Ctrl\+Enter/.test(hint.textContent)) {
        hint.textContent = coarse ? "Jawaban hanya dari koleksi ini" : "Enter untuk kirim · Shift+Enter baris baru";
      }
    };
    new MutationObserver(fixHint).observe(hint, { childList: true });
    fixHint();

    const send = $("#send-button");
    send.setAttribute("aria-label", "Kirim");
    new MutationObserver(() => body.classList.toggle("is-busy", send.disabled))
      .observe(send, { attributes: true, attributeFilter: ["disabled"] });

    const convo = $("#conversation");
    new MutationObserver(() => {
      convo.querySelectorAll(".turn-ai:not([data-copy])").forEach((turn) => {
        turn.dataset.copy = "1";
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "copy-btn";
        btn.textContent = "Salin";
        btn.addEventListener("click", async () => {
          try {
            await navigator.clipboard.writeText($("pre.answer", turn)?.textContent || "");
            btn.textContent = "Tersalin ✓";
          } catch { btn.textContent = "Gagal menyalin"; }
          setTimeout(() => (btn.textContent = "Salin"), 1600);
        });
        turn.appendChild(btn);
      });
      convo.lastElementChild?.scrollIntoView({ behavior: "smooth", block: "start" });
    }).observe(convo, { childList: true });
  }

  // 6. Riwayat: jawaban panjang diringkas
  const entries = $("#entries");
  if (entries) {
    new MutationObserver(() => {
      entries.querySelectorAll(".history-card pre.answer:not([data-clamp])").forEach((pre) => {
        pre.dataset.clamp = "1";
        pre.classList.add("clamp");
        if (pre.scrollHeight <= pre.clientHeight + 2) return;
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = "more-btn";
        btn.textContent = "Lihat selengkapnya";
        btn.addEventListener("click", () => {
          btn.textContent = pre.classList.toggle("clamp") ? "Lihat selengkapnya" : "Ringkas";
        });
        pre.after(btn);
      });
    }).observe(entries, { childList: true });
  }

  // 7. Rapikan kartu hasil, sumber, dan ranking yang dibuat oleh halaman
  const watch = (sel, fn) => {
    const root = $(sel);
    if (!root) return;
    const run = () => root.querySelectorAll(":scope > .card:not([data-ui])").forEach((c) => {
      c.dataset.ui = "1";
      fn(c);
    });
    new MutationObserver(run).observe(root, { childList: true });
    run();
  };

  watch("#papers", (card) => {
    card.querySelectorAll(":scope > div.row").forEach((row) => {
      if (
        (row.querySelector('a[href*="format="]') || row.querySelector("[data-export-format]")) &&
        !row.querySelector('a[href*="doi.org"]')
      ) row.classList.add("card-export");
      else if (row.querySelector("a")) row.classList.add("card-links");
      else row.classList.add("card-actions");
    });
  });

  watch("#ranking", (card) => {
    const title = $(":scope > strong", card);
    const m = title && title.textContent.match(/^Rank #(\d+) · skor (\S+) · ([\s\S]*)$/);
    if (m) {
      const no = document.createElement("span");
      no.className = "rank-no";
      no.textContent = m[1];
      no.title = "Peringkat " + m[1];
      title.before(no);
      title.textContent = m[3];
      const meta = title.nextElementSibling;
      if (meta) meta.textContent += " · Skor " + m[2];
    }
    const actions = document.createElement("div");
    actions.className = "rank-actions";
    const open = $(":scope > button", card);
    if (open) {
      open.textContent = "Buka PDF";
      actions.append(open);
    }
    const text = $(":scope > p", card);
    if (text && text.textContent.length > 220) {
      text.classList.add("clamp");
      const more = document.createElement("button");
      more.type = "button";
      more.textContent = "Lihat selengkapnya";
      more.addEventListener("click", () => {
        more.textContent = text.classList.toggle("clamp") ? "Lihat selengkapnya" : "Ringkas";
      });
      actions.append(more);
    }
    card.append(actions);
  });

  // 8. Escape menutup panel kutipan
  document.addEventListener("keydown", (e) => {
    const panel = $("#quote-panel");
    if (e.key === "Escape" && panel && !panel.hidden) panel.hidden = true;
  });
})();
