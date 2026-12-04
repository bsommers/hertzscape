#!/usr/bin/env node
// Single source for the GitHub Pages site in docs/.
//
//   node scripts/build_pages.mjs          write docs/assets/data/site.json, mirror Markdown docs into
//                                         docs/md/, and sync docs/demo/ from web/dist/
//   node scripts/build_pages.mjs --check  exit 1 if any of those is stale (writes nothing)
//
// site.json is derived from the repository, never edited by hand:
//   version       Cargo.toml [workspace.package] version
//   capabilities  specs/001-neon-spectrum/contracts/surfaces.md (capability × surface matrix)
//   cli           apps/cli/src/main.rs `enum Cmd` (doc comment per subcommand)
//   keyboard      web/src/app/keymap.ts KEY_HELP
//   views         web/src/plugins/index.ts NEON_PLUGINS order + makeNeonPlugin labels/comments
//   sources       crates/sa-ingest/src/lib.rs URI table
//   docs          DOCS below (titles read from each file's first heading)
// It also stamps the counters and version into docs/index.html (static fallbacks for no-JS readers).
// Node only, no dependencies.
import { createHash } from "node:crypto";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const DOCS_DIR = join(ROOT, "docs");
const SITE_JSON = join(DOCS_DIR, "assets", "data", "site.json");
const MIRROR = join(DOCS_DIR, "md");
const DEMO = join(DOCS_DIR, "demo");
const WEB_DIST = join(ROOT, "web", "dist");
const REPO = "bsommers/hertzscape";
const PAGES_URL = "https://bsommers.github.io/hertzscape/";

/** Documents the hub renders (repo paths). docs/CHECKPOINT.md is internal and deliberately absent. */
const DOCS = [
  { path: "README.md", group: "Start", blurb: "Overview, parts list, quick start, keyboard and testing." },
  { path: "specs/001-neon-spectrum/spec.md", group: "Spec", blurb: "What Hertzscape is: inputs, the five surfaces, the neon look, success criteria." },
  { path: "specs/001-neon-spectrum/plan.md", group: "Spec", blurb: "Architecture, crate contracts, task waves and the full test matrix." },
  { path: "specs/001-neon-spectrum/contracts/surfaces.md", group: "Contracts", blurb: "Capability × surface matrix: every feature on every front door." },
  { path: "specs/001-neon-spectrum/contracts/wire-frame.md", group: "Contracts", blurb: "GLF1 binary spectrum frames over WebSocket." },
  { path: "docs/perf.md", group: "Results", blurb: "Measured frame times, web fps and the rtl_tcp soak run." },
  { path: "scripts/README.md", group: "Develop", blurb: "Build, verify and generator scripts." },
];

/** Hand-written usage examples for each CLI subcommand (the command list itself comes from main.rs). */
const CLI_EXAMPLES = {
  serve: "hertzscape serve --source 'gen:sine?f=1000'",
  analyze: "hertzscape analyze 'gen:multitone?f=1000&fs=48000' --json out.json --png out.png",
  sources: "hertzscape sources --json",
  record: "hertzscape record 'gen:sine?f=1000' --out tone.wav --seconds 2",
  pipeline: "hertzscape pipeline --emit d2 --source 'gen:sine?f=1000'",
  schema: "hertzscape schema > control.schema.json",
  doctor: "hertzscape doctor",
};

