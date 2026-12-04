// `s`: composite every visible canvas at its on-screen position into one PNG and download it.
export function snapshotCanvas(root: HTMLElement, background: string): HTMLCanvasElement {
  const dpr = window.devicePixelRatio || 1;
  const box = root.getBoundingClientRect();
  const out = document.createElement("canvas");
  out.width = Math.round(box.width * dpr);
  out.height = Math.round(box.height * dpr);
  const ctx = out.getContext("2d")!;
  ctx.fillStyle = background;
  ctx.fillRect(0, 0, out.width, out.height);
  for (const c of Array.from(root.querySelectorAll("canvas"))) {
    const r = c.getBoundingClientRect();
    if (r.width === 0 || r.height === 0) continue;
    ctx.drawImage(c, (r.left - box.left) * dpr, (r.top - box.top) * dpr, r.width * dpr, r.height * dpr);
  }
  return out;
}

export function downloadSnapshot(root: HTMLElement, background: string): string {
  const url = snapshotCanvas(root, background).toDataURL("image/png");
  const a = document.createElement("a");
  a.href = url;
  a.download = `hertzscape-${new Date().toISOString().replace(/[:.]/g, "-")}.png`;
  a.click();
  return url;
}
