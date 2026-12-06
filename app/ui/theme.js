"use strict";
// Themes for Imunikee's windows. Every colour the pages use is a token set
// here as a CSS variable; style.css never holds a literal colour.
// The token set and most themes follow Kitab's design (github.com/t21dev/kitab);
// Nord uses the Nord palette (MIT).
(() => {
const DEPTH = {
  dark: {
    elev: "inset 0 1px 0 rgba(255,255,255,.07), 0 0 0 1px rgba(0,0,0,.5), 0 2px 6px rgba(0,0,0,.35)",
    well: "inset 0 1px 2px rgba(0,0,0,.45), inset 0 0 0 1px rgba(255,255,255,.05)",
    float: "inset 0 1px 0 rgba(255,255,255,.08), 0 0 0 1px rgba(0,0,0,.6), 0 8px 20px rgba(0,0,0,.4), 0 24px 48px rgba(0,0,0,.35)",
  },
  light: {
    elev: "0 0 0 1px rgba(20,20,40,.08), 0 1px 2px rgba(20,20,40,.08), 0 2px 6px rgba(20,20,40,.05)",
    well: "inset 0 1px 2px rgba(20,20,40,.06), inset 0 0 0 1px rgba(20,20,40,.08)",
    float: "0 0 0 1px rgba(20,20,40,.08), 0 4px 12px rgba(20,20,40,.08), 0 20px 40px rgba(20,20,40,.10)",
  },
  paper: {
    elev: "inset 0 1px 0 rgba(255,255,255,.7), 0 0 0 1px rgba(80,55,25,.12), 0 1px 3px rgba(80,55,25,.12)",
    well: "inset 0 1px 2px rgba(80,55,25,.10), inset 0 0 0 1px rgba(80,55,25,.10)",
    float: "inset 0 1px 0 rgba(255,255,255,.6), 0 0 0 1px rgba(80,55,25,.12), 0 6px 16px rgba(80,55,25,.10), 0 22px 44px rgba(80,55,25,.12)",
  },
};

// bg, panel, raised, hover, line, text, muted, faint, ring, accent, ok, warn, bad
const t = (id, name, look, depth, c) => {
  const [bg, panel, raised, hover, line, text, muted, faint, ring, accent, ok, warn, bad] = c.split(" ");
  return { id, name, look, depth, c: { bg, panel, raised, hover, line, text, muted, faint, ring, accent, ok, warn, bad } };
};
const THEMES = [
  t("light", "Light", "light", "light", "#FFFFFF #FAFAFB #FFFFFF #F3F3F5 #E8E8EC #18181B #55555D #6B6B73 #B5B5BC #B7791F #1F9D63 #B7791F #D33B3B"),
  t("paper", "Paper", "light", "paper", "#F4EEE3 #EFE8DB #FAF6EE #EDE5D7 #DCD1BF #2B241D #5F5346 #6E6253 #B5A893 #A65424 #4E8A57 #B87A1E #B5402F"),
  t("sand", "Sand", "light", "paper", "#EDE3CF #E6DBC5 #F6EEDD #E3D8C1 #CFC1A4 #2A2418 #564B39 #635843 #A99A7C #8A5A12 #476F3E #99610F #A8392A"),
  t("linen", "Linen", "light", "paper", "#ECE8E0 #E5E1D8 #F5F2EC #E2DDD3 #CFC9BC #26241F #524E47 #5F5B53 #A8A296 #3F6F6A #3F7A52 #946516 #AD3B30"),
  t("dark", "Dark", "dark", "dark", "#141415 #111112 #1E1E21 #18181A #27272B #ECECEE #A1A1A7 #8C8C92 #5C5C63 #E6B450 #4CC38A #E6B450 #F06A6A"),
  t("gray", "Gray", "dark", "dark", "#191919 #161616 #232323 #1E1E1E #2D2D2D #EDEDED #A6A6A6 #919191 #606060 #E6B450 #4CC38A #E6B450 #F06A6A"),
  t("nord", "Nord", "dark", "dark", "#2E3440 #2A303B #3B4252 #343A47 #434C5E #ECEFF4 #C3CAD6 #A3ACBC #4C566A #88C0D0 #A3BE8C #EBCB8B #BF616A"),
  t("noctua", "Noctua", "dark", "dark", "#0E1626 #0B1220 #17223A #121C30 #1F2B45 #E6ECF7 #A9B5CE #8A97B3 #33405E #F2A65A #5FD3A3 #F2C14E #F07A7A"),
  t("vampire", "Vampire", "dark", "dark", "#17121A #130F16 #231B28 #1D1621 #2F2534 #F2EAF0 #C2B2BF #A2909F #4A3B50 #E0466A #6CCB97 #E8B04A #FF8F5A"),
  t("ink", "Ink", "dark", "dark", "#000000 #050506 #131316 #0C0C0E #1E1E23 #F4F4F6 #A7A7B0 #8E8E98 #4A4A53 #8EA8FF #4CC38A #E6B450 #F06A6A"),
];

// Accent presets: one shade for light themes, one for dark ones.
const ACCENTS = [
  { id: "", name: "Theme" },
  { id: "red", name: "Red", light: "#C81E2D", dark: "#F0646E" },
  { id: "amber", name: "Amber", light: "#B7791F", dark: "#E6B450" },
  { id: "rose", name: "Rose", light: "#C4335A", dark: "#F0708A" },
  { id: "blue", name: "Blue", light: "#2F62D0", dark: "#7AA7FF" },
  { id: "emerald", name: "Emerald", light: "#1E8A5A", dark: "#4CC38A" },
  { id: "grape", name: "Grape", light: "#7B4BD1", dark: "#B48CFF" },
  { id: "mono", name: "Mono", light: "#3A3A40", dark: "#D0D0D6" },
];

const DEFAULT = { theme: "system", accent: "", density: "compact" };
const systemDark = matchMedia("(prefers-color-scheme: dark)");
let current = DEFAULT;

/// The theme a setting stands for ("system" follows Windows).
const resolve = (id) =>
  THEMES.find((x) => x.id === id) || THEMES.find((x) => x.id === (systemDark.matches ? "dark" : "light"));

function apply(a) {
  current = { ...DEFAULT, ...(a || {}) };
  const th = resolve(current.theme);
  const root = document.documentElement;
  for (const [k, v] of Object.entries(th.c)) root.style.setProperty(`--${k}`, v);
  const acc = ACCENTS.find((x) => x.id === current.accent && x.id);
  if (acc) root.style.setProperty("--accent", acc[th.look]);
  for (const [k, v] of Object.entries(DEPTH[th.depth])) root.style.setProperty(`--${k}`, v);
  root.style.colorScheme = th.look;
  root.dataset.look = th.look;
  root.dataset.density = current.density;
  try { localStorage.setItem("appearance", JSON.stringify(current)); } catch { /* private mode */ }
  // The native title bar follows: dark, light, or Windows' own choice.
  const dark = current.theme === "system" ? null : th.look === "dark";
  if (dark !== sentDark) {
    sentDark = dark;
    window.__TAURI__?.core.invoke("set_window_theme", { dark }).catch(() => {});
  }
}
let sentDark;

systemDark.addEventListener("change", () => { if (current.theme === "system") apply(current); });
// Applied at once from the last choice, so the window never flashes another theme.
let saved = null;
try { saved = JSON.parse(localStorage.getItem("appearance") || "null"); } catch { /* ignore */ }
apply(saved);

window.Theme = { THEMES, ACCENTS, apply, resolve, current: () => current };
})();