const read = (p) => readFileSync(join(ROOT, p), "utf8");
const fail = (msg) => {
  console.error(`build_pages: ${msg}`);
  process.exit(1);
};
const stripTicks = (s) => s.replace(/`/g, "").trim();

/* ---------- extractors ---------- */

function version() {
  const toml = read("Cargo.toml");
  const sec = /\[workspace\.package\]([\s\S]*?)(?:\n\[|$)/.exec(toml);
  const v = sec && /^\s*version\s*=\s*"([^"]+)"/m.exec(sec[1]);
  if (!v) fail("no [workspace.package] version in Cargo.toml");
  return v[1];
}

function crateCount() {
  const crates = readdirSync(join(ROOT, "crates")).filter((d) => existsSync(join(ROOT, "crates", d, "Cargo.toml")));
  const apps = readdirSync(join(ROOT, "apps")).filter((d) => existsSync(join(ROOT, "apps", d, "Cargo.toml")));
  return crates.length + apps.length;
}

function capabilities() {
  const rows = read("specs/001-neon-spectrum/contracts/surfaces.md")
    .split("\n")
    .filter((l) => l.startsWith("|"))
    .map((l) => l.slice(1, l.trimEnd().length - 1).split("|").map((c) => c.trim()));
  if (rows.length < 3) fail("surfaces.md: no matrix");
  const [head, , ...body] = rows;
  const surfaces = head.slice(1);
  const caps = body.map((cells) => {
    const name = cells[0];
    const id = name
      .toLowerCase()
      .replace(/\(.*?\)/g, "")
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-|-$/g, "");
    const on = {};
    surfaces.forEach((s, i) => {
      const v = (cells[i + 1] ?? "").trim();
      // "—" = not offered; "n/a…" = not applicable. Everything else (✓ or a mechanism) is offered.
      if (v && v !== "—" && !/^n\/a\b/i.test(v)) on[s] = v === "✓" ? "yes" : stripTicks(v);
    });
    return { id, name: name.replace(/\s*\(T\d+\)/, ""), surfaces: on };
  });
  return { surfaces, caps };
}

function cliCommands() {
  const src = read("apps/cli/src/main.rs");
  const m = /enum Cmd \{([\s\S]*?)\n\}/.exec(src);
  if (!m) fail("apps/cli/src/main.rs: no `enum Cmd`");
  const out = [];
  let doc = [];
  for (const line of m[1].split("\n")) {
    const t = line.trim();
    if (t.startsWith("///")) doc.push(t.replace(/^\/\/\/\s?/, ""));
    else {
      const v = /^([A-Z][A-Za-z0-9]*)\s*[({,]/.exec(t);
      if (v && /^ {4}[A-Z]/.test(line)) {
        const name = v[1].toLowerCase();
        out.push({ name, summary: doc.join(" "), example: CLI_EXAMPLES[name] ?? `hertzscape ${name} --help` });
        doc = [];
      } else if (t.startsWith("#[")) continue;
      else if (!t) doc = [];
    }
  }
  if (!out.length) fail("no CLI subcommands parsed");
  return out;
}

function keyboard() {
  const src = read("web/src/app/keymap.ts");
  const block = /KEY_HELP[^=]*=\s*\[([\s\S]*?)\n\];/.exec(src);
  if (!block) fail("keymap.ts: no KEY_HELP");
  const keys = [...block[1].matchAll(/\["([^"]+)",\s*"([^"]+)"\]/g)].map(([, key, action]) => ({ key, action, surfaces: "web, Electron" }));
  // Native-only bindings from the surfaces matrix (Keyboard column notes "(native)").
  keys.push({ key: "z / Z", action: "zoom FFT band in / out", surfaces: "Iced, GPUI" });
  return keys;
}

function views() {
  const index = read("web/src/plugins/index.ts");
  const order = /NEON_PLUGINS\s*=\s*\[([^\]]+)\]/.exec(index);
  if (!order) fail("plugins/index.ts: no NEON_PLUGINS");
  return order[1]
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean)
    .map((sym, i) => {
      const file = new RegExp(`import \\{ ${sym} \\} from "\\./([^"]+)"`).exec(index)?.[1];
      if (!file) fail(`plugins/index.ts: no import for ${sym}`);
      const src = read(`web/src/plugins/${file}.tsx`);
      const mk = /makeNeonPlugin\("([^"]+)",\s*"([^"]+)",\s*\(d\)\s*=>\s*`([^$`]*)/.exec(src);
      if (!mk) fail(`${file}.tsx: no makeNeonPlugin`);
      const comment = [];
      for (const line of src.split("\n")) {
        if (!line.startsWith("//")) break;
        comment.push(line.replace(/^\/\/\s?/, ""));
      }
      // First sentence of the file's header comment, minus shader identifiers (words with "_").
      let detail = comment
        .join(" ")
        .replace(/\s*\([^)]*[_.][^)]*\)/g, "")
        .replace(/\s+\S*_\S*/g, "")
        .split(/(?<=\.)\s|;/)[0]
        .trim();
      if (detail.length > 160 && detail.includes(": ")) detail = detail.split(": ")[0];
      detail = detail.replace(/[.,]?$/, ".");
      return { id: mk[1], name: mk[2], key: String(i + 1), summary: mk[3].replace(/,\s*$/, ""), detail };
    });
}

