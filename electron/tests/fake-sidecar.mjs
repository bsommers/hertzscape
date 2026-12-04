#!/usr/bin/env node
// Minimal stand-in for `hertzscape serve` used by the Electron tests when the real binary is not
// selected: GET /healthz, token-gated /api/*, static files from --web-dir.
// FAKE_SIDECAR_MODE=fail-fast exits 1 with a stderr message; =hang never becomes healthy.
import { createServer } from "node:http";
import { readFile } from "node:fs/promises";
import path from "node:path";

const argv = process.argv.slice(2);
const opt = (name) => {
  const i = argv.indexOf(name);
  return i >= 0 ? argv[i + 1] : undefined;
};
if (argv[0] !== "serve") {
  process.stderr.write("fake-sidecar: only `serve` is supported\n");
  process.exit(2);
}
const mode = process.env.FAKE_SIDECAR_MODE ?? "ok";
if (mode === "fail-fast") {
  process.stderr.write("fake-sidecar: simulated startup failure (address in use?)\n");
  process.exit(1);
}
const bind = opt("--bind") ?? "127.0.0.1";
const port = Number(opt("--port") ?? 7878);
const token = opt("--token") ?? process.env.HERTZSCAPE_TOKEN ?? null;
const webDir = opt("--web-dir");
const types = { ".html": "text/html; charset=utf-8", ".js": "text/javascript", ".css": "text/css", ".wasm": "application/wasm" };

const server = createServer(async (req, res) => {
  const url = new URL(req.url ?? "/", "http://x");
  if (url.pathname === "/healthz") {
    if (mode === "hang") { res.writeHead(503); res.end(); return; }
    res.writeHead(200, { "content-type": "text/plain" });
    res.end("ok\n");
    return;
  }
  if (url.pathname.startsWith("/api/")) {
    if (token && req.headers.authorization !== `Bearer ${token}`) {
      res.writeHead(401, { "content-type": "application/json" });
      res.end(JSON.stringify({ op: "error", code: "unauthorized", message: "missing or wrong token" }));
      return;
    }
    res.writeHead(200, { "content-type": "application/json" });
    if (url.pathname === "/api/open") res.end(JSON.stringify({ op: "opened", source: {}, stream_ids: [0] }));
    else res.end(JSON.stringify({ op: "status", state: "running" }));
    return;
  }
  if (!webDir) { res.writeHead(404); res.end(); return; }
  const rel = url.pathname === "/" ? "index.html" : decodeURIComponent(url.pathname).replace(/^\/+/, "");
  const file = path.resolve(webDir, rel);
  if (!file.startsWith(path.resolve(webDir) + path.sep)) { res.writeHead(403); res.end(); return; }
  try {
    const body = await readFile(file);
    res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream" });
    res.end(body);
  } catch {
    res.writeHead(404);
    res.end();
  }
});
server.listen(port, bind, () => process.stderr.write(`fake-sidecar listening on ${bind}:${port}\n`));
for (const s of ["SIGTERM", "SIGINT"]) process.on(s, () => server.close(() => process.exit(0)));
