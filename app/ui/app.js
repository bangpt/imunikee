"use strict";
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => [...document.querySelectorAll(sel)];
let S = null; // last state snapshot from the backend

function el(tag, props = {}, ...kids) {
  const e = Object.assign(document.createElement(tag), props);
  for (const k of kids) e.append(k);
  return e;
}

function fillSelect(sel, choices, value) {
  if (sel.options.length !== choices.length) {
    sel.replaceChildren(...choices.map((c) => el("option", { value: c.id, textContent: c.name })));
  }
  sel.value = value;
}

async function save(mutate) {
  const next = structuredClone(S.settings);
  mutate(next);
  try {
    await invoke("save_settings", { settings: next });
  } catch (e) {
    alert(e);
  }
}

// ---------------------------------------------------------------- tabs
function openTab(name) {
  const btn = $$(".rail nav button").find((b) => b.dataset.tab === name);
  if (!btn) return;
  $$(".rail nav button").forEach((b) => b.classList.toggle("active", b === btn));
  $$(".tab").forEach((t) => t.classList.toggle("active", t.id === "tab-" + name));
  $("#title").replaceChildren(...[...btn.querySelectorAll("span[lang]")].map((s) => s.cloneNode(true)));
  $(".body").scrollTop = 0;
  if (name === "output") $("#notice-dot").hidden = true;
  try { localStorage.setItem("tab", name); } catch { /* ignore */ }
}
$$(".rail nav button").forEach((b) => b.addEventListener("click", () => openTab(b.dataset.tab)));
// The section asked for (tray menu: Toolkit, About), else the last one used.
openTab(window.__openTab || (() => { try { return localStorage.getItem("tab"); } catch { return null; } })() || "general");

// ---------------------------------------------------------------- render
function render(state) {
  S = state;
  I18n.setLang(state.uiLang);
  const s = state.settings, e = s.hook.engine;
  const vi = state.vietnamese;
  Theme.apply(s.appearance);
  $("#badge").textContent = vi ? "V" : "E";
  $("#badge").classList.toggle("en", !vi);
  $("#mode-vi").setAttribute("aria-checked", vi);
  $("#mode-en").setAttribute("aria-checked", !vi);
  const im = state.inputMethods.find((m) => m.id === e.inputMethod)?.name;
  const cs = state.charsets.find((c) => c.id === e.charset)?.name;
  // English typing is plain: the input method and charset don't apply.
  $("#mode-name").textContent = vi ? "Tiếng Việt" : "English";
  $("#summary").textContent = vi ? `${im} · ${cs}` + (s.hook.output === "clipboard" ? " · clipboard" : "") : "";
  $("#summary").hidden = !vi;
  const err = $("#start-error");
  err.hidden = !state.startError;
  err.textContent = state.startError || "";
  const cf = $("#conflicts");
  cf.hidden = !state.conflicts.length;
  cf.textContent = state.conflicts.length
    ? t("Another Vietnamese input method is running ({0}). Two input methods process every key twice and garble your text: exit the other one, or switch Imunikee to English.", state.conflicts.join(", "))
    : "";

  // General
  fillSelect($("#input-method"), state.inputMethods, e.inputMethod);
  fillSelect($("#charset"), state.charsets, e.charset);
  $$("#switch-key button").forEach((b) => b.setAttribute("aria-checked", b.dataset.value === s.hook.switchKey));
  $("#shortcuts").checked = s.hook.shortcuts;
  $("#shortcuts-state").textContent = t(s.hook.shortcuts ? "On" : "Off");
  $$("#language button").forEach((b) => b.setAttribute("aria-checked", b.dataset.value === (s.language || "")));
  $("#macro-add").textContent = t(macroEdit === null ? "Add" : "Save");
  $("#ph-add").textContent = t(phEdit === null ? "Add" : "Save");
  const slots = $("#slots");
  if (!slots.children.length) {
    s.charsetSlots.forEach((_, i) => {
      const sel = el("select", { onchange: () => save((n) => (n.charsetSlots[i] = sel.value)) });
      const keys = el("span", { className: "keys" }, ...["Ctrl", "Shift", `F${i + 1}`].map((k) => el("kbd", { textContent: k })));
      slots.append(el("div", { className: "item" }, el("div", { className: "label" }, keys), sel));
    });
  }
  slots.classList.toggle("off", !s.hook.shortcuts);
  [...slots.querySelectorAll("select")].forEach((sel, i) => fillSelect(sel, state.charsets, s.charsetSlots[i]));
  $("#autostart").checked = s.autostart;
  $("#per-app").checked = s.hook.perAppMode;
  renderAppModes();
  renderIndicator();

  // Typing
  $$("[data-opt]").forEach((c) => (c.checked = !!e[c.dataset.opt]));

  // Output
  $$('input[name="output"]').forEach((r) => (r.checked = r.value === s.hook.output));
  $("#paste-key").value = s.hook.pasteKey;
  $("#notify").checked = s.notifyClipboard;
  renderRules();
  renderNotices();

  // Macros
  renderMacros();
  renderPlaceholders();

  // Toolkit
  fillSelect($("#tk-from"), state.charsets, s.toolkit.from);
  fillSelect($("#tk-to"), state.charsets, s.toolkit.to);
  $("#tk-tones").checked = s.toolkit.options.removeTones;
  $("#tk-upper").checked = s.toolkit.options.toUpper;
  $("#tk-lower").checked = s.toolkit.options.toLower;
  runToolkit();

  // Appearance
  renderAppearance();

  // About
  $("#version").textContent = t("Version {0}", state.version);
  $("#elevated-title").textContent = t(state.elevated ? "Running as administrator" : "Not running as administrator");
  $("#elevated").textContent = t(state.elevated
    ? "Imunikee can type into programs that run as administrator too."
    : "Programs that run as administrator are left alone: Windows does not let a normal program type into them. Run Imunikee as administrator if you need Vietnamese there.");
  const sw = s.hook.switchKey === "alt-z" ? ["Alt", "Z"] : ["Ctrl", "Shift"];
  $("#sc-switch").replaceChildren(...sw.map((k) => el("kbd", { textContent: k })));
  $("#sc-off").hidden = s.hook.shortcuts;
}

