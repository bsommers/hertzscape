// R-03: every generated GLSL program compiles and links in WebGL2 in headless Chromium, and the
// running app logs no shader / GL errors.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { expect, test } from "@playwright/test";
import { isGlError, waitFrames } from "./helpers";

const GEN = join(dirname(fileURLToPath(import.meta.url)), "../src/gen");

interface Entry {
  module: string;
  entry: string;
  stage: "vert" | "frag";
  file: string;
}

function pairs(): { name: string; vs: string; fs: string }[] {
  const entries = (JSON.parse(readFileSync(join(GEN, "shaders.json"), "utf8")) as { entries: Entry[] }).entries;
  const out: { name: string; vs: string; fs: string }[] = [];
  for (const m of [...new Set(entries.map((e) => e.module))]) {
    const vss = entries.filter((e) => e.module === m && e.stage === "vert");
    const fss = entries.filter((e) => e.module === m && e.stage === "frag");
    for (const vs of vss) {
      for (const fs of fss) {
        if (vss.length > 1 && vs.entry.replace(/^vs_/, "") !== fs.entry.replace(/^fs_/, "")) continue;
        out.push({ name: `${m}.${vs.entry}+${fs.entry}`, vs: readFileSync(join(GEN, vs.file), "utf8"), fs: readFileSync(join(GEN, fs.file), "utf8") });
      }
    }
  }
  return out;
}

test("r03_every_generated_program_compiles_and_links", async ({ page }) => {
  const progs = pairs();
  expect(progs.length).toBe(11);
  await page.goto("about:blank");
  const results = await page.evaluate((progs) => {
    const gl = document.createElement("canvas").getContext("webgl2");
    if (!gl) return [{ name: "context", ok: false, log: "no WebGL2" }];
    return progs.map((p) => {
      const sh = (type: number, src: string) => {
        const s = gl.createShader(type)!;
        gl.shaderSource(s, src);
        gl.compileShader(s);
        return { s, ok: gl.getShaderParameter(s, gl.COMPILE_STATUS) as boolean, log: gl.getShaderInfoLog(s) ?? "" };
      };
      const v = sh(gl.VERTEX_SHADER, p.vs);
      const f = sh(gl.FRAGMENT_SHADER, p.fs);
      const prog = gl.createProgram()!;
      gl.attachShader(prog, v.s);
      gl.attachShader(prog, f.s);
      gl.linkProgram(prog);
      const linked = gl.getProgramParameter(prog, gl.LINK_STATUS) as boolean;
      return { name: p.name, ok: v.ok && f.ok && linked, log: `${v.log}${f.log}${gl.getProgramInfoLog(prog) ?? ""}` };
    });
  }, progs);
  expect(results.filter((r) => !r.ok)).toEqual([]);
});

test("r03_app_logs_no_shader_errors_in_any_view", async ({ page }) => {
  const errors: string[] = [];
  page.on("console", (m) => (m.type() === "error" || m.type() === "warning") && isGlError(m.text()) && errors.push(m.text()));
  page.on("pageerror", (e) => errors.push(e.message));
  await page.goto("/?deterministic=1&frames=120");
  await waitFrames(page, 20);
  for (const k of ["1", "2", "3", "4", "5", "6", "7", "m"]) {
    await page.keyboard.press(k);
    await page.waitForTimeout(400);
  }
  await expect(page.locator("canvas")).toHaveCount(6);
  expect(errors).toEqual([]);
});
