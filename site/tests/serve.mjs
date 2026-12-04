// Minimal static server that mimics GitHub Pages: serves a directory under a sub-path
// (default /hertzscape/) and answers 404 for everything else (so /api/status is a 404, as on Pages).
// Usage: node site/tests/serve.mjs [root=docs] [port=0] [prefix=/hertzscape/]
import { createServer } from "node:http";
import { readFile, stat } from "node:fs/promises";
import { extname, join, normalize, resolve, sep } from "node:path";
import { pathToFileURL } from "node:url";

const MIME = {
  ".html": "text/html; charset=utf-8", ".js": "text/javascript; charset=utf-8", ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8", ".json": "application/json", ".svg": "image/svg+xml", ".png": "image/png",
  ".jpg": "image/jpeg", ".webp": "image/webp", ".wasm": "application/wasm", ".woff2": "font/woff2", ".woff": "font/woff",
  ".ttf": "font/ttf", ".md": "text/markdown; charset=utf-8", ".txt": "text/plain; charset=utf-8", ".d2": "text/plain; charset=utf-8",
};

/**
 * Start the server. `overrides` maps a URL path (under the prefix, e.g. "md-fixture.md") to a file
 * on disk, so tests can serve fixtures without copying them into docs/.
 */
export async function startServer({ root, port = 0, prefix = "/hertzscape/", overrides = {} }) {
  const base = resolve(root);
  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url ?? "/", "http://x");
      let path = decodeURIComponent(url.pathname);
      if (!path.startsWith(prefix)) return send(res, 404, "not found");
      path = path.slice(prefix.length);
      let file = overrides[path] ?? join(base, normalize(path));
      if (!overrides[path] && file !== base && !file.startsWith(base + sep)) return send(res, 403, "forbidden");
      let st = await stat(file).catch(() => null);
      if (st?.isDirectory()) {
        if (!url.pathname.endsWith("/")) { res.writeHead(301, { location: url.pathname + "/" + url.search }); return res.end(); }
        file = join(file, "index.html");
        st = await stat(file).catch(() => null);
      }
      if (!st?.isFile()) return send(res, 404, "not found");
      res.writeHead(200, { "content-type": MIME[extname(file).toLowerCase()] ?? "application/octet-stream" });
      res.end(await readFile(file));
    } catch (e) {
      send(res, 500, String(e));
    }
  });
  await new Promise((ok) => server.listen(port, "127.0.0.1", ok));
  const { port: actual } = server.address();
  return { server, url: `http://127.0.0.1:${actual}${prefix}`, close: () => new Promise((ok) => server.close(ok)) };
}

function send(res, code, msg) {
  res.writeHead(code, { "content-type": "text/plain" });
  res.end(msg);
}

if (import.meta.url === pathToFileURL(process.argv[1] ?? "").href) {
  const [root = "docs", port = "8000", prefix = "/hertzscape/"] = process.argv.slice(2);
  const s = await startServer({ root, port: Number(port), prefix });
  console.log(`serving ${root} at ${s.url}`);
}