// ---------------------------------------------------------------- appearance
const appearance = () => ({ theme: "system", accent: "", density: "compact", ...(S.settings.appearance || {}) });
function setAppearance(change) {
  const next = { ...appearance(), ...change };
  Theme.apply(next); // at once; the saved state follows
  save((n) => (n.appearance = next));
}
/// A miniature of a theme: its rail, a card and the accent.
function themePreview(th, accent) {
  const c = th.c;
  const acc = Theme.ACCENTS.find((a) => a.id && a.id === accent)?.[th.look] || c.accent;
  const bar = (w, color) => el("div", { className: "p-bar", style: `width:${w};background:${color}` });
  return el("div", { className: "half", style: `background:${c.bg}` },
    el("div", { className: "p-rail", style: `background:${c.panel};border-right:1px solid ${c.line}` },
      bar("80%", c.muted), bar("60%", c.ring), bar("70%", c.ring)),
    el("div", { className: "p-main" },
      bar("50%", c.text),
      el("div", { className: "p-card", style: `background:${c.raised};box-shadow:0 0 0 1px ${c.line}` },
        el("div", { className: "p-dot", style: `background:${acc}` }),
        el("div", { style: "flex:1;display:flex;flex-direction:column;gap:4px" }, bar("90%", c.muted), bar("60%", c.faint)))));
}
function renderAppearance() {
  const a = appearance();
  const cards = [{ id: "system", name: "System", hint: "Follows Windows" }, ...Theme.THEMES];
  $("#themes").replaceChildren(...cards.map((th) => {
    const preview = el("div", { className: "preview" });
    if (th.id === "system") {
      preview.classList.add("split");
      const light = themePreview(Theme.THEMES.find((x) => x.id === "light"), a.accent);
      const dark = themePreview(Theme.THEMES.find((x) => x.id === "dark"), a.accent);
      dark.classList.add("b");
      preview.append(light, dark);
    } else {
      preview.append(themePreview(th, a.accent));
    }
    const card = el("button", { className: "card" + (a.theme === th.id ? " on" : ""), role: "radio",
      onclick: () => setAppearance({ theme: th.id }) },
      preview,
      el("span", { className: "card-title" }, t(th.name), el("span", { className: "tick-wrap" })));
    card.setAttribute("aria-checked", a.theme === th.id);
    card.querySelector(".tick-wrap").replaceWith(svgIcon("i-check", "ic tick"));
    if (th.hint) card.append(el("small", { textContent: t(th.hint) }));
    return card;
  }));
  const look = Theme.resolve(a.theme).look;
  $("#accents").replaceChildren(...Theme.ACCENTS.map((x) => {
    const color = x.id ? x[look] : Theme.resolve(a.theme).c.accent;
    const b = el("button", { className: "swatch", role: "radio", onclick: () => setAppearance({ accent: x.id }) },
      el("i", { style: `background:${color}` }), t(x.name));
    b.setAttribute("aria-checked", a.accent === x.id);
    return b;
  }));
  $$("#density button").forEach((b) => b.setAttribute("aria-checked", b.dataset.value === a.density));
}
$$("#density button").forEach((b) => (b.onclick = () => setAppearance({ density: b.dataset.value })));
function svgIcon(id, cls) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", cls);
  const use = document.createElementNS(ns, "use");
  use.setAttribute("href", `#${id}`);
  svg.append(use);
  return svg;
}

