"use strict";
// The question window: a macro's [?Question]s, asked when it expands.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (sel) => document.querySelector(sel);

let state = null;
window.typingEnabled = () => !!state?.vietnamese;
window.imState = () => state;
const followState = (s) => {
  state = s;
  if (s) {
    Theme.apply(s.settings.appearance);
    I18n.setLang(s.uiLang);
  }
};
invoke("get_state").then(followState);
listen("state", (ev) => followState(ev.payload));

// The last answer to each question is offered again (selected, so typing
// replaces it).
const remembered = (q) => localStorage.getItem(`answer:${q.toLowerCase()}`) || "";
const remember = (q, a) => localStorage.setItem(`answer:${q.toLowerCase()}`, a);

let questions = [];
async function load() {
  const ask = await invoke("ask_get");
  if (!ask) return;
  questions = ask.questions;
  $("#key").textContent = ask.key;
  $("#fields").replaceChildren(...questions.map((q, i) => {
    const input = Object.assign(document.createElement("input"), {
      id: `q${i}`, value: remembered(q), autocomplete: "off", spellcheck: false,
    });
    const label = Object.assign(document.createElement("label"), { className: "field" });
    label.append(Object.assign(document.createElement("span"), { textContent: q }), input);
    return label;
  }));
  // A new window is made hidden: show it now that it has the questions.
  await invoke("window_ready");
  const first = $("#q0");
  if (first) { first.focus(); first.select(); }
}
listen("ask", load);
load();

let done = false;
async function finish(answers) {
  if (done) return;
  done = true;
  try { await invoke("ask_answer", { answers }); } finally { done = false; }
}
$("#form").onsubmit = async (ev) => {
  ev.preventDefault();
  await window.typingDone(); // the last keys may still be on their way
  const answers = {};
  questions.forEach((q, i) => {
    answers[q] = $(`#q${i}`).value;
    remember(q, answers[q]);
  });
  finish(answers);
};
$("#cancel").onclick = () => finish(null);
document.addEventListener("keydown", (ev) => { if (ev.key === "Escape") finish(null); });
