"use strict";
// The date and time format guide: every example is worked out by Imunikee's
// own formatter, at the current time, and refreshed each second.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;
const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => [...document.querySelectorAll(sel)];

function el(tag, props = {}, ...kids) {
  const e = Object.assign(document.createElement(tag), props);
  for (const k of kids) e.append(k);
  return e;
}

// Typing (Vietnamese inside quotes) and the theme follow the app's state.
let state = null;
window.typingEnabled = () => !!state?.vietnamese;
window.imState = () => state;
const follow = (s) => {
  state = s;
  if (s) Theme.apply(s.settings.appearance);
};
invoke("get_state").then(follow);
listen("state", (ev) => follow(ev.payload));

const CODES = [
  ["yyyy", "Năm, 4 chữ số"],
  ["yy", "Năm, 2 chữ số"],
  ["M", "Tháng, số (1–12)"],
  ["MM", "Tháng, 2 chữ số (01–12)"],
  ["MMM", "Tên tháng ngắn"],
  ["MMMM", "Tên tháng đầy đủ"],
  ["d", "Ngày trong tháng (1–31)"],
  ["dd", "Ngày, 2 chữ số (01–31)"],
  ["ddd", "Thứ, ngắn"],
  ["dddd", "Thứ, đầy đủ"],
  ["H", "Giờ, 24 tiếng (0–23)"],
  ["HH", "Giờ, 24 tiếng, 2 chữ số"],
  ["h", "Giờ, 12 tiếng (1–12)"],
  ["hh", "Giờ, 12 tiếng, 2 chữ số"],
  ["m", "Phút (0–59)"],
  ["mm", "Phút, 2 chữ số"],
  ["s", "Giây (0–59)"],
  ["ss", "Giây, 2 chữ số"],
  ["tt", "Sáng hay chiều (dùng với h, hh)"],
  ["fff", "Phần nghìn giây"],
];

const SAMPLES = {
  lang: [
    ["{Now:dddd|vi}"],
    ["{Now:dddd}"],
    ["{Now:MMMM yyyy|vi}"],
    ["{Now:MMMM yyyy}"],
    ["{Now:dddd|vi} ({Now:dddd})"],
  ],
  shift: [
    ["{Now-1d:dd/MM/yyyy}", "Hôm qua"],
    ["{Now+1d:dd/MM/yyyy}", "Ngày mai"],
    ["{Now+2d:dddd, dd/MM|vi}", "Ngày kia"],
    ["{Now+1w:dd/MM/yyyy}", "Một tuần sau"],
    ["{Now-1w:dd/MM/yyyy}", "Một tuần trước"],
    ["{Now+1M:dd/MM/yyyy}", "Một tháng sau"],
    ["{Now+1M-1d:dd/MM/yyyy}", "Một tháng sau, trừ một ngày (hạn hợp đồng)"],
    ["{Now+1y:yyyy}", "Năm sau"],
    ["{Now+2h:HH:mm}", "Hai giờ nữa"],
    ["{Now-30m:HH:mm}", "Ba mươi phút trước"],
  ],
  quote: [
    ["{Now:Ngày dd}", "Sai: chữ y trong “Ngày” thành số năm"],
    ["{Now:'Ngày' dd}", "Đúng"],
    ["{Now:HHhmm}", "Sai: chữ h thành số giờ"],
    ["{Now:HH'h'mm}", "Đúng"],
    ["{Now:HH\\hmm}", "Cũng đúng, dùng \\"],
  ],
  common: [
    ["{Now:dd/MM/yyyy}"],
    ["{Now:dd/MM/yyyy HH:mm}"],
    ["{Now:HH:mm}"],
    ["{Now:HH'h'mm}"],
    ["{Now:hh:mm tt|vi}"],
    ["{Now:'ngày' dd 'tháng' MM 'năm' yyyy}"],
    ["{Now:dddd, 'ngày' d 'tháng' M 'năm' yyyy|vi}"],
    ["{Now:dddd, dd/MM/yyyy|vi}"],
    ["{Now:ddd dd/MM|vi}"],
    ["{Now:MMMM 'năm' yyyy|vi}"],
    ["{Now:yyyy-MM-dd}"],
    ["{Now:yyyyMMdd_HHmmss}"],
    ["{Now:dddd, MMMM d, yyyy}"],
  ],
};

/// Every element that shows a result, and the text it is worked out from.
const live = [];

function copyButton(text) {
  const b = el("button", { textContent: "Chép", title: `Chép ${text}` });
  b.onclick = async () => {
    await navigator.clipboard.writeText(text);
    b.textContent = "Đã chép";
    setTimeout(() => (b.textContent = "Chép"), 1500);
  };
  return b;
}

function build() {
  $("#codes").replaceChildren(...CODES.map(([code, meaning]) => {
    const vi = el("td", { className: "out" }), en = el("td", { className: "out" });
    live.push([vi, `{Now:${code}|vi}`], [en, `{Now:${code}}`]);
    return el("tr", {}, el("td", { className: "key" }, el("code", { textContent: code })),
      el("td", { textContent: meaning }), vi, en);
  }));
  $$(".samples").forEach((body) => {
    body.replaceChildren(...SAMPLES[body.dataset.samples].map(([text, meaning]) => {
      const out = el("td", { className: "out" });
      live.push([out, text]);
      const cells = [el("td", { className: "key" }, el("code", { textContent: text }))];
      if (meaning !== undefined) cells.push(el("td", { textContent: meaning }));
      return el("tr", {}, ...cells, out, el("td", { className: "x" }, copyButton(text)));
    }));
  });
  $$(".live").forEach((e) => live.push([e, e.dataset.f]));
}

const tryText = () => `{Now:${$("#fmt").value}}`;
async function refresh() {
  const texts = [...live.map(([, t]) => t), tryText()];
  try {
    const out = await invoke("expand_preview", { texts, placeholders: [] });
    live.forEach(([e], i) => (e.textContent = out[i]));
    $("#try-out").textContent = out[out.length - 1];
  } catch { /* the app is busy; next second */ }
}

build();
refresh();
setInterval(() => { if (!document.hidden) refresh(); }, 1000);
$("#fmt").addEventListener("input", refresh);
$("#try-copy").onclick = async () => {
  await navigator.clipboard.writeText(tryText());
  $("#try-copy").textContent = "Đã chép";
  setTimeout(() => ($("#try-copy").textContent = "Chép"), 1500);
};
