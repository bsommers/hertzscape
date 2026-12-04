// E-01: electron launches, sidecar starts, auto-attaches, quits sidecar on exit (no orphan process).
import { expect, test } from "@playwright/test";
import { FAKE_SIDECAR, launch, pidAlive, sidecarBinary, waitGone } from "./helpers";

test.beforeAll(() => {
  console.log(`[E-01] sidecar under test: ${sidecarBinary().kind} (${sidecarBinary().bin})`);
});

test("e01_launch_attach_quit_no_orphan", async () => {
  const { app, page, state } = await launch();
  try {
    expect(state.sidecarPid, "sidecar spawned").toBeGreaterThan(0);
    expect(pidAlive(state.sidecarPid!)).toBe(true);
    expect(state.port).toBeGreaterThan(1023);
    expect(state.port).not.toBe(7878);

    const health = await fetch(`http://127.0.0.1:${state.port}/healthz`);
    expect(health.status).toBe(200);

    // Window loaded from the sidecar, told where the WS is, with no token anywhere in the URL.
    const url = new URL(page.url());
    expect(url.origin).toBe(`http://127.0.0.1:${state.port}`);
    expect(url.searchParams.get("server")).toBe(`ws://127.0.0.1:${state.port}/ws`);
    const conn = await page.evaluate(() => (window as any).hertzscape.getConnection());
    expect(conn.wsUrl).toBe(`ws://127.0.0.1:${state.port}/ws`);
    expect(conn.token).toMatch(/^[0-9a-f]{64}$/);
    expect(page.url()).not.toContain(conn.token);
    expect(await page.title()).toBe("Hertzscape");

    // The REST API is token-gated; the token the bridge hands out works.
    expect((await fetch(`http://127.0.0.1:${state.port}/api/status`)).status).toBe(401);
    const ok = await fetch(`http://127.0.0.1:${state.port}/api/status`, {
      headers: { authorization: `Bearer ${conn.token}` },
    });
    expect(ok.status).toBe(200);
  } finally {
    await app.close();
  }
  expect(await waitGone(state.sidecarPid!), "sidecar exits with the app").toBe(true);
});

test("e01_sigterm_main_kills_sidecar", async () => {
  const { app, state } = await launch();
  const mainPid = app.process().pid!;
  const exited = new Promise<void>((r) => app.process().once("exit", () => r()));
  process.kill(mainPid, "SIGTERM");
  await exited;
  expect(await waitGone(state.sidecarPid!), "sidecar exits after SIGTERM to main").toBe(true);
});

test("e01_window_close_kills_sidecar", async () => {
  const { app, page, state } = await launch();
  const exited = new Promise<void>((r) => app.process().once("exit", () => r()));
  await page.close(); // closes the only window -> window-all-closed -> quit
  await exited;
  expect(await waitGone(state.sidecarPid!), "sidecar exits after last window closes").toBe(true);
});

test("e01_sidecar_failure_shows_error_window", async () => {
  const { app, page } = await launch({
    HERTZSCAPE_BIN: FAKE_SIDECAR,
    FAKE_SIDECAR_MODE: "fail-fast",
  });
  try {
    await expect(page.locator("#title")).toHaveText("The hertzscape server did not start");
    await expect(page.locator("#stderr")).toContainText("simulated startup failure");
  } finally {
    await app.close();
  }
});

test("e01_sidecar_health_timeout_shows_error_window", async () => {
  const { app, page } = await launch({
    HERTZSCAPE_BIN: FAKE_SIDECAR,
    FAKE_SIDECAR_MODE: "hang",
    HERTZSCAPE_HEALTH_TIMEOUT_MS: "1500",
  });
  try {
    await expect(page.locator("#detail")).toContainText("did not answer /healthz within 1.5 s");
    await expect(page.locator("#stderr")).toContainText("fake-sidecar listening");
  } finally {
    await app.close();
  }
});
