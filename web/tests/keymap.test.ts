import { describe, expect, it } from "vitest";
import { menuToKey } from "../src/app/electron";
import { keyToAction } from "../src/app/keymap";

describe("keyboard map (surfaces.md)", () => {
  // cap:open-source
  // cap:configure
  // cap:views
  // cap:multi-mesh
  // cap:transport
  // cap:export
  it("maps every documented key", () => {
    expect(keyToAction({ key: " " })).toEqual({ type: "pause" });
    for (let i = 1; i <= 7; i++) expect(keyToAction({ key: String(i) })).toEqual({ type: "view", index: i - 1 });
    expect(keyToAction({ key: "m" })).toEqual({ type: "addMesh" });
    expect(keyToAction({ key: "x" })).toEqual({ type: "removeMesh" });
    expect(keyToAction({ key: "[" })).toEqual({ type: "fft", dir: -1 });
    expect(keyToAction({ key: "]" })).toEqual({ type: "fft", dir: 1 });
    expect(keyToAction({ key: "w" })).toEqual({ type: "window" });
    expect(keyToAction({ key: "s" })).toEqual({ type: "snapshot" });
    expect(keyToAction({ key: "o" })).toEqual({ type: "open" });
    expect(keyToAction({ key: "ArrowLeft" })).toEqual({ type: "seek", dt: -5 });
    expect(keyToAction({ key: "ArrowRight" })).toEqual({ type: "seek", dt: 5 });
  });

  it("ignores modifiers, text fields and unknown keys", () => {
    expect(keyToAction({ key: "s", ctrlKey: true })).toBeNull();
    expect(keyToAction({ key: "s", metaKey: true })).toBeNull();
    expect(keyToAction({ key: "m", targetTag: "INPUT" })).toBeNull();
    expect(keyToAction({ key: "1", targetTag: "SELECT" })).toBeNull();
    expect(keyToAction({ key: "8" })).toBeNull();
    expect(keyToAction({ key: "q" })).toBeNull();
  });

  it("leaves space/enter to focused buttons but keeps other keys", () => {
    expect(keyToAction({ key: " ", targetTag: "BUTTON" })).toBeNull();
    expect(keyToAction({ key: "Enter", targetTag: "BUTTON" })).toBeNull();
    expect(keyToAction({ key: "3", targetTag: "BUTTON" })).toEqual({ type: "view", index: 2 });
  });

  it("Electron menu actions reuse the keyboard map", () => {
    expect(menuToKey("view-4")).toBe("4");
    expect(menuToKey("open")).toBe("o");
    expect(menuToKey("snapshot")).toBe("s");
    expect(menuToKey("add-mesh")).toBe("m");
    expect(menuToKey("open-server-url")).toBeNull();
    expect(menuToKey("view-9")).toBeNull();
  });
});

describe("zoom keys", () => {
  it("+ zooms in, - zooms out", () => {
    const zin = keyToAction({ key: "+" });
    const zout = keyToAction({ key: "-" });
    expect(zin?.type).toBe("zoom");
    expect(zout?.type).toBe("zoom");
    if (zin?.type === "zoom" && zout?.type === "zoom") expect(zin.factor).toBeLessThan(1), expect(zout.factor).toBeGreaterThan(1);
  });
});
