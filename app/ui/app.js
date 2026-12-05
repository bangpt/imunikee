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
  $$(".tabs button").forEach((b) => b.classList.toggle("active", b.dataset.tab === name));
  $$(".tab").forEach((t) => t.classList.toggle("active", t.id === "tab-" + name));
  if (name === "output") $("#notice-dot").hidden = true;
}
$$(".tabs button").forEach((b) => b.addEventListener("click", () => openTab(b.dataset.tab)));

// ---------------------------------------------------------------- render
function render(state) {
  S = state;
  const s = state.settings, e = s.hook.engine;
  const vi = state.vietnamese;
  $("#badge").textContent = vi ? "V" : "E";
  $("#badge").classList.toggle("en", !vi);
  $("#mode-vi").setAttribute("aria-checked", vi);
  $("#mode-en").setAttribute("aria-checked", !vi);
  const im = state.inputMethods.find((m) => m.id === e.inputMethod)?.name;
  const cs = state.charsets.find((c) => c.id === e.charset)?.name;
  $("#summary").textContent = `${vi ? "Vietnamese" : "English"} · ${im} · ${cs}` +
    (s.hook.output === "clipboard" ? " · via clipboard" : "");
  const err = $("#start-error");
  err.hidden = !state.startError;
  err.textContent = state.startError || "";
  const cf = $("#conflicts");
  cf.hidden = !state.conflicts.length;
  cf.textContent = state.conflicts.length
    ? `Another Vietnamese input method is running (${state.conflicts.join(", ")}). ` +
      "Two input methods process every key twice and garble your text: exit the other one, or switch Imunikee to English."
    : "";

  // General
  fillSelect($("#input-method"), state.inputMethods, e.inputMethod);
  fillSelect($("#charset"), state.charsets, e.charset);
  $$("#switch-key button").forEach((b) => b.setAttribute("aria-checked", b.dataset.value === s.hook.switchKey));
  $("#shortcuts").checked = s.hook.shortcuts;
  const slots = $("#slots");
  if (!slots.children.length) {
    s.charsetSlots.forEach((_, i) => {
      const sel = el("select", { onchange: () => save((n) => (n.charsetSlots[i] = sel.value)) });
      slots.append(el("label", { textContent: `Ctrl+Shift+F${i + 1}` }, sel));
    });
  }
  [...slots.querySelectorAll("select")].forEach((sel, i) => fillSelect(sel, state.charsets, s.charsetSlots[i]));
  $("#autostart").checked = s.autostart;
  $("#show-on-start").checked = s.showOnStart;
  $("#per-app").checked = s.hook.perAppMode;
  renderAppModes();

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

  // About
  $("#version").textContent = state.version;
  $("#elevated").textContent = state.elevated
    ? "Running as administrator: Imunikee can type into programs that run as administrator."
    : "Not running as administrator: programs that run as administrator are left alone (Windows does not allow typing into them). Run Imunikee as administrator if you need Vietnamese there.";
}

// ---------------------------------------------------------------- general
$("#mode-vi").onclick = () => invoke("set_vietnamese", { on: true });
$("#mode-en").onclick = () => invoke("set_vietnamese", { on: false });
$("#input-method").onchange = (ev) => save((n) => (n.hook.engine.inputMethod = ev.target.value));
$("#charset").onchange = (ev) => save((n) => (n.hook.engine.charset = ev.target.value));
$$("#switch-key button").forEach((b) => (b.onclick = () => save((n) => (n.hook.switchKey = b.dataset.value))));
$("#shortcuts").onchange = (ev) => save((n) => (n.hook.shortcuts = ev.target.checked));
$("#autostart").onchange = (ev) => save((n) => (n.autostart = ev.target.checked));
$("#show-on-start").onchange = (ev) => save((n) => (n.showOnStart = ev.target.checked));
$$("[data-opt]").forEach((c) => (c.onchange = () => save((n) => (n.hook.engine[c.dataset.opt] = c.checked))));
$("#per-app").onchange = (ev) => save((n) => (n.hook.perAppMode = ev.target.checked));

function renderAppModes() {
  const modes = Object.entries(S.settings.appModes || {});
  $("#app-count").textContent = modes.length;
  $("#forget-apps").hidden = !modes.length;
  $("#app-modes").replaceChildren(
    ...(modes.length ? modes.map(([exe, on]) => {
      const seg = el("div", { className: "seg small", role: "radiogroup", ariaLabel: `Mode for ${exe}` },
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
        el("td", { className: "x" }, el("button", { textContent: "Forget",
          onclick: () => invoke("set_app_mode", { exe, on: null }).catch(alert) })));
    }) : [el("tr", {}, el("td", { className: "hint", textContent: "None yet: switch the mode in a program and it appears here." }))])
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
        ...Object.entries(MODE_NAMES).map(([v, t]) => el("option", { value: v, textContent: t })));
      sel.value = r.mode;
      return el("tr", {},
        el("td", { className: "key", textContent: r.exe }),
        el("td", {}, sel),
        el("td", { className: "x" }, el("button", { textContent: "Remove", onclick: () => save((n) => n.hook.appRules.splice(i, 1)) })));
    }) : [el("tr", {}, el("td", { colSpan: 3, className: "hint", textContent: "No rules yet." }))])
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
      : [el("li", { className: "hint", textContent: "None. Clipboard output is working normally." })])
  );
}
$("#clear-notices").onclick = () => invoke("clear_notices");