function sources() {
  const src = read("crates/sa-ingest/src/lib.rs");
  const block = /```text\n([\s\S]*?)\n\/\/! ```/.exec(src);
  if (!block) fail("sa-ingest lib.rs: no URI table");
  return block[1]
    .split("\n")
    .map((l) => l.replace(/^\/\/!\s?/, "").trim())
    .filter(Boolean)
    .map((line) => {
      const feat = /\(feature `([^`]+)`\)/.exec(line)?.[1] ?? null;
      const uri = line.replace(/\s*\(feature `[^`]+`\)/, "").trim();
      return { scheme: uri.split(":")[0], uri, feature: feat };
    });
}

function rustTestCount() {
  let n = 0;
  const walk = (dir) => {
    for (const e of readdirSync(dir, { withFileTypes: true })) {
      if (e.name === "target" || e.name === "node_modules" || e.name.startsWith(".")) continue;
      const p = join(dir, e.name);
      if (e.isDirectory()) walk(p);
      else if (e.name.endsWith(".rs")) n += (readFileSync(p, "utf8").match(/#\[(?:tokio::)?test\b/g) ?? []).length;
    }
  };
  for (const d of ["crates", "apps", "tests"]) if (existsSync(join(ROOT, d))) walk(join(ROOT, d));
  return n;
}

function docsList() {
  return DOCS.map((d) => {
    if (!existsSync(join(ROOT, d.path))) fail(`doc listed in DOCS is missing: ${d.path}`);
    const h = /^#\s+(.+)$/m.exec(read(d.path))?.[1]?.trim() ?? d.path;
    const title = h.replace(/`/g, "").replace(/\s*\(.*$/, "").split(/\.\s/)[0].trim();
    return { path: d.path, title, group: d.group, blurb: d.blurb, mirrored: !d.path.startsWith("docs/") };
  });
}

/* ---------- outputs ---------- */

function siteJson() {
  const { surfaces, caps } = capabilities();
  const cli = cliCommands();
  const keys = keyboard();
  const v = views();
  const src = sources();
  const docs = docsList();
  const data = {
    $comment: "Generated by scripts/build_pages.mjs. Do not edit.",
    name: "Hertzscape",
    version: version(),
    repo: REPO,
    pagesUrl: PAGES_URL,
    counts: {
      capabilities: caps.length,
      surfaces: surfaces.length,
      views: v.length,
      sources: src.length,
      cli: cli.length,
      shortcuts: keys.length,
      crates: crateCount(),
      rustTests: rustTestCount(),
    },
    surfaces,
    capabilities: caps,
    cli,
    keyboard: keys,
    views: v,
    sources: src,
    docs,
  };
  return JSON.stringify(data, null, 2) + "\n";
}

/** Relative path → sha256 for every file under dir (sorted). */
function tree(dir) {
  const out = {};
  if (!existsSync(dir)) return out;
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true }).sort((a, b) => a.name.localeCompare(b.name))) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p);
      else out[relative(dir, p)] = createHash("sha256").update(readFileSync(p)).digest("hex");
    }
  };
  walk(dir);
  return out;
}

function diffTrees(want, have) {
  const problems = [];
  for (const k of Object.keys(want)) if (have[k] !== want[k]) problems.push(have[k] ? `changed: ${k}` : `missing: ${k}`);
  for (const k of Object.keys(have)) if (!(k in want)) problems.push(`extra: ${k}`);
  return problems;
}

/** Expected docs/md mirror: repo-relative path → bytes. */
function mirrorWant() {
  const want = {};
  for (const d of DOCS) if (!d.path.startsWith("docs/")) want[d.path] = readFileSync(join(ROOT, d.path));
  return want;
}

const check = process.argv.includes("--check");
const problems = [];

// 1. site.json
const json = siteJson();
if (check) {
  if (!existsSync(SITE_JSON) || readFileSync(SITE_JSON, "utf8") !== json) problems.push("docs/assets/data/site.json is stale");
} else {
  mkdirSync(dirname(SITE_JSON), { recursive: true });
  writeFileSync(SITE_JSON, json);
}

// 1b. Static fallbacks in docs/index.html (counters, version) so the page reads right without JS.
const INDEX = join(DOCS_DIR, "index.html");
if (existsSync(INDEX)) {
  const site = JSON.parse(json);
  const html = readFileSync(INDEX, "utf8");
  const stamped = html
    .replace(/(<b data-count="(\w+)">)[^<]*(<\/b>)/g, (m, open, key, close) => (key in site.counts ? `${open}${site.counts[key]}${close}` : m))
    .replace(/(data-bind="version">)[^<]*(<)/g, `$1${site.version}$2`)
    .replace(/(data-bind="version-v">)[^<]*(<)/g, `$1v${site.version}$2`);
  if (check) {
    if (stamped !== html) problems.push("docs/index.html counters/version are stale");
  } else if (stamped !== html) writeFileSync(INDEX, stamped);
} else problems.push("docs/index.html missing");

// 2. Markdown mirror (documents outside docs/ that the viewer renders)
const want = mirrorWant();
const wantHash = Object.fromEntries(Object.entries(want).map(([k, b]) => [k, createHash("sha256").update(b).digest("hex")]));
if (check) {
  problems.push(...diffTrees(wantHash, tree(MIRROR)).map((p) => `docs/md ${p}`));
} else {
  rmSync(MIRROR, { recursive: true, force: true });
  for (const [p, bytes] of Object.entries(want)) {
    mkdirSync(dirname(join(MIRROR, p)), { recursive: true });
    writeFileSync(join(MIRROR, p), bytes);
  }
}

// 3. Live demo (web/dist is a build output; without it only check that docs/demo is complete)
if (existsSync(join(WEB_DIST, "index.html"))) {
  if (check) problems.push(...diffTrees(tree(WEB_DIST), tree(DEMO)).map((p) => `docs/demo ${p} (rebuild web/ and rerun)`));
  else {
    rmSync(DEMO, { recursive: true, force: true });
    cpSync(WEB_DIST, DEMO, { recursive: true });
  }
} else if (!check) {
  fail("web/dist/index.html missing: run `cd web && npm run build` first");
} else {
  console.warn("build_pages: web/dist not built; checking docs/demo for completeness only");
  if (!existsSync(join(DEMO, "index.html"))) problems.push("docs/demo/index.html missing");
  else {
    const html = readFileSync(join(DEMO, "index.html"), "utf8");
    for (const [, ref] of html.matchAll(/(?:src|href)="\.\/([^"]+)"/g))
      if (!existsSync(join(DEMO, ref)) || !statSync(join(DEMO, ref)).isFile()) problems.push(`docs/demo missing ${ref}`);
  }
}

if (problems.length) {
  console.error("build_pages --check: Pages site is stale. Run `node scripts/build_pages.mjs`.\n  " + problems.join("\n  "));
  process.exit(1);
}
console.log(check ? "build_pages --check: up to date" : `build_pages: wrote site.json, docs/md (${Object.keys(want).length} docs), docs/demo`);
