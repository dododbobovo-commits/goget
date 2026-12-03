// Collect signed release files from CI artifacts into one flat folder and write latest.json
// for the updater (desktop: tauri-plugin-updater, Android: src-tauri/src/update.rs).
//
//   node scripts/make-latest-json.mjs <artifacts-dir> <out-dir> <tag> <owner/repo>
//
// Every update file must have a .sig next to it (made with the key from tauri.conf.json);
// installers without one are still published, but not offered as an update.
import { readdirSync, readFileSync, statSync, mkdirSync, copyFileSync, writeFileSync } from "node:fs";
import { join, basename } from "node:path";

const [src, out, tag, repo] = process.argv.slice(2);
if (!src || !out || !tag || !repo) {
  console.error("usage: make-latest-json.mjs <artifacts-dir> <out-dir> <tag> <owner/repo>");
  process.exit(2);
}
const version = tag.replace(/^v/, "");

const walk = (d) =>
  readdirSync(d).flatMap((n) => {
    const p = join(d, n);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

// Update file → platform key(s) in latest.json.
const KINDS = [
  [/-setup\.exe$/i, ["windows-x86_64", "windows-x86_64-nsis"]],
  [/\.AppImage$/, ["linux-x86_64", "linux-x86_64-appimage"]],
  [/\.app\.tar\.gz$/, ["darwin-aarch64", "darwin-aarch64-app"]],
  [/\.apk$/i, ["android-aarch64"]],
];
const PUBLISH = /\.(exe|msi|deb|AppImage|dmg|tar\.gz|apk|sig)$/i;

mkdirSync(out, { recursive: true });
const files = walk(src);
const platforms = {};
for (const f of files) {
  if (!PUBLISH.test(f)) continue;
  // GitHub turns spaces into dots in asset names; keep URLs and names in step.
  const name = basename(f).replace(/ /g, ".");
  copyFileSync(f, join(out, name));
  const kind = KINDS.find(([re]) => re.test(name));
  if (!kind) continue;
  const sig = files.find((s) => basename(s).replace(/ /g, ".") === `${name}.sig`);
  if (!sig) {
    console.warn(`no signature for ${name}: not offered as an update`);
    continue;
  }
  const url = `https://github.com/${repo}/releases/download/${tag}/${encodeURIComponent(name)}`;
  for (const key of kind[1]) platforms[key] = { signature: readFileSync(sig, "utf8").trim(), url };
}

// Notes: this version's section of CHANGELOG.md, if there is one.
let notes = "";
try {
  const log = readFileSync("CHANGELOG.md", "utf8");
  const start = log.indexOf(`## [${version}]`);
  if (start >= 0) {
    const body = log.slice(log.indexOf("\n", start) + 1);
    const end = body.search(/^## /m);
    notes = (end >= 0 ? body.slice(0, end) : body).trim();
  }
} catch {}
if (notes.length > 4000) notes = notes.slice(0, 4000) + "\n…";

if (!Object.keys(platforms).length) {
  console.error("no signed update files found — is TAURI_SIGNING_PRIVATE_KEY set in CI secrets?");
  process.exit(1);
}
const latest = { version, notes, pub_date: new Date().toISOString(), platforms };
writeFileSync(join(out, "latest.json"), JSON.stringify(latest, null, 2) + "\n");
console.log(`latest.json: ${version} for ${Object.keys(platforms).join(", ")}`);
