// URL parameters: ?server=ws://h:p/ws &token= &source=<uri> &deterministic=1 &frames=240 &view=<id>
export interface UrlParams {
  server: string | null;
  token: string | null;
  source: string | null;
  deterministic: boolean;
  frames: number;
  view: string | null;
}

export function readParams(search: string): UrlParams {
  const q = new URLSearchParams(search);
  const frames = Number(q.get("frames") ?? "360");
  return {
    server: q.get("server"),
    token: q.get("token"),
    source: q.get("source"),
    deterministic: q.get("deterministic") === "1",
    frames: Number.isFinite(frames) ? Math.min(Math.max(Math.round(frames), 1), 3600) : 360,
    view: q.get("view"),
  };
}
