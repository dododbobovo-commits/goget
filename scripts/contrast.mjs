// WCAG 2.x contrast check for the GoGet colour tokens. Run: node scripts/contrast.mjs
import { readFileSync } from "node:fs";

const css = readFileSync(new URL("../src/styles.css", import.meta.url), "utf8");
const block = (re) => Object.fromEntries([...(css.match(re)?.[1] ?? "").matchAll(/--color-([\w-]+):\s*(#[0-9a-f]{6})/gi)].map((m) => [m[1], m[2]]));
const dark = block(/@theme\s*{([\s\S]*?)}/);
const light = { ...dark, ...block(/prefers-color-scheme:\s*light\)\s*{\s*:root\s*{([\s\S]*?)}/) };

const lum = (h) => {
  const c = [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255).map((v) => (v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4));
  return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
};
const ratio = (a, b) => {
  const [x, y] = [lum(a), lum(b)].sort((p, q) => q - p);
  return (x + 0.05) / (y + 0.05);
};

let failed = 0;
for (const [theme, t] of [["dark", dark], ["light", light]]) {
  for (const fg of ["ink", "dim", "mute", "accent-text", "ok", "warn", "bad"]) {
    for (const bg of ["bg", "panel", "raised"]) {
      const r = ratio(t[fg], t[bg]);
      const pass = r >= 4.5;
      if (!pass) failed++;
      console.log(`${pass ? "ok  " : "FAIL"} ${theme.padEnd(5)} ${fg.padEnd(11)} on ${bg.padEnd(6)} ${r.toFixed(2)}`);
    }
  }
  const btn = ratio("#ffffff", t["accent"]);
  if (btn < 4.5) failed++;
  console.log(`${btn >= 4.5 ? "ok  " : "FAIL"} ${theme.padEnd(5)} white on accent      ${btn.toFixed(2)}`);
}
process.exit(failed ? 1 : 0);
