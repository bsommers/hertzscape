// W-03: lumagrid conformance kit (lumagrid/testing) on every Hertzscape ChartPlugin: 8/8 checks.
import { checkPluginConformance } from "lumagrid/testing";
import { describe, expect, it } from "vitest";
import { NEON_PLUGINS } from "./index";

describe("W-03 lumagrid conformance", () => {
  for (const plugin of NEON_PLUGINS) {
    it(`w03_${plugin.id}_passes_all_8_checks`, () => {
      const report = checkPluginConformance(plugin, { mode: "server" });
      const failed = report.checks.filter((c) => c.status !== "pass").map((c) => `${c.id}: ${c.detail}`);
      expect(failed).toEqual([]);
      expect(report.checks).toHaveLength(8);
      expect(report.ok).toBe(true);
    });
  }
});