// ---------------------------------------------------------------- general
$("#mode-vi").onclick = () => invoke("set_vietnamese", { on: true });
$("#mode-en").onclick = () => invoke("set_vietnamese", { on: false });
$("#input-method").onchange = (ev) => save((n) => (n.hook.engine.inputMethod = ev.target.value));
$("#charset").onchange = (ev) => save((n) => (n.hook.engine.charset = ev.target.value));
$$("#switch-key button").forEach((b) => (b.onclick = () => save((n) => (n.hook.switchKey = b.dataset.value))));
$("#shortcuts").onchange = (ev) => save((n) => (n.hook.shortcuts = ev.target.checked));
$("#autostart").onchange = (ev) => save((n) => (n.autostart = ev.target.checked));
$$("[data-opt]").forEach((c) => (c.onchange = () => save((n) => (n.hook.engine[c.dataset.opt] = c.checked))));
$("#per-app").onchange = (ev) => save((n) => (n.hook.perAppMode = ev.target.checked));

// Mode indicator (flash, coloured edge, sound).
const IND_DEFAULTS = { flash: true, flashPosition: "caret", flashSize: 56, flashMs: 700, onAutoSwitch: true,
  edge: "off", edgeSide: "bottom", edgePx: 3, sound: false, soundVolume: 40 };
const indicator = () => ({ ...IND_DEFAULTS, ...(S.settings.hook.indicator || {}) });
const setIndicator = (change) => save((n) => (n.hook.indicator = { ...indicator(), ...change }));
function renderIndicator() {
  const c = indicator();
  $("#ind-flash").checked = c.flash;
  $("#ind-sound").checked = c.sound;
  $("#ind-auto").checked = c.onAutoSwitch;
  $("#ind-volume").value = c.soundVolume;
  $$("#indicator .seg[data-ind]").forEach((seg) => {
    const v = String(c[seg.dataset.ind]);
    seg.querySelectorAll("button").forEach((b) => b.setAttribute("aria-checked", b.dataset.value === v));
  });
  const on = { flash: c.flash, edge: c.edge !== "off", sound: c.sound };
  // The collapsed list says what is switched on.
  const parts = [[on.flash, "V/E"], [on.edge, "Edge"], [on.sound, "Sound"]].filter(([x]) => x).map(([, n]) => t(n));
  $("#indicator-state").textContent = parts.length ? parts.join(" · ") : t("Off");
  $$("#indicator .sub").forEach((row) => row.classList.toggle("off", !on[row.dataset.parent]));
  // The little badge in the first row shows the current mode.
  const badge = $("#indicator .ind-badge");
  badge.textContent = S.vietnamese ? "V" : "E";
  badge.style.background = `var(--mode-${S.vietnamese ? "vi" : "en"})`;
}
$$("#indicator .seg[data-ind]").forEach((seg) =>
  seg.querySelectorAll("button").forEach((b) => (b.onclick = () =>
    setIndicator({ [seg.dataset.ind]: "num" in seg.dataset ? Number(b.dataset.value) : b.dataset.value }))));
