"use strict";
(() => {
  const script =
    document.currentScript || document.querySelector("script[data-sss-project]");
  if (!script || window.__sssComments) return;
  window.__sssComments = true;
  const project = script.dataset.sssProject;
  const version = Number(script.dataset.sssVersion);
  const path = script.dataset.sssPath;
  const api = `/s/${encodeURIComponent(project)}/_sss/comments`;

  const LIMITS = { selector: 1000, text: 500, html: 2000, selected: 1000, body: 4000 };
  const squash = (s) => (s || "").replace(/\s+/g, " ").trim();
  function clip(text, limit) {
    if (text.length <= limit) return text;
    let count = 0;
    let end = 0;
    for (const character of text) {
      count += 1;
      if (count === limit && end + character.length < text.length) {
        return text.slice(0, end) + "…";
      }
      end += character.length;
    }
    return text;
  }
  const textOf = (el) => clip(squash(el.textContent), LIMITS.text);

  const CSS_TEXT = `
    :host { all: initial; }
    * { box-sizing: border-box; }
    .root { font: 14px/1.5 -apple-system, BlinkMacSystemFont, "Hiragino Sans", "Noto Sans JP", "Segoe UI", sans-serif; color: #1c1b19; }
    button { font: inherit; cursor: pointer; }
    .layer { position: absolute; left: 0; top: 0; width: 0; height: 0; }
    .hl { position: absolute; pointer-events: none; border: 2px solid #e8590c; background: rgba(232, 89, 12, .08); border-radius: 3px; display: none; }
    .flash { animation: flash 1.4s ease-out forwards; }
    @keyframes flash { 0%, 50% { opacity: 1; } 100% { opacity: 0; } }
    .pin { position: absolute; width: 24px; height: 24px; margin: -11px 0 0 -13px; border-radius: 50% 50% 50% 4px; background: #e8590c; color: #fff; border: 2px solid #fff; font-size: 12px; font-weight: 700; line-height: 1; display: grid; place-items: center; padding: 0; box-shadow: 0 1px 4px rgba(0,0,0,.3); }
    .pin.done { background: #8a877f; }
    .fab { position: fixed; right: 16px; bottom: 16px; display: flex; gap: 8px; }
    .fab button { border: 0; border-radius: 999px; background: #17171a; color: #f5f5f2; padding: 10px 15px; font-weight: 600; box-shadow: 0 4px 14px rgba(0,0,0,.28); display: flex; align-items: center; gap: 8px; }
    .fab button[aria-pressed="true"] { background: #e8590c; }
    .count { background: #e8590c; color: #fff; border-radius: 999px; min-width: 20px; padding: 0 6px; font-size: 12px; line-height: 20px; text-align: center; }
    .fab button[aria-pressed="true"] .count { background: #fff; color: #e8590c; }
    .bar { position: fixed; left: 50%; transform: translateX(-50%); bottom: 72px; background: #17171a; color: #f5f5f2; border-radius: 8px; padding: 7px 8px 7px 12px; white-space: nowrap; box-shadow: 0 4px 14px rgba(0,0,0,.28); display: flex; align-items: center; gap: 10px; }
    .menu { position: fixed; background: #17171a; color: #f5f5f2; border-radius: 8px; padding: 4px; box-shadow: 0 6px 20px rgba(0,0,0,.3); min-width: 190px; }
    .menu button { display: block; width: 100%; text-align: left; border: 0; background: transparent; color: inherit; padding: 8px 10px; border-radius: 5px; }
    .menu button:hover { background: #33333a; }
    .menu small { display: block; color: #9c9ca6; padding: 4px 10px 6px; font-size: 11px; }
    .card { background: #fff; border: 1px solid #e3dfd6; border-radius: 10px; box-shadow: 0 10px 30px rgba(0,0,0,.22); }
    .composer { position: fixed; width: min(340px, calc(100vw - 24px)); padding: 12px; }
    .quote { font-size: 12px; color: #6b675f; border-left: 3px solid #e8590c; padding-left: 8px; margin-bottom: 8px; overflow: hidden; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow-wrap: anywhere; }
    textarea { width: 100%; min-height: 76px; border: 1px solid #e3dfd6; border-radius: 7px; padding: 8px; font: inherit; font-size: 16px; resize: vertical; color: inherit; background: #fff; }
    textarea:focus { outline: 2px solid #e8590c; outline-offset: 1px; }
    .row { display: flex; justify-content: flex-end; align-items: center; gap: 8px; margin-top: 8px; }
    .btn { border: 1px solid #e3dfd6; background: #fff; color: #1c1b19; border-radius: 7px; padding: 6px 12px; }
    .btn.primary { background: #17171a; border-color: #17171a; color: #f5f5f2; font-weight: 600; }
    .btn.small { padding: 3px 8px; font-size: 12px; }
    .btn:disabled { opacity: .5; cursor: default; }
    .err { color: #b42318; font-size: 12px; margin-right: auto; }
    .panel { position: fixed; right: 16px; bottom: 72px; width: min(360px, calc(100vw - 32px)); max-height: min(70vh, 560px); overflow: auto; }
    .tabs { display: flex; gap: 4px; padding: 8px 10px 0; border-bottom: 1px solid #e3dfd6; position: sticky; top: 0; background: #fff; border-radius: 10px 10px 0 0; }
    .tab { border: 0; background: transparent; color: #6b675f; padding: 6px 8px 8px; font-size: 13px; font-weight: 600; border-bottom: 2px solid transparent; margin-bottom: -1px; display: flex; align-items: center; gap: 6px; }
    .tab[aria-selected="true"] { color: #1c1b19; border-bottom-color: #e8590c; }
    .tab .n { background: #efece6; color: #6b675f; border-radius: 999px; min-width: 20px; padding: 0 6px; font-size: 11px; line-height: 18px; text-align: center; }
    .tab[aria-selected="true"] .n { background: #e8590c; color: #fff; }
    .item { padding: 12px 14px; border-bottom: 1px solid #e3dfd6; }
    .item:last-child { border-bottom: 0; }
    .item.active { animation: active 1.6s ease-out; }
    @keyframes active { 0%, 40% { background: #fff1e6; } 100% { background: transparent; } }
    .head { display: flex; gap: 8px; align-items: center; font-size: 12px; color: #6b675f; }
    .num { background: #e8590c; color: #fff; border-radius: 999px; min-width: 20px; line-height: 20px; text-align: center; font-weight: 700; }
    .item.done .num, .item.lost .num { background: #8a877f; }
    .item .quote { border-left-color: #e3dfd6; margin: 6px 0; }
    .body { margin: 4px 0 8px; overflow-wrap: anywhere; white-space: pre-wrap; }
    .item.done .body { color: #6b675f; }
    .note { font-size: 12px; color: #9a5a00; background: #fff6e0; border-radius: 5px; padding: 3px 7px; display: inline-block; margin-bottom: 8px; }
    .acts { display: flex; gap: 6px; flex-wrap: wrap; }
    .empty { padding: 18px 14px; color: #6b675f; font-size: 13px; }
    [hidden] { display: none !important; }
    @media (max-width: 640px) {
      .composer { left: 12px !important; right: 12px; top: auto !important; bottom: 12px; width: auto; }
      .panel { left: 8px; right: 8px; width: auto; }
      .label { display: none; }
    }
    @media (prefers-reduced-motion: reduce) { .flash, .item.active { animation: none; } }
  `;

  const host = document.createElement("sss-comments");
  host.style.cssText = "all:initial;position:absolute;left:0;top:0;width:0;height:0;z-index:2147483000;";
  const shadow = host.attachShadow({ mode: "open" });
  shadow.innerHTML = `
    <style>${CSS_TEXT}</style>
    <div class="root">
      <div class="layer"><div class="hl"></div><div class="pins"></div></div>
      <div class="fab">
        <button class="list" aria-pressed="false" aria-label="Comments"><span class="label">Comments</span><span class="count">0</span></button>
        <button class="mode" aria-pressed="false">+ Comment</button>
      </div>
      <div class="bar" hidden>Tap what you want to comment on<button class="btn small cancel-mode">Cancel</button></div>
      <div class="menu" hidden><button class="menu-add">Comment here</button><small>Shift + right-click for the browser menu</small></div>
      <div class="composer card" hidden>
        <div class="quote target"></div>
        <textarea placeholder="Write a comment" aria-label="Comment" maxlength="${LIMITS.body}"></textarea>
        <div class="row"><span class="err"></span><button class="btn cancel">Cancel</button><button class="btn primary save">Save</button></div>
      </div>
      <div class="panel card" hidden></div>
    </div>`;
  const $ = (sel) => shadow.querySelector(sel);
  const ui = {
    hl: $(".hl"), pins: $(".pins"), list: $(".list"), mode: $(".mode"), count: $(".count"),
    bar: $(".bar"), menu: $(".menu"), composer: $(".composer"), target: $(".target"),
    text: $("textarea"), save: $(".save"), err: $(".err"), panel: $(".panel"),
  };

  let comments = [];
  let commenting = false;
  let tab = "open";
  let draft = null;
  let menuTarget = null;
  let lastSelection = null;

  const ours = (e) => e.composedPath().includes(host);
  const pageElement = (node) => {
    const el = node && node.nodeType === 1 ? node : node && node.parentElement;
    return el && el !== document.documentElement && el !== document.body && !host.contains(el) ? el : null;
  };

  function selectorOf(el) {
    const parts = [];
    for (; el && el !== document.body && el !== document.documentElement; el = el.parentElement) {
      if (el.id && document.querySelectorAll(`#${CSS.escape(el.id)}`).length === 1) {
        parts.unshift(`#${CSS.escape(el.id)}`);
        return parts.join(" > ");
      }
      const tag = el.localName;
      const index = [...el.parentElement.children].filter((c) => c.localName === tag).indexOf(el) + 1;
      parts.unshift(`${tag}:nth-of-type(${index})`);
    }
    return ["body", ...parts].join(" > ");
  }

  function locate(c) {
    let el = null;
    try {
      el = document.querySelector(c.selector);
    } catch (_) {
      return null;
    }
    if (!el || host.contains(el)) return null;
    return c.version === version || textOf(el) === c.element_text ? el : null;
  }

  const here = () => comments.filter((c) => c.path === path);

  function docRect(el) {
    const r = el.getBoundingClientRect();
    return { left: r.left + scrollX, top: r.top + scrollY, width: r.width, height: r.height };
  }

  function placeHighlight(el, flash) {
    if (!el) {
      ui.hl.style.display = "none";
      return;
    }
    const r = docRect(el);
    Object.assign(ui.hl.style, {
      display: "block", left: `${r.left - 3}px`, top: `${r.top - 3}px`,
      width: `${r.width + 6}px`, height: `${r.height + 6}px`,
    });
    ui.hl.classList.remove("flash");
    if (flash) {
      void ui.hl.offsetWidth;
      ui.hl.classList.add("flash");
    }
  }

  function renderPins() {
    ui.pins.textContent = "";
    here().forEach((c, i) => {
      const el = locate(c);
      if (!el) return;
      const r = docRect(el);
      const pin = document.createElement("button");
      pin.className = c.status === "resolved" ? "pin done" : "pin";
      pin.textContent = String(i + 1);
      pin.setAttribute("aria-label", `Comment ${i + 1}`);
      pin.style.left = `${Math.min(r.left + r.width, document.documentElement.scrollWidth - 14)}px`;
      pin.style.top = `${r.top}px`;
      pin.addEventListener("click", (e) => {
        e.stopPropagation();
        setMode(false);
        showPanel(true);
        if (tab !== c.status) {
          tab = c.status;
          renderPanel();
        }
        focusItem(c.number);
        placeHighlight(el, true);
      });
      ui.pins.appendChild(pin);
    });
  }

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text != null) node.textContent = text;
    return node;
  }

  function button(label, onClick) {
    const b = el("button", "btn small", label);
    b.addEventListener("click", onClick);
    return b;
  }

  function renderPanel() {
    const all = here();
    ui.panel.textContent = "";
    const tabs = el("div", "tabs");
    tabs.setAttribute("role", "tablist");
    for (const [status, label] of [["open", "Open"], ["resolved", "Resolved"]]) {
      const t = el("button", "tab", label);
      t.setAttribute("role", "tab");
      t.setAttribute("aria-selected", String(tab === status));
      t.appendChild(el("span", "n", String(all.filter((c) => c.status === status).length)));
      t.addEventListener("click", () => {
        tab = status;
        renderPanel();
        ui.panel.scrollTop = 0;
      });
      tabs.appendChild(t);
    }
    ui.panel.appendChild(tabs);
    const shown = all.filter((c) => c.status === tab);
    if (!shown.length) {
      ui.panel.appendChild(el("div", "empty", tab === "open" ? "No open comments." : "No resolved comments."));
      return;
    }
    all.forEach((c, i) => {
      if (c.status !== tab) return;
      const target = locate(c);
      const item = el("div", "item" + (c.status === "resolved" ? " done" : "") + (target ? "" : " lost"));
      item.dataset.number = String(c.number);
      const head = el("div", "head");
      head.append(el("span", "num", String(i + 1)),
        el("span", "", `On v${c.version}` + (c.status === "resolved" && c.fixed_in ? ` · fixed in v${c.fixed_in}` : c.status === "resolved" ? " · resolved" : "")));
      item.append(head, el("div", "quote", c.selected_text ? `“${c.selected_text}”` : c.element_text || `<${c.selector}>`), el("div", "body", c.body));
      if (!target && c.status === "open") item.appendChild(el("div", "note", `Not found on this version (v${version})`));
      const acts = el("div", "acts");
      if (target) {
        acts.appendChild(button("Show", () => {
          showPanel(false);
          target.scrollIntoView({ block: "center", behavior: "smooth" });
          setTimeout(() => placeHighlight(target, true), 350);
        }));
      }
      acts.appendChild(button(c.status === "open" ? "Resolve" : "Reopen", () =>
        send("PATCH", `/${c.number}`, c.status === "open" ? { status: "resolved", fixed_in: version } : { status: "open" })));
      acts.appendChild(button("Delete", () => {
        if (confirm("Delete this comment?")) send("DELETE", `/${c.number}`);
      }));
      item.appendChild(acts);
      ui.panel.appendChild(item);
    });
  }

  function render() {
    ui.count.textContent = String(here().filter((c) => c.status === "open").length);
    renderPins();
    renderPanel();
  }

  async function request(method, suffix, body) {
    const res = await fetch(api + suffix, {
      method,
      credentials: "same-origin",
      headers: body ? { "content-type": "application/json" } : {},
      body: body ? JSON.stringify(body) : undefined,
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    return data;
  }

  async function load() {
    try {
      comments = (await request("GET", "")).comments || [];
      render();
    } catch (_) {
      /* The page stays usable when the comment API is unreachable. */
    }
  }

  async function send(method, suffix, body) {
    try {
      await request(method, suffix, body);
    } catch (e) {
      alert(`Could not update the comment: ${e.message}`);
    }
    await load();
  }

  function setMode(on) {
    commenting = on;
    ui.mode.setAttribute("aria-pressed", String(on));
    ui.bar.hidden = !on;
    document.documentElement.style.cursor = on ? "crosshair" : "";
    if (on) showPanel(false);
    placeHighlight(null);
  }

  function showPanel(on) {
    ui.panel.hidden = !on;
    ui.list.setAttribute("aria-pressed", String(on));
  }

  function focusItem(number) {
    const item = ui.panel.querySelector(`.item[data-number="${number}"]`);
    if (!item) return;
    const heading = ui.panel.querySelector(".tabs");
    ui.panel.scrollTop = item.offsetTop - (heading ? heading.offsetHeight : 0);
    item.classList.remove("active");
    void item.offsetWidth;
    item.classList.add("active");
  }

  function openComposer(target, selected) {
    setMode(false);
    closeMenu();
    draft = { target, selected };
    placeHighlight(target);
    ui.target.textContent = selected ? `“${selected}”` : textOf(target) || `<${target.localName}>`;
    ui.err.textContent = "";
    ui.text.value = "";
    ui.composer.hidden = false;
    const r = target.getBoundingClientRect();
    const w = ui.composer.offsetWidth;
    const h = ui.composer.offsetHeight;
    ui.composer.style.left = `${Math.max(12, Math.min(r.left, innerWidth - w - 12))}px`;
    ui.composer.style.top = `${r.bottom + h + 16 < innerHeight ? r.bottom + 8 : Math.max(12, r.top - h - 8)}px`;
    ui.text.focus({ preventScroll: true });
  }

  function closeComposer() {
    ui.composer.hidden = true;
    draft = null;
    placeHighlight(null);
  }

  async function save() {
    const body = ui.text.value.trim();
    if (!body || !draft) return;
    const { target, selected } = draft;
    const shallow = target.cloneNode(false);
    const html = shallow.outerHTML.replace(/<\/[^>]+>$/, (end) => (target.childNodes.length ? "…" : "") + end);
    ui.save.disabled = true;
    try {
      await request("POST", "", {
        version,
        path,
        selector: selectorOf(target),
        element_text: textOf(target),
        element_html: clip(html, LIMITS.html),
        selected_text: selected,
        viewport: { width: Math.max(1, innerWidth), height: Math.max(1, innerHeight) },
        body,
      });
      closeComposer();
      await load();
    } catch (e) {
      ui.err.textContent = `Could not save: ${e.message}`;
    } finally {
      ui.save.disabled = false;
    }
  }

  function closeMenu() {
    ui.menu.hidden = true;
    menuTarget = null;
  }

  function currentSelection() {
    const sel = getSelection();
    if (!sel || sel.isCollapsed || !sel.rangeCount) return null;
    const range = sel.getRangeAt(0);
    const target = pageElement(range.commonAncestorContainer);
    const text = clip(squash(sel.toString()), LIMITS.selected);
    return target && text ? { target, text } : null;
  }

  document.addEventListener("selectionchange", () => {
    const s = currentSelection();
    if (s) lastSelection = s;
  });

  ui.mode.addEventListener("pointerdown", () => {
    lastSelection = currentSelection();
  });
  ui.mode.addEventListener("click", () => {
    if (!commenting && lastSelection) {
      const { target, text } = lastSelection;
      lastSelection = null;
      openComposer(target, text);
      return;
    }
    setMode(!commenting);
  });
  $(".cancel-mode").addEventListener("click", () => setMode(false));
  ui.list.addEventListener("click", () => {
    setMode(false);
    showPanel(ui.panel.hidden);
  });
  $(".cancel").addEventListener("click", closeComposer);
  ui.save.addEventListener("click", save);
  $(".menu-add").addEventListener("click", () => {
    const target = menuTarget;
    const selection = currentSelection();
    closeMenu();
    if (target) openComposer(target, selection && target.contains(selection.target) ? selection.text : null);
  });

  document.addEventListener("mouseover", (e) => {
    if (!commenting || ours(e)) return;
    placeHighlight(pageElement(e.target));
  }, true);
  document.addEventListener("click", (e) => {
    if (ours(e)) return;
    closeMenu();
    if (!commenting) return;
    e.preventDefault();
    e.stopPropagation();
    const target = pageElement(e.target);
    if (target) openComposer(target, null);
  }, true);
  document.addEventListener("contextmenu", (e) => {
    if (e.shiftKey || ours(e)) return;
    const target = pageElement(e.target);
    if (!target) return;
    e.preventDefault();
    menuTarget = target;
    ui.menu.hidden = false;
    ui.menu.style.left = `${Math.min(e.clientX, innerWidth - ui.menu.offsetWidth - 8)}px`;
    ui.menu.style.top = `${Math.min(e.clientY, innerHeight - ui.menu.offsetHeight - 8)}px`;
  }, true);
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape") {
      if (!ui.menu.hidden) closeMenu();
      else if (!ui.composer.hidden) closeComposer();
      else if (commenting) setMode(false);
      else showPanel(false);
    }
  }, true);
  ui.text.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") save();
  });

  let frame = 0;
  const reflow = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(renderPins);
  };
  addEventListener("resize", reflow);
  addEventListener("load", reflow);
  new ResizeObserver(reflow).observe(document.documentElement);

  document.documentElement.appendChild(host);
  load();
})();
