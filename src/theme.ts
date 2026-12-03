// Colour theme: "system" follows prefers-color-scheme, otherwise html[data-theme] forces one
// (see styles.css). Stored per device.

export type Theme = "system" | "light" | "dark";
const KEY = "goget.theme";

export function getTheme(): Theme {
  const t = localStorage.getItem(KEY);
  return t === "light" || t === "dark" ? t : "system";
}

export function applyTheme(t: Theme = getTheme()) {
  const root = document.documentElement;
  if (t === "system") delete root.dataset.theme;
  else root.dataset.theme = t;
}

export function setTheme(t: Theme) {
  localStorage.setItem(KEY, t);
  applyTheme(t);
}
