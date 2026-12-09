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
  const LINK_PREFIX = "sss-comment-";
  const COLLAPSE_AFTER = 3;

  const LIMITS = { selector: 1000, text: 500, html: 2000, selected: 1000, body: 4000, author: 60 };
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

  const memory = {};
  const store = {
    get(name) {
      try {
        return localStorage.getItem(name);
      } catch (_) {
        return memory[name] ?? null;
      }
    },
    set(name, value) {
      memory[name] = value;
      try {
        localStorage.setItem(name, value);
      } catch (_) {
        /* Private browsing: keep the value for this page only. */
      }
    },
  };
  function browserKey() {
    let value = store.get("sss.comments.key");
    if (!value || !/^[A-Za-z0-9_-]{32,128}$/.test(value)) {
      const bytes = crypto.getRandomValues(new Uint8Array(24));
      value = btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
      store.set("sss.comments.key", value);
    }
    return value;
  }
  const key = browserKey();
  let myName = squash(store.get("sss.comments.name"));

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
    .menu { position: fixed; background: #17171a; color: #f5f5f2; border-radius: 8px; padding: 4px; box-shadow: 0 6px 20px rgba(0,0,0,.3); min-width: 190px; z-index: 2; }
    .menu button { display: block; width: 100%; text-align: left; border: 0; background: transparent; color: inherit; padding: 8px 10px; border-radius: 5px; }
    .menu button:hover, .menu button:focus-visible { background: #33333a; outline: none; }
    .menu button.danger { color: #ffb4a8; }
    .menu small { display: block; color: #9c9ca6; padding: 4px 10px 6px; font-size: 11px; }
    .card { background: #fff; border: 1px solid #e3dfd6; border-radius: 10px; box-shadow: 0 10px 30px rgba(0,0,0,.22); }
    .composer { position: fixed; width: min(340px, calc(100vw - 24px)); padding: 12px; }
    .quote { font-size: 12px; color: #6b675f; border-left: 3px solid #e8590c; padding-left: 8px; margin-bottom: 8px; overflow: hidden; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow-wrap: anywhere; }
    textarea, input { width: 100%; border: 1px solid #e3dfd6; border-radius: 7px; padding: 8px; font: inherit; font-size: 16px; color: inherit; background: #fff; }
    textarea { min-height: 76px; resize: vertical; }
    textarea:focus, input:focus { outline: 2px solid #e8590c; outline-offset: 1px; }
    input.name { margin-bottom: 6px; padding: 6px 8px; }
    .row { display: flex; justify-content: flex-end; align-items: center; gap: 8px; margin-top: 8px; }
    .btn { border: 1px solid #e3dfd6; background: #fff; color: #1c1b19; border-radius: 7px; padding: 6px 12px; }
    .btn.primary { background: #17171a; border-color: #17171a; color: #f5f5f2; font-weight: 600; }
    .btn.small { padding: 3px 8px; font-size: 12px; }
    .btn:disabled { opacity: .5; cursor: default; }
    .err { color: #b42318; font-size: 12px; margin-right: auto; }
    .panel { position: fixed; right: 16px; bottom: 72px; width: min(380px, calc(100vw - 32px)); max-height: min(75vh, 640px); overflow: auto; }
    .tabs { display: flex; gap: 4px; padding: 8px 10px 0; border-bottom: 1px solid #e3dfd6; position: sticky; top: 0; background: #fff; border-radius: 10px 10px 0 0; z-index: 1; }
    .tab { border: 0; background: transparent; color: #6b675f; padding: 6px 8px 8px; font-size: 13px; font-weight: 600; border-bottom: 2px solid transparent; margin-bottom: -1px; display: flex; align-items: center; gap: 6px; }
    .tab[aria-selected="true"] { color: #1c1b19; border-bottom-color: #e8590c; }
    .tab .n { background: #efece6; color: #6b675f; border-radius: 999px; min-width: 20px; padding: 0 6px; font-size: 11px; line-height: 18px; text-align: center; }
    .tab[aria-selected="true"] .n { background: #e8590c; color: #fff; }
    .thread { margin: 10px; border: 1px solid #e3dfd6; border-radius: 10px; padding: 10px 12px 12px; }
    .thread.active { animation: active 1.6s ease-out; }
    @keyframes active { 0%, 40% { background: #fff1e6; border-color: #e8590c; } 100% { background: transparent; } }
    .thead { display: flex; gap: 8px; align-items: flex-start; }
    .thead .quote { flex: 1; margin: 1px 0 0; }
    .num { background: #e8590c; color: #fff; border-radius: 999px; min-width: 20px; line-height: 20px; font-size: 12px; text-align: center; font-weight: 700; flex: none; }
    .thread.done .num, .thread.lost .num { background: #8a877f; }
    .resolve { border: 1px solid #e3dfd6; background: #fff; color: #1d7a46; border-radius: 999px; width: 28px; height: 28px; padding: 0; display: grid; place-items: center; flex: none; }
    .resolve:hover { background: #e9f6ee; }
    .resolve svg { width: 16px; height: 16px; }
    .more { border: 0; background: transparent; color: #6b675f; width: 28px; height: 28px; padding: 0; border-radius: 999px; flex: none; font-size: 18px; line-height: 1; }
    .more:hover { background: #efece6; }
    .entry { display: grid; grid-template-columns: 28px 1fr auto; column-gap: 8px; margin-top: 10px; }
    .avatar { width: 28px; height: 28px; border-radius: 50%; color: #fff; font-weight: 700; font-size: 13px; display: grid; place-items: center; text-transform: uppercase; }
    .avatar.pub { background: #17171a !important; }
    .who { font-weight: 600; font-size: 13px; line-height: 1.3; overflow-wrap: anywhere; }
    .when { font-size: 12px; color: #6b675f; }
    .tag { font-size: 10px; font-weight: 700; letter-spacing: .02em; color: #6b675f; border: 1px solid #e3dfd6; border-radius: 4px; padding: 0 4px; margin-left: 4px; vertical-align: 1px; }
    .body { grid-column: 2 / 4; margin-top: 2px; overflow-wrap: anywhere; white-space: pre-wrap; }
    .thread.done .body { color: #4a4740; }
    .edit { grid-column: 2 / 4; margin-top: 4px; }
    .event { margin: 10px 0 0 36px; font-size: 12px; color: #6b675f; display: flex; flex-wrap: wrap; gap: 0 6px; align-items: center; }
    .event b { color: #1c1b19; font-weight: 600; }
    .event .body { flex-basis: 100%; color: #1c1b19; font-size: 14px; margin: 2px 0 0; }
    .event .more { width: 22px; height: 22px; font-size: 15px; margin-left: auto; }
    .event .edit { flex-basis: 100%; }
    .expand { border: 0; background: transparent; color: #b4470a; font-size: 12px; font-weight: 600; padding: 8px 0 0 36px; }
    .note { font-size: 12px; color: #9a5a00; background: #fff6e0; border-radius: 5px; padding: 3px 7px; display: inline-block; margin: 8px 0 0 36px; }
    .reply { margin-top: 10px; }
    .reply textarea { min-height: 38px; height: 38px; font-size: 14px; padding: 8px 12px; border-radius: 19px; resize: none; }
    .reply.open textarea { min-height: 64px; height: auto; border-radius: 7px; resize: vertical; font-size: 16px; }
    .reply .row, .reply .name { display: none; }
    .reply.open .row { display: flex; }
    .reply.open .name { display: block; }
    .reopen { margin: 10px 0 0 36px; }
    .empty { padding: 18px 14px; color: #6b675f; font-size: 13px; }
    .me { position: sticky; bottom: 0; background: #fff; border-top: 1px solid #e3dfd6; padding: 8px 12px; font-size: 12px; color: #6b675f; display: flex; align-items: center; gap: 6px; border-radius: 0 0 10px 10px; }
    .me b { color: #1c1b19; }
    .me input { font-size: 14px; padding: 3px 6px; width: auto; flex: 1; min-width: 0; }
    .linkish { border: 0; background: transparent; color: #b4470a; padding: 0; font-size: 12px; font-weight: 600; }
    .toast { position: fixed; left: 50%; bottom: 72px; transform: translateX(-50%); background: #17171a; color: #f5f5f2; padding: 8px 14px; border-radius: 8px; font-size: 13px; box-shadow: 0 4px 14px rgba(0,0,0,.28); }
    [hidden] { display: none !important; }
    @media (max-width: 640px) {
      .composer { left: 12px !important; right: 12px; top: auto !important; bottom: 12px; width: auto; }
      .panel { left: 8px; right: 8px; width: auto; }
      .label { display: none; }
    }
    @media (prefers-reduced-motion: reduce) { .flash, .thread.active { animation: none; } }
  `;
  const CHECK = '<svg viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 8.5l3.2 3L13 4.5"/></svg>';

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
      <div class="menu page-menu" hidden><button class="menu-add">Comment here</button><small>Shift + right-click for the browser menu</small></div>
      <div class="menu entry-menu" role="menu" hidden></div>
      <div class="composer card" hidden>
        <div class="quote target"></div>
        <input class="name composer-name" placeholder="Your name" aria-label="Your name" maxlength="${LIMITS.author}" autocomplete="name">
        <textarea class="composer-text" placeholder="Write a comment" aria-label="Comment" maxlength="${LIMITS.body}"></textarea>
        <div class="row"><span class="err"></span><button class="btn cancel">Cancel</button><button class="btn primary save">Comment</button></div>
      </div>
      <div class="panel card" hidden></div>
      <div class="toast" role="status" hidden></div>
    </div>`;
  const $ = (sel) => shadow.querySelector(sel);
  const ui = {
    hl: $(".hl"), pins: $(".pins"), list: $(".list"), mode: $(".mode"), count: $(".count"),
    bar: $(".bar"), menu: $(".page-menu"), entryMenu: $(".entry-menu"), composer: $(".composer"),
    target: $(".target"), name: $(".composer-name"), text: $(".composer-text"), save: $(".save"),
    err: $(".err"), panel: $(".panel"), toast: $(".toast"),
  };

  let comments = [];
  let loaded = "";
  let commenting = false;
  let tab = "open";
  let draft = null;
  let menuTarget = null;
  let lastSelection = null;
  let editing = null;
  let changingName = false;
  const replyDrafts = new Map();
  const expanded = new Set();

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
  const labelOf = (c) => here().indexOf(c) + 1;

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

  function openThread(c, highlight) {
    setMode(false);
    showPanel(true);
    if (tab !== c.status) {
      tab = c.status;
      renderPanel();
    }
    focusThread(c.number);
    const target = locate(c);
    if (target && highlight) placeHighlight(target, true);
  }

  function renderPins() {
    ui.pins.textContent = "";
    here().forEach((c, i) => {
      const target = locate(c);
      if (!target) return;
      const r = docRect(target);
      const pin = document.createElement("button");
      pin.className = c.status === "resolved" ? "pin done" : "pin";
      pin.textContent = String(i + 1);
      pin.setAttribute("aria-label", `Comment ${i + 1}`);
      pin.style.left = `${Math.min(r.left + r.width, document.documentElement.scrollWidth - 14)}px`;
      pin.style.top = `${r.top}px`;
      pin.addEventListener("click", (e) => {
        e.stopPropagation();
        openThread(c, true);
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

  function button(label, cls, onClick) {
    const b = el("button", cls, label);
    b.type = "button";
    b.addEventListener("click", onClick);
    return b;
  }

  function relativeTime(seconds) {
    const diff = Math.max(0, Date.now() / 1000 - seconds);
    if (diff < 60) return "now";
    if (diff < 3600) return `${Math.floor(diff / 60)}m`;
    if (diff < 86400) return `${Math.floor(diff / 3600)}h`;
    if (diff < 7 * 86400) return `${Math.floor(diff / 86400)}d`;
    const date = new Date(seconds * 1000);
    const sameYear = date.getFullYear() === new Date().getFullYear();
    return date.toLocaleDateString(undefined, sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" });
  }

  function timeNode(created, edited) {
    const t = el("span", "when", relativeTime(created) + (edited ? " · edited" : ""));
    t.title = new Date(created * 1000).toLocaleString() + (edited ? `\nEdited ${new Date(edited * 1000).toLocaleString()}` : "");
    return t;
  }

  const displayName = (author) => author.name || "Anonymous";

  function avatar(author) {
    const name = displayName(author);
    const node = el("div", "avatar" + (author.publisher ? " pub" : ""), [...name][0]);
    let hue = 0;
    for (const ch of name) hue = (hue * 31 + ch.codePointAt(0)) % 360;
    node.style.background = `hsl(${hue} 45% 45%)`;
    node.setAttribute("aria-hidden", "true");
    return node;
  }

  function nameNode(author) {
    const who = el("div", "who", displayName(author));
    if (author.publisher) who.appendChild(el("span", "tag", "PUBLISHER"));
    return who;
  }

  function moreButton(label, items) {
    const b = button("⋯", "more", (e) => {
      e.stopPropagation();
      openEntryMenu(b, items);
    });
    b.setAttribute("aria-label", label);
    b.setAttribute("aria-haspopup", "menu");
    return b;
  }

  function editor(initial, allowEmpty, onSave) {
    const wrap = el("div", "edit");
    const area = el("textarea");
    area.value = initial;
    area.maxLength = LIMITS.body;
    const err = el("span", "err");
    const stop = () => {
      editing = null;
      renderPanel();
    };
    const save = button("Save", "btn small primary", async () => {
      const value = area.value.trim();
      if (!value && !allowEmpty) return;
      save.disabled = true;
      try {
        await onSave(value);
        editing = null;
        await load(true);
      } catch (e) {
        err.textContent = e.message;
        save.disabled = false;
      }
    });
    const row = el("div", "row");
    row.append(err, button("Cancel", "btn small", stop), save);
    area.addEventListener("keydown", (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") save.click();
      if (e.key === "Escape") {
        e.stopPropagation();
        stop();
      }
    });
    wrap.append(area, row);
    setTimeout(() => {
      area.focus({ preventScroll: true });
      area.setSelectionRange(area.value.length, area.value.length);
    });
    return wrap;
  }

  function rootEntry(c) {
    const entry = el("div", "entry");
    const meta = el("div");
    meta.append(nameNode(c.author), timeNode(c.created_at, c.edited_at));
    const items = [["Link to this comment", () => copyLink(c)]];
    const target = locate(c);
    if (target) items.push(["Show on page", () => showOnPage(target)]);
    if (c.mine) {
      items.push(["Edit", () => { editing = `c${c.number}`; renderPanel(); }]);
      items.push(["Delete thread", () => {
        if (confirm("Delete this comment and all its replies?")) send("DELETE", `/${c.number}`);
      }, true]);
    }
    entry.append(avatar(c.author), meta, moreButton("Comment actions", items));
    if (editing === `c${c.number}`) {
      entry.appendChild(editor(c.body, false, (body) => request("PATCH", `/${c.number}`, { body })));
    } else {
      entry.appendChild(el("div", "body", c.body));
    }
    return entry;
  }

  function replyItems(c, r) {
    if (!r.mine) return [];
    return [
      ["Edit", () => { editing = `r${c.number}.${r.id}`; renderPanel(); }],
      ["Delete", () => {
        if (confirm("Delete this reply?")) send("DELETE", `/${c.number}/replies/${r.id}`);
      }, true],
    ];
  }

  function replyEntry(c, r) {
    const editingThis = editing === `r${c.number}.${r.id}`;
    const save = (body) => request("PATCH", `/${c.number}/replies/${r.id}`, { body });
    const items = replyItems(c, r);
    if (r.kind !== "reply") {
      const event = el("div", "event");
      const what = r.kind === "resolved"
        ? (r.fixed_in ? `marked as resolved in v${r.fixed_in}` : "marked as resolved")
        : "re-opened";
      event.append(el("b", "", displayName(r.author)), el("span", "", what), timeNode(r.created_at, r.edited_at));
      if (items.length) event.appendChild(moreButton("Reply actions", items));
      if (editingThis) event.appendChild(editor(r.body, true, save));
      else if (r.body) event.appendChild(el("div", "body", r.body));
      return event;
    }
    const entry = el("div", "entry");
    const meta = el("div");
    meta.append(nameNode(r.author), timeNode(r.created_at, r.edited_at));
    entry.append(avatar(r.author), meta, items.length ? moreButton("Reply actions", items) : el("span"));
    entry.appendChild(editingThis ? editor(r.body, false, save) : el("div", "body", r.body));
    return entry;
  }

  function nameField(cls) {
    const input = el("input", cls);
    input.placeholder = "Your name";
    input.setAttribute("aria-label", "Your name");
    input.maxLength = LIMITS.author;
    input.autocomplete = "name";
    input.value = myName;
    return input;
  }

  function rememberName(value) {
    const name = squash(value);
    if (!name) return null;
    myName = name;
    store.set("sss.comments.name", name);
    return name;
  }

  function replyBox(c) {
    const box = el("div", "reply");
    const name = myName ? null : nameField("name");
    const area = el("textarea");
    area.placeholder = "Reply";
    area.setAttribute("aria-label", `Reply to comment ${labelOf(c)}`);
    area.maxLength = LIMITS.body;
    area.dataset.thread = String(c.number);
    area.value = replyDrafts.get(c.number) || "";
    const err = el("span", "err");
    const submit = button("Reply", "btn small primary", async () => {
      const body = area.value.trim();
      if (!body) return;
      const author = name ? rememberName(name.value) : myName;
      if (!author) {
        err.textContent = "Enter your name";
        name.focus();
        return;
      }
      submit.disabled = true;
      try {
        await request("POST", `/${c.number}/replies`, { body, author });
        replyDrafts.delete(c.number);
        await load(true);
      } catch (e) {
        err.textContent = e.message;
        submit.disabled = false;
      }
    });
    const cancel = button("Cancel", "btn small", () => {
      replyDrafts.delete(c.number);
      area.value = "";
      box.classList.remove("open");
      area.blur();
    });
    const row = el("div", "row");
    row.append(err, cancel, submit);
    if (area.value) box.classList.add("open");
    area.addEventListener("focus", () => box.classList.add("open"));
    area.addEventListener("input", () => replyDrafts.set(c.number, area.value));
    area.addEventListener("keydown", (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key === "Enter") submit.click();
    });
    if (name) box.appendChild(name);
    box.append(area, row);
    return box;
  }

  async function setStatus(c, status) {
    const author = myName || rememberName(prompt("Your name") || "");
    if (!author) return;
    const body = status === "resolved" ? { status, fixed_in: version, author } : { status, author };
    const reply = (replyDrafts.get(c.number) || "").trim();
    if (reply) body.reply = reply;
    try {
      await request("PATCH", `/${c.number}`, body);
      replyDrafts.delete(c.number);
    } catch (e) {
      alert(`Could not update the comment: ${e.message}`);
    }
    await load(true);
  }

  function renderThread(c) {
    const target = locate(c);
    const node = el("div", "thread" + (c.status === "resolved" ? " done" : "") + (target ? "" : " lost"));
    node.dataset.number = String(c.number);
    const head = el("div", "thead");
    head.append(el("span", "num", String(labelOf(c))),
      el("div", "quote", c.selected_text ? `“${c.selected_text}”` : c.element_text || `<${c.selector}>`));
    if (c.status === "open") {
      const resolve = button("", "resolve", () => setStatus(c, "resolved"));
      resolve.innerHTML = CHECK;
      resolve.title = "Resolve";
      resolve.setAttribute("aria-label", `Resolve comment ${labelOf(c)}`);
      head.appendChild(resolve);
    }
    node.append(head, rootEntry(c));
    const replies = c.replies || [];
    const editingReply = editing && editing.startsWith(`r${c.number}.`);
    const hidden = replies.length > COLLAPSE_AFTER + 1 && !expanded.has(c.number) && !editingReply
      ? replies.length - COLLAPSE_AFTER : 0;
    if (hidden) {
      node.appendChild(button(`${hidden} more ${hidden === 1 ? "reply" : "replies"}`, "expand", () => {
        expanded.add(c.number);
        renderPanel();
      }));
    }
    replies.slice(hidden).forEach((r) => node.appendChild(replyEntry(c, r)));
    if (!target && c.status === "open") node.appendChild(el("div", "note", `Not found on this version (v${version})`));
    if (c.status === "open") node.appendChild(replyBox(c));
    else node.appendChild(button("Re-open", "btn small reopen", () => setStatus(c, "open")));
    return node;
  }

  function renderMe() {
    const me = el("div", "me");
    if (changingName || !myName) {
      const input = nameField("");
      const saveName = button("Save", "btn small", () => {
        if (rememberName(input.value)) {
          changingName = false;
          renderPanel();
        }
      });
      input.addEventListener("keydown", (e) => {
        if (e.key === "Enter") saveName.click();
      });
      me.append(el("span", "", "Name"), input, saveName);
    } else {
      me.append(el("span", "", "Commenting as"), el("b", "", myName),
        button("Change", "linkish", () => {
          changingName = true;
          renderPanel();
        }));
    }
    return me;
  }

  function renderPanel() {
    const focused = shadow.activeElement;
    const focusedThread = focused && focused.dataset ? focused.dataset.thread : null;
    const scroll = ui.panel.scrollTop;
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
    }
    shown.forEach((c) => ui.panel.appendChild(renderThread(c)));
    ui.panel.appendChild(renderMe());
    ui.panel.scrollTop = scroll;
    if (focusedThread) {
      const area = ui.panel.querySelector(`textarea[data-thread="${focusedThread}"]`);
      if (area) area.focus({ preventScroll: true });
    }
  }

  function render() {
    ui.count.textContent = String(here().filter((c) => c.status === "open").length);
    renderPins();
    renderPanel();
  }

  async function request(method, suffix, body) {
    const headers = { "x-sss-comment-key": key };
    if (body) headers["content-type"] = "application/json";
    const res = await fetch(api + suffix, {
      method,
      credentials: "same-origin",
      headers,
      body: body ? JSON.stringify(body) : undefined,
    });
    const data = await res.json().catch(() => ({}));
    if (!res.ok) throw new Error(data.error || `HTTP ${res.status}`);
    return data;
  }

  // Background refreshes wait while the viewer is typing in an editor or name field.
  const busy = () => editing !== null || changingName ||
    (shadow.activeElement && shadow.activeElement.localName === "input");

  async function load(force) {
    try {
      const data = await request("GET", "");
      const raw = JSON.stringify(data.comments || []);
      if (!force && (raw === loaded || busy())) return;
      loaded = raw;
      comments = data.comments || [];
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
    await load(true);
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
    closeEntryMenu();
  }

  function focusThread(number) {
    const item = ui.panel.querySelector(`.thread[data-number="${number}"]`);
    if (!item) return;
    const heading = ui.panel.querySelector(".tabs");
    ui.panel.scrollTop = item.offsetTop - (heading ? heading.offsetHeight : 0) - 10;
    item.classList.remove("active");
    void item.offsetWidth;
    item.classList.add("active");
  }

  function showOnPage(target) {
    showPanel(false);
    target.scrollIntoView({ block: "center", behavior: "smooth" });
    setTimeout(() => placeHighlight(target, true), 350);
  }

  let toastTimer = 0;
  function toast(message) {
    ui.toast.textContent = message;
    ui.toast.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { ui.toast.hidden = true; }, 1800);
  }

  async function copyLink(c) {
    const url = new URL(location.href);
    url.hash = `${LINK_PREFIX}${c.number}`;
    try {
      await navigator.clipboard.writeText(url.href);
      toast("Link copied");
    } catch (_) {
      prompt("Copy this link", url.href);
    }
  }

  function openEntryMenu(anchor, items) {
    ui.entryMenu.textContent = "";
    for (const [label, action, danger] of items) {
      const b = button(label, danger ? "danger" : "", () => {
        closeEntryMenu();
        action();
      });
      b.setAttribute("role", "menuitem");
      ui.entryMenu.appendChild(b);
    }
    ui.entryMenu.hidden = false;
    const r = anchor.getBoundingClientRect();
    const w = ui.entryMenu.offsetWidth;
    const h = ui.entryMenu.offsetHeight;
    ui.entryMenu.style.left = `${Math.max(8, Math.min(r.right - w, innerWidth - w - 8))}px`;
    ui.entryMenu.style.top = `${r.bottom + h + 4 < innerHeight ? r.bottom + 4 : Math.max(8, r.top - h - 4)}px`;
  }

  function closeEntryMenu() {
    ui.entryMenu.hidden = true;
  }

  function openComposer(target, selected) {
    setMode(false);
    closeMenu();
    draft = { target, selected };
    placeHighlight(target);
    ui.target.textContent = selected ? `“${selected}”` : textOf(target) || `<${target.localName}>`;
    ui.err.textContent = "";
    ui.text.value = "";
    ui.name.value = myName;
    ui.name.hidden = Boolean(myName);
    ui.composer.hidden = false;
    const r = target.getBoundingClientRect();
    const w = ui.composer.offsetWidth;
    const h = ui.composer.offsetHeight;
    ui.composer.style.left = `${Math.max(12, Math.min(r.left, innerWidth - w - 12))}px`;
    ui.composer.style.top = `${r.bottom + h + 16 < innerHeight ? r.bottom + 8 : Math.max(12, r.top - h - 8)}px`;
    (myName ? ui.text : ui.name).focus({ preventScroll: true });
  }

  function closeComposer() {
    ui.composer.hidden = true;
    draft = null;
    placeHighlight(null);
  }

  async function save() {
    const body = ui.text.value.trim();
    if (!body || !draft) return;
    const author = myName || rememberName(ui.name.value);
    if (!author) {
      ui.err.textContent = "Enter your name";
      ui.name.focus();
      return;
    }
    const { target, selected } = draft;
    const shallow = target.cloneNode(false);
    const html = shallow.outerHTML.replace(/<\/[^>]+>$/, (end) => (target.childNodes.length ? "…" : "") + end);
    ui.save.disabled = true;
    try {
      const created = await request("POST", "", {
        version,
        path,
        selector: selectorOf(target),
        element_text: textOf(target),
        element_html: clip(html, LIMITS.html),
        selected_text: selected,
        viewport: { width: Math.max(1, innerWidth), height: Math.max(1, innerHeight) },
        author,
        body,
      });
      closeComposer();
      await load(true);
      const c = comments.find((item) => item.number === created.number);
      if (c) openThread(c, false);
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

  function openLinkedThread() {
    const match = location.hash.match(new RegExp(`^#${LINK_PREFIX}(\\d+)$`));
    if (!match) return;
    const c = here().find((item) => item.number === Number(match[1]));
    if (c) openThread(c, true);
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
    if (!ui.panel.hidden) load();
  });
  $(".cancel").addEventListener("click", closeComposer);
  ui.save.addEventListener("click", save);
  $(".menu-add").addEventListener("click", () => {
    const target = menuTarget;
    const selection = currentSelection();
    closeMenu();
    if (target) openComposer(target, selection && target.contains(selection.target) ? selection.text : null);
  });
  shadow.addEventListener("click", (e) => {
    if (!ui.entryMenu.hidden && !e.composedPath().includes(ui.entryMenu)) closeEntryMenu();
  });

  document.addEventListener("mouseover", (e) => {
    if (!commenting || ours(e)) return;
    placeHighlight(pageElement(e.target));
  }, true);
  document.addEventListener("click", (e) => {
    if (ours(e)) return;
    closeMenu();
    closeEntryMenu();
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
      if (!ui.entryMenu.hidden) closeEntryMenu();
      else if (!ui.menu.hidden) closeMenu();
      else if (!ui.composer.hidden) closeComposer();
      else if (commenting) setMode(false);
      else showPanel(false);
    }
  }, true);
  ui.text.addEventListener("keydown", (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === "Enter") save();
  });
  addEventListener("hashchange", openLinkedThread);

  let frame = 0;
  const reflow = () => {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(renderPins);
  };
  addEventListener("resize", reflow);
  addEventListener("load", reflow);
  new ResizeObserver(reflow).observe(document.documentElement);

  setInterval(() => {
    if (document.visibilityState === "visible" && !ui.panel.hidden) load();
  }, 20000);
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") load();
  });

  document.documentElement.appendChild(host);
  load(true).then(openLinkedThread);
})();
