"use strict";
// Vietnamese typing in Imunikee's own windows, shared by the settings window
// and the question window. The page sets window.typingEnabled().
(() => {
const { invoke } = window.__TAURI__.core;
// Keys typed into Imunikee's own window never reach the system keyboard hook
// (WebView2), so the text fields here run the engine themselves.
let typing = Promise.resolve();
const NAV_KEYS = new Set(["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Home", "End",
  "PageUp", "PageDown", "Delete", "Tab", "Escape", "Enter"]);
const isTextField = (t) =>
  (t.tagName === "TEXTAREA" && !t.readOnly) ||
  (t.tagName === "INPUT" && ["text", "search", ""].includes(t.type) && !t.readOnly);

const BACKSPACE = "\b";

/// Fields marked `data-placeholders` take [Name] and {Now:format} as typed:
/// Telex would turn `[` into ơ and the `dd` of a date format into đ.
function typedAsIs(field, ch) {
  if (!("placeholders" in field.dataset)) return false;
  if ("[]{}".includes(ch)) return true;
  const before = field.value.slice(0, field.selectionStart);
  return before.lastIndexOf("[") > before.lastIndexOf("]") || before.lastIndexOf("{") > before.lastIndexOf("}");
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