// ---------------------------------------------------------------- macros
let macroEdit = null; // key being edited
/// Under a replacement that uses placeholders: what it gives right now.
function previewLine(text) {
  if (!/[\[{]/.test(text)) return "";
  const line = el("div", { className: "preview" });
  invoke("expand_preview", { texts: [text], placeholders: phList() })
    .then(([v]) => { if (v !== text) line.textContent = `→ ${v}`; })
    .catch(() => {});
  return line;
}
function renderMacros() {
  const f = $("#macro-filter").value.trim().toLowerCase();
  const rows = S.macros.filter((m) => !f || m.key.toLowerCase().includes(f) || m.text.toLowerCase().includes(f));
  $("#macros").replaceChildren(
    ...(rows.length ? rows.map((m) => el("tr", {},
      el("td", { className: "key", textContent: m.key }),
      el("td", { className: "text" }, m.text, previewLine(m.text)),
      el("td", { className: "x" },
        el("button", { textContent: "Edit", onclick: () => {
          macroEdit = m.key;
          $("#macro-key").value = m.key;
          $("#macro-text").value = m.text;
          fitMacroText();
          $("#macro-add").textContent = "Save";
          $("#macro-text").focus();
        } }), " ",
        el("button", { textContent: "Delete", onclick: () => saveMacros(S.macros.filter((x) => x.key !== m.key)) }))))
      : [el("tr", {}, el("td", { colSpan: 3, className: "hint", textContent: S.macros.length ? "No match." : "No macros yet." }))])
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
  if (/\s/.test(key)) { alert("An abbreviation cannot contain spaces."); return; }
  const rest = S.macros.filter((m) => m.key !== key && m.key !== macroEdit);
  saveMacros([...rest, { key, text }]);
  macroEdit = null;
  $("#macro-key").value = $("#macro-text").value = "";
  fitMacroText();
  $("#macro-add").textContent = "Add";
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
  { text: "[?Question]", select: "Question", title: "Ask when the macro expands" },
];
const RESERVED = ["cursor", "clipboard"];
function renderPlaceholders() {
  const list = phList();
  const chip = (text, title, onclick, cls = "chip") => el("button", { type: "button", className: cls, textContent: text, title,
    onmousedown: (ev) => ev.preventDefault(), // keep the caret in the box
    onclick });
  $("#ph-chips").replaceChildren(
    el("span", { className: "hint", textContent: "Insert:" }),
    ...list.map((p) => chip(`[${p.name}]`, `Insert [${p.name}]`, () => insertIntoMacroText(`[${p.name}]`))),
    ...BUILT_INS.map((b) => chip(b.text, b.title, () => insertIntoMacroText(b.text, b.select), "chip builtin")));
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
          el("button", { textContent: "Edit", onclick: () => {
            phEdit = p.name;
            $("#ph-name").value = p.name;
            $("#ph-value").value = p.value;
            $("#ph-add").textContent = "Save";
            $("#ph-value").focus();
          } }), " ",
          el("button", { textContent: "Delete", onclick: () => savePlaceholders(list.filter((x) => x !== p)) })));
    }) : [el("tr", {}, el("td", { colSpan: 4, className: "hint", textContent: "No placeholders yet." }))])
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
  if (/[\[\]{}]/.test(name) || name.startsWith("?")) { alert("A placeholder name cannot contain [ ] { } or start with ?."); return; }
  if (RESERVED.includes(name.toLowerCase())) { alert(`[${name}] is built in; choose another name.`); return; }
  const list = phList().map((p) => ({ ...p }));
  const editing = phEdit === null ? -1 : list.findIndex((p) => sameName(p.name, phEdit));
  const clash = list.findIndex((p, i) => i !== editing && sameName(p.name, name));
  if (clash >= 0 && editing >= 0) list.splice(clash, 1);
  const at = editing >= 0 ? list.findIndex((p) => sameName(p.name, phEdit)) : clash;
  if (at >= 0) list[at] = { name, value }; else list.push({ name, value });
  savePlaceholders(list);
  phEdit = null;
  $("#ph-name").value = $("#ph-value").value = "";
  $("#ph-add").textContent = "Add";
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

// Vietnamese typing in this window: typing.js (asks typingEnabled()).
window.typingEnabled = () => !!S && S.vietnamese;

// ---------------------------------------------------------------- wiring
document.addEventListener("keydown", (ev) => { if (ev.key === "Escape") invoke("hide_window"); });
listen("state", (ev) => render(ev.payload));
listen("open-tab", (ev) => openTab(ev.payload));
listen("notice", () => {
  if (!$("#tab-output").classList.contains("active")) $("#notice-dot").hidden = false;
});
invoke("get_state").then(render);