$("#ind-flash").onchange = (ev) => setIndicator({ flash: ev.target.checked });
$("#ind-sound").onchange = async (ev) => {
  await setIndicator({ sound: ev.target.checked });
  if (ev.target.checked) invoke("preview_indicator");
};
$("#ind-auto").onchange = (ev) => setIndicator({ onAutoSwitch: ev.target.checked });
$("#ind-volume").onchange = async (ev) => {
  await setIndicator({ soundVolume: Number(ev.target.value) });
  invoke("preview_indicator");
};
$("#ind-try").onclick = () => invoke("preview_indicator");

function renderAppModes() {
  const modes = Object.entries(S.settings.appModes || {});
  $("#app-count").textContent = modes.length;
  $("#forget-apps").hidden = !modes.length;
  $("#app-modes").replaceChildren(
    ...(modes.length ? modes.map(([exe, on]) => {
      const seg = el("div", { className: "seg small", role: "radiogroup", ariaLabel: t("Mode for {0}", exe) },
        ...[[true, "Tiếng Việt"], [false, "English"]].map(([v, t]) => {
          const b = el("button", { role: "radio", textContent: t,
            onclick: () => invoke("set_app_mode", { exe, on: v }).catch(alert) });
          b.setAttribute("aria-checked", on === v);
          if (!v) b.classList.add("en");
          return b;
        }));
      return el("tr", {},
        el("td", { className: "key", textContent: exe }),
        el("td", {}, seg),
        el("td", { className: "x" }, el("button", { textContent: t("Forget"),
          onclick: () => invoke("set_app_mode", { exe, on: null }).catch(alert) })));
    }) : [el("tr", {}, el("td", { className: "hint", textContent: t("None yet: switch the mode in a program and it appears here.") }))])
  );
}
$("#forget-apps").onclick = () => invoke("set_app_mode", { exe: null, on: null }).catch(alert);

// ---------------------------------------------------------------- output
$$('input[name="output"]').forEach((r) => (r.onchange = () => save((n) => (n.hook.output = r.value))));
$("#paste-key").onchange = (ev) => save((n) => (n.hook.pasteKey = ev.target.value));
$("#notify").onchange = (ev) => save((n) => (n.notifyClipboard = ev.target.checked));

const MODE_NAMES = { direct: "Type directly", clipboard: "Paste via clipboard", off: "Off" };
function renderRules() {
  const rules = S.settings.hook.appRules;
  $("#rules").replaceChildren(
    ...(rules.length ? rules.map((r, i) => {
      const sel = el("select", { onchange: () => save((n) => (n.hook.appRules[i].mode = sel.value)) },
        ...Object.entries(MODE_NAMES).map(([v, name]) => el("option", { value: v, textContent: t(name) })));
      sel.value = r.mode;
      return el("tr", {},
        el("td", { className: "key", textContent: r.exe }),
        el("td", {}, sel),
        el("td", { className: "x" }, el("button", { textContent: t("Remove"), onclick: () => save((n) => n.hook.appRules.splice(i, 1)) })));
    }) : [el("tr", {}, el("td", { colSpan: 3, className: "hint", textContent: t("No rules yet.") }))])
  );
}
$("#rule-form").onsubmit = (ev) => {
  ev.preventDefault();
  let exe = $("#rule-exe").value.trim().toLowerCase();
  if (!exe) return;
  if (!exe.endsWith(".exe")) exe += ".exe";
  const mode = $("#rule-mode").value;
  save((n) => {
    n.hook.appRules = n.hook.appRules.filter((r) => r.exe.toLowerCase() !== exe);
    n.hook.appRules.push({ exe, mode });
  });
  $("#rule-exe").value = "";
};

