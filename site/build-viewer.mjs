// Bundles src/md-viewer.ts into docs/assets/js/md-viewer.js (+ lazily loaded chunks) and vendors the
// pinned stylesheets it needs (github-markdown-css, highlight.js theme, KaTeX + woff2 fonts), plus the
// site's two web fonts (Orbitron, JetBrains Mono).
// No runtime CDN: everything the Markdown viewer loads ships in docs/assets/.
import { build } from "esbuild";
import { cpSync, mkdirSync, readdirSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const docs = join(here, "..", "docs");
const jsDir = join(docs, "assets", "js");
const cssDir = join(docs, "assets", "css");
const nm = join(here, "node_modules");

// Clean previous viewer output only (app.js is hand-written and stays).
rmSync(join(jsDir, "chunks"), { recursive: true, force: true });
rmSync(join(jsDir, "md-viewer.js"), { force: true });
mkdirSync(jsDir, { recursive: true });

await build({
  entryPoints: { "md-viewer": join(here, "src", "md-viewer.ts") },
  bundle: true,
  format: "esm",
  splitting: true,
  minify: true,
  target: "es2022",
  outdir: jsDir,
  chunkNames: "chunks/[name]-[hash]",
  legalComments: "none",
  logLevel: "warning",
});

rmSync(join(cssDir, "fonts"), { recursive: true, force: true });
mkdirSync(join(cssDir, "fonts"), { recursive: true });
cpSync(join(nm, "katex", "dist", "katex.min.css"), join(cssDir, "katex.min.css"));
for (const f of readdirSync(join(nm, "katex", "dist", "fonts"))) {
  if (f.endsWith(".woff2")) cpSync(join(nm, "katex", "dist", "fonts", f), join(cssDir, "fonts", f)); // browsers use woff2
}
cpSync(join(nm, "highlight.js", "styles", "github-dark.min.css"), join(cssDir, "hljs.css"));
cpSync(join(nm, "github-markdown-css", "github-markdown-dark.css"), join(cssDir, "github-markdown-dark.css"));
// Site fonts (same faces as the app): latin subsets only.
mkdirSync(join(docs, "assets", "fonts"), { recursive: true });
cpSync(join(nm, "@fontsource-variable", "orbitron", "files", "orbitron-latin-wght-normal.woff2"), join(docs, "assets", "fonts", "orbitron.woff2"));
cpSync(join(nm, "@fontsource-variable", "jetbrains-mono", "files", "jetbrains-mono-latin-wght-normal.woff2"), join(docs, "assets", "fonts", "jetbrains-mono.woff2"));
console.log("md-viewer built into docs/assets/js, styles into docs/assets/css");
