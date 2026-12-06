"use strict";
// English or Vietnamese for Imunikee's windows.
//  - Text in the pages is written in both languages side by side,
//    <span lang="en">…</span><span lang="vi">…</span>; style.css hides the
//    other one.
//  - Attributes: data-vi-placeholder / data-vi-title / data-vi-aria-label
//    hold the Vietnamese; <option data-vi="…"> the same for options.
//  - Text made by scripts goes through t("English text", ...args).
(() => {
const VI = {
  // general
  "Another Vietnamese input method is running ({0}). Two input methods process every key twice and garble your text: exit the other one, or switch Imunikee to English.":
    "Một bộ gõ tiếng Việt khác đang chạy ({0}). Hai bộ gõ cùng xử lý mỗi phím nên chữ sẽ bị sai: hãy thoát bộ gõ kia, hoặc chuyển Imunikee sang English.",
  "Mode for {0}": "Chế độ cho {0}",
  "Forget": "Quên",
  "None yet: switch the mode in a program and it appears here.": "Chưa có: chuyển chế độ trong một chương trình, chương trình đó sẽ hiện ở đây.",
  // output
  "Type directly": "Gõ trực tiếp",
  "Paste via clipboard": "Dán qua clipboard",
  "Off": "Tắt",
  "On": "Bật",
  "V/E": "V/E",
  "Edge": "Viền",
  "Sound": "Âm báo",
  "Remove": "Xoá",
  "No rules yet.": "Chưa có quy tắc nào.",
  "None. Clipboard output is working normally.": "Không có. Xuất chữ qua clipboard đang hoạt động bình thường.",
  // macros
  "Edit": "Sửa",
  "Save": "Lưu",
  "Delete": "Xoá",
  "Add": "Thêm",
  "No match.": "Không tìm thấy.",
  "No macros yet.": "Chưa có từ gõ tắt nào.",
  "An abbreviation cannot contain spaces.": "Từ viết tắt không được có dấu cách.",
  "Insert:": "Chèn:",
  "Insert {0}": "Chèn {0}",
  "Where the cursor goes after the text is put in": "Vị trí con trỏ sau khi chèn chữ",
  "The text you have copied": "Đoạn chữ bạn đã sao chép",
  "Ask when the macro expands": "Hỏi bạn khi gõ tắt được thay",
  "Question": "Câu hỏi",
  "No placeholders yet.": "Chưa có biến nào.",
  "A placeholder name cannot contain [ ] { } or start with ?.": "Tên biến không được chứa [ ] { } hay bắt đầu bằng ?.",
  "[{0}] is built in; choose another name.": "[{0}] là biến có sẵn; hãy chọn tên khác.",
  // appearance
  "System": "Hệ thống", "Follows Windows": "Theo Windows",
  "Light": "Sáng", "Paper": "Giấy", "Sand": "Cát", "Linen": "Vải lanh", "Dark": "Tối", "Gray": "Xám", "Ink": "Mực",
  "Theme": "Theo giao diện", "Red": "Đỏ", "Amber": "Hổ phách", "Rose": "Hồng", "Blue": "Xanh dương",
  "Emerald": "Xanh lục", "Grape": "Tím", "Mono": "Đơn sắc",
  // about
  "Version {0}": "Phiên bản {0}",
  "Running as administrator": "Đang chạy với quyền quản trị",
  "Not running as administrator": "Không chạy với quyền quản trị",
  "Imunikee can type into programs that run as administrator too.": "Imunikee gõ được cả vào các chương trình chạy với quyền quản trị.",
  "Programs that run as administrator are left alone: Windows does not let a normal program type into them. Run Imunikee as administrator if you need Vietnamese there.":
    "Imunikee không gõ vào các chương trình chạy với quyền quản trị, vì Windows không cho phép. Nếu cần gõ tiếng Việt trong đó, hãy chạy Imunikee với quyền quản trị.",
  // question window
  "Fill in for": "Điền thông tin cho",
};

let lang = "en";
function t(s, ...args) {
  let r = lang === "vi" && VI[s] !== undefined ? VI[s] : s;
  args.forEach((a, i) => (r = r.replaceAll(`{${i}}`, a)));
  return r;
}

const ATTRS = ["placeholder", "title", "aria-label"];
function translateDom() {
  for (const attr of ATTRS) {
    document.querySelectorAll(`[data-vi-${attr}]`).forEach((e) => {
      if (!e.hasAttribute(`data-en-${attr}`)) e.setAttribute(`data-en-${attr}`, e.getAttribute(attr) ?? "");
      e.setAttribute(attr, e.getAttribute(`data-${lang}-${attr}`));
    });
  }
  document.querySelectorAll("option[data-vi]").forEach((o) => {
    if (o.dataset.en === undefined) o.dataset.en = o.textContent;
    o.textContent = o.dataset[lang];
  });
}

/// Switch the language; returns whether it changed.
function setLang(l) {
  const next = l === "vi" ? "vi" : "en";
  const changed = next !== lang || !document.documentElement.dataset.lang;
  lang = next;
  document.documentElement.dataset.lang = lang;
  document.documentElement.lang = lang;
  if (document.readyState !== "loading") translateDom();
  try { localStorage.setItem("lang", lang); } catch { /* ignore */ }
  return changed;
}

// At once from the last choice (the state brings the real one), so the
// window never shows the other language first.
let saved = null;
try { saved = localStorage.getItem("lang"); } catch { /* ignore */ }
const windowsVietnamese = (navigator.language || "").toLowerCase().startsWith("vi");
setLang(saved || (windowsVietnamese ? "vi" : "en"));
document.addEventListener("DOMContentLoaded", translateDom);

window.I18n = { t, setLang, lang: () => lang };
window.t = t;
})();