function renderNotices() {
  const list = S.notices;
  $("#notices").replaceChildren(
    ...(list.length ? list.map((n) => el("li", {},
      el("time", { textContent: new Date(n.time * 1000).toLocaleTimeString() }), n.message))
      : [el("li", { className: "hint", textContent: t("None. Clipboard output is working normally.") })])
  );
}
$("#clear-notices").onclick = () => invoke("clear_notices");

// ---------------------------------------------------------------- macros
let macroEdit = null; // key being edited
/// Under a replacement that uses placeholders: what it gives right now.
function previewLine(text) {
  if (!/[\[{]/.test(text)) return "";
  const line = el("div", { className: "preview-line" });
  invoke("expand_preview", { texts: [text], placeholders: phList() })
    .then(([v]) => { if (v !== text) line.textContent = `→ ${v}`; })
    .catch(() => {});
  return line;
}
function renderMacros() {
  const f = $("#macro-filter").value.trim().toLowerCase();
  $("#macro-count").textContent = S.macros.length;
  const rows = S.macros.filter((m) => !f || m.key.toLowerCase().includes(f) || m.text.toLowerCase().includes(f));
  $("#macros").replaceChildren(
    ...(rows.length ? rows.map((m) => el("tr", {},
      el("td", { className: "key", textContent: m.key }),
      el("td", { className: "text" }, m.text, previewLine(m.text)),
      el("td", { className: "x" },
        el("button", { textContent: t("Edit"), onclick: () => {
          macroEdit = m.key;
          $("#macro-key").value = m.key;
          $("#macro-text").value = m.text;
          fitMacroText();
          $("#macro-add").textContent = t("Save");
          $("#macro-text").focus();
        } }), " ",
        el("button", { textContent: t("Delete"), onclick: () => saveMacros(S.macros.filter((x) => x.key !== m.key)) }))))
      : [el("tr", {}, el("td", { colSpan: 3, className: "hint", textContent: t(S.macros.length ? "No match." : "No macros yet.") }))])
  );
}
// Macros and placeholders are saved together, as one library.
const library = (macros = S.macros, placeholders = S.placeholders) => ({ version: 1, macros, placeholders });
async function saveMacros(entries, placeholders = S.placeholders) {
  try { await invoke("save_macros", { library: library(entries, placeholders) }); } catch (e) { alert(e); }
}
$("#macro-filter").oninput = renderMacros;
// The replacement may span several lines: Shift+Enter starts a new line,
// Enter adds the macro. The box grows with its text.
function fitMacroText() {
  const t = $("#macro-text");
  t.style.height = "auto";
  t.style.height = `${t.scrollHeight + 2}px`;
}
$("#macro-text").addEventListener("input", fitMacroText);
$("#macro-text").addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" && !ev.shiftKey && !ev.isComposing) {
    ev.preventDefault();
    $("#macro-form").requestSubmit();
  }
});
$("#macro-form").onsubmit = (ev) => {
  ev.preventDefault();
  const key = $("#macro-key").value.trim(), text = $("#macro-text").value;
  if (!key || !text) return;
  if (/\s/.test(key)) { alert(t("An abbreviation cannot contain spaces.")); return; }
  const rest = S.macros.filter((m) => m.key !== key && m.key !== macroEdit);
  saveMacros([...rest, { key, text }]);
  macroEdit = null;
  $("#macro-key").value = $("#macro-text").value = "";
  fitMacroText();
  $("#macro-add").textContent = t("Add");
  $("#macro-key").focus();
};
// ---------------------------------------------------------------- placeholders
let phEdit = null; // name being edited
const phList = () => S.placeholders || [];
const sameName = (a, b) => a.trim().toLowerCase() === b.trim().toLowerCase();
function savePlaceholders(list) {
  saveMacros(S.macros, list);
}
/// Put `text` at the caret in the replacement box; `select` picks a part of
/// it to type over (as in [?Question]).
function insertIntoMacroText(text, select = null) {
  const t = $("#macro-text");
  const at = t.selectionStart ?? t.value.length, end = t.selectionEnd ?? at;
  t.value = t.value.slice(0, at) + text + t.value.slice(end);
  t.focus();
  const from = select ? at + text.indexOf(select) : at + text.length;
  t.selectionStart = from;
  t.selectionEnd = select ? from + select.length : from;
  fitMacroText();
}
const BUILT_INS = [
  { text: "[Cursor]", title: "Where the cursor goes after the text is put in" },
  { text: "[Clipboard]", title: "The text you have copied" },
  { text: "[?Question]", select: "Question", title: "Ask when the macro expands", vi: "[?Câu hỏi]", selectVi: "Câu hỏi" },
];
const RESERVED = ["cursor", "clipboard"];
function renderPlaceholders() {
  const list = phList();
  $("#ph-count").textContent = list.length;
  const chip = (text, title, onclick, cls = "chip") => el("button", { type: "button", className: cls, textContent: text, title,
    onmousedown: (ev) => ev.preventDefault(), // keep the caret in the box
    onclick });
  $("#ph-chips").replaceChildren(
    el("span", { className: "hint", textContent: t("Insert:") }),
    ...list.map((p) => chip(`[${p.name}]`, t("Insert {0}", `[${p.name}]`), () => insertIntoMacroText(`[${p.name}]`))),
    ...BUILT_INS.map((b) => {
      const vi = I18n.lang() === "vi" && b.vi;
      const text = vi ? b.vi : b.text;
      return chip(text, t(b.title), () => insertIntoMacroText(text, vi ? b.selectVi : b.select), "chip builtin");
    }));
  const nowCells = [];
  $("#placeholders").replaceChildren(
    ...(list.length ? list.map((p) => {
      const now = el("td", { className: "now" });
      nowCells.push(now);
      return el("tr", {},
        el("td", { className: "key", textContent: p.name }),
        el("td", { className: "value", textContent: p.value }),
        now,
        el("td", { className: "x" },
          el("button", { textContent: t("Edit"), onclick: () => {
            phEdit = p.name;
            $("#ph-name").value = p.name;
            $("#ph-value").value = p.value;
            $("#ph-add").textContent = t("Save");
            $("#ph-value").focus();
          } }), " ",
          el("button", { textContent: t("Delete"), onclick: () => savePlaceholders(list.filter((x) => x !== p)) })));
    }) : [el("tr", {}, el("td", { colSpan: 4, className: "hint", textContent: t("No placeholders yet.") }))])
  );
  if (list.length) {
    invoke("expand_preview", { texts: list.map((p) => p.value), placeholders: list })
      .then((out) => out.forEach((v, i) => (nowCells[i].textContent = v)))
      .catch(() => {});
  }
}
$("#ph-form").onsubmit = (ev) => {
  ev.preventDefault();
  const name = $("#ph-name").value.trim(), value = $("#ph-value").value;
  if (!name || !value) return;
  if (/[\[\]{}]/.test(name) || name.startsWith("?")) { alert(t("A placeholder name cannot contain [ ] { } or start with ?.")); return; }
  if (RESERVED.includes(name.toLowerCase())) { alert(t("[{0}] is built in; choose another name.", name)); return; }
  const list = phList().map((p) => ({ ...p }));
  const editing = phEdit === null ? -1 : list.findIndex((p) => sameName(p.name, phEdit));
  const clash = list.findIndex((p, i) => i !== editing && sameName(p.name, name));
  if (clash >= 0 && editing >= 0) list.splice(clash, 1);
  const at = editing >= 0 ? list.findIndex((p) => sameName(p.name, phEdit)) : clash;
  if (at >= 0) list[at] = { name, value }; else list.push({ name, value });
  savePlaceholders(list);
  phEdit = null;
  $("#ph-name").value = $("#ph-value").value = "";
  $("#ph-add").textContent = t("Add");
  $("#ph-name").focus();
};

