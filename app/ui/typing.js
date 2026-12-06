"use strict";
// Vietnamese typing in Imunikee's own windows, shared by the settings window
// and the question window. The page sets window.typingEnabled().
(() => {
const { invoke } = window.__TAURI__.core;
// Keys typed into Imunikee's own windows never reach the system keyboard
// hook (WebView2 takes them first), so the text fields here run the engine
// themselves.
let typing = Promise.resolve();
const NAV_KEYS = new Set(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End",
  "PageUp", "PageDown", "Delete", "Tab", "Escape", "Enter"]);
const isTextField = (t) =>
  (t.tagName === "TEXTAREA" && !t.readOnly) ||
  (t.tagName === "INPUT" && ["text", "search", ""].includes(t.type) && !t.readOnly);

const BACKSPACE = "\b";

// The switch key, for the same reason: Ctrl+Shift (pressed together and
// released with nothing else in between) or Alt+Z, as the hook does it.
// The page sets window.imState() to its last state snapshot.
let armed = false;
function toggleMode() {
  const s = window.imState?.();
  if (!s) return;
  typing = typing.then(() => invoke("ui_reset"));
  invoke("set_vietnamese", { on: !s.vietnamese }).catch(() => {});
}
document.addEventListener("keydown", (ev) => {
  const key = window.imState?.()?.settings?.hook?.switchKey;
  const cs = ev.key === "Control" || ev.key === "Shift";
  if (key === "ctrl-shift") {
    armed = cs && ((ev.ctrlKey && ev.shiftKey && !ev.altKey && !ev.metaKey) || armed);
  } else if (key === "alt-z" && ev.code === "KeyZ" && ev.altKey && !ev.ctrlKey && !ev.shiftKey && !ev.metaKey) {
    ev.preventDefault();
    ev.stopImmediatePropagation();
    if (!ev.repeat) toggleMode();
  }
}, true);
document.addEventListener("keyup", (ev) => {
  if (armed && (ev.key === "Control" || ev.key === "Shift")) {
    armed = false;
    toggleMode();
  }
}, true);
window.addEventListener("blur", () => (armed = false));

/// Fields marked `data-placeholders` take [Name] and {Now:format} as typed:
/// Telex would turn `[` into ơ and the `dd` of a date format into đ. Text
/// in quotes inside a format ('ngày') and a [?Question] are Vietnamese.
/// Fields marked `data-format` hold a bare date format.
const inQuotes = (s) => (s.match(/['"]/g) || []).length % 2 === 1;
function typedAsIs(field, ch) {
  const before = field.value.slice(0, field.selectionStart);
  if ("format" in field.dataset) return !inQuotes(before);
  if (!("placeholders" in field.dataset)) return false;
  if ("[]{}".includes(ch)) return true;
  const brace = before.lastIndexOf("{");
  if (brace > before.lastIndexOf("}")) return !inQuotes(before.slice(brace));
  const bracket = before.lastIndexOf("[");
  return bracket > before.lastIndexOf("]") && before[bracket + 1] !== "?";
}

/// Apply what the engine returned for one key to a text field. `edit` is
/// null when the key should act normally.
function applyEdit(field, ch, edit) {
  const v = field.value;
  let start = field.selectionStart;
  const end = field.selectionEnd;
  const deleteBefore = (n) => {
    if (start === end) start -= [...v.slice(0, start)].slice(-n).join("").length;
  };
  let insert;
  if (edit) {
    deleteBefore(edit.backspaces);
    insert = edit.insert;
  } else if (ch === BACKSPACE) {
    deleteBefore(1);
    insert = "";
  } else {
    insert = ch;
  }
  const next = v.slice(0, start) + insert + v.slice(end);
  if (field.maxLength > 0 && [...next].length > field.maxLength) return;
  field.value = next;
  field.selectionStart = field.selectionEnd = start + insert.length;
  field.dispatchEvent(new Event("input", { bubbles: true }));
}

document.addEventListener("keydown", (ev) => {
  const f = ev.target;
  if (!window.typingEnabled?.() || !isTextField(f) || ev.isComposing) return;
  if (ev.ctrlKey || ev.altKey || ev.metaKey || NAV_KEYS.has(ev.key)) {
    typing = typing.then(() => invoke("ui_reset"));
    return;
  }
  const ch = ev.key === "Backspace" ? BACKSPACE : ev.key;
  if ([...ch].length !== 1) return;
  if (f.selectionStart !== f.selectionEnd) typing = typing.then(() => invoke("ui_reset"));
  ev.preventDefault();
  typing = typing
    .then(() => typedAsIs(f, ch)
      ? invoke("ui_reset").then(() => null)
      : invoke("ui_key", { ch, shift: ev.shiftKey }))
    .then((edit) => applyEdit(f, ch, edit))
    .catch(() => applyEdit(f, ch, null));
}, true);
["mousedown", "focusin"].forEach((t) => document.addEventListener(t, () => {
  typing = typing.then(() => invoke("ui_reset"));
}, true));

// Lets a form wait until every typed key has reached its field.
window.typingDone = () => typing;
})();
