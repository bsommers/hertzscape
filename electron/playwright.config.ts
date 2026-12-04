import { defineConfig } from "@playwright/test";

// Electron tests share one display and the app holds a single-instance lock: run serially.
export default defineConfig({
  testDir: "tests",
  testMatch: /.*\.spec\.ts/,
  workers: 1,
  fullyParallel: false,
  timeout: 60_000,
  reporter: [["list"]],
});