$("#import").onclick = async () => {
  try {
    const lib = await invoke("import_macros");
    if (!lib) return;
    // Imported macros and placeholders replace ones with the same key/name.
    const macros = new Map(S.macros.map((m) => [m.key, m]));
    lib.macros.forEach((m) => macros.set(m.key, m));
    const placeholders = new Map(phList().map((p) => [p.name.toLowerCase(), p]));
    lib.placeholders.forEach((p) => placeholders.set(p.name.toLowerCase(), p));
    await saveMacros([...macros.values()], [...placeholders.values()]);
  } catch (e) { alert(e); }
};
$("#export").onclick = async () => {
  try { await invoke("export_macros", { library: library() }); } catch (e) { alert(e); }
};

// ---------------------------------------------------------------- toolkit
function tkOptions() {
  return { removeTones: $("#tk-tones").checked, toUpper: $("#tk-upper").checked, toLower: $("#tk-lower").checked };
}
async function runToolkit() {
  const text = $("#tk-in").value;
  $("#tk-out").value = text
    ? await invoke("convert_text", { text, from: $("#tk-from").value, to: $("#tk-to").value, options: tkOptions() })
    : "";
}
function saveToolkit() {
  save((n) => (n.toolkit = { from: $("#tk-from").value, to: $("#tk-to").value, options: tkOptions() }));
}
$("#tk-in").oninput = runToolkit;
$("#tk-from").onchange = $("#tk-to").onchange = saveToolkit;
$("#tk-tones").onchange = saveToolkit;
$("#tk-upper").onchange = () => { if ($("#tk-upper").checked) $("#tk-lower").checked = false; saveToolkit(); };
$("#tk-lower").onchange = () => { if ($("#tk-lower").checked) $("#tk-upper").checked = false; saveToolkit(); };
$("#tk-swap").onclick = () => {
  const a = $("#tk-from").value;
  $("#tk-from").value = $("#tk-to").value;
  $("#tk-to").value = a;
  saveToolkit();
};
$("#tk-copy").onclick = () => navigator.clipboard.writeText($("#tk-out").value);
$("#tk-clip").onclick = async () => {
  try {
    $("#tk-status").textContent = await invoke("convert_clipboard",
      { from: $("#tk-from").value, to: $("#tk-to").value, options: tkOptions() });
  } catch (e) {
    $("#tk-status").textContent = String(e);
  }
};

// ---------------------------------------------------------------- about
$("#hide").onclick = () => invoke("hide_window");
$("#quit").onclick = () => invoke("quit");
$("#open-folder").onclick = () => invoke("open_data_folder").catch(alert);
$$(".open-guide").forEach((b) => (b.onclick = () => invoke("open_guide").catch(alert)));
$$("#language button").forEach((b) => (b.onclick = () => save((n) => (n.language = b.dataset.value))));
$$("[data-link]").forEach((b) => (b.onclick = () => invoke("open_link", { which: b.dataset.link }).catch(alert)));

// Vietnamese typing and the switch key in this window: typing.js.
window.typingEnabled = () => !!S && S.vietnamese;
window.imState = () => S;

// ---------------------------------------------------------------- wiring
document.addEventListener("keydown", (ev) => { if (ev.key === "Escape") invoke("close_window"); });
listen("state", (ev) => render(ev.payload));
listen("open-tab", (ev) => openTab(ev.payload));
listen("notice", () => {
  if (!$("#tab-output").classList.contains("active")) $("#notice-dot").hidden = false;
});
// The window is made hidden: show it once it is drawn, in its theme.
invoke("get_state").then(render).finally(() => invoke("window_ready"));
