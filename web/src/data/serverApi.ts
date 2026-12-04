// REST calls the viewer makes to an attached `hertzscape serve` (same host as the WebSocket).
// Every call sends `Authorization: Bearer <token>` when a token is known (sa-server `require_token`).
import type { RecordAction, RecordingInfo } from "../proto/control";

export interface ServerConn {
  /** The control/frames WebSocket URL, e.g. ws://127.0.0.1:7878/ws. */
  wsUrl: string;
  token: string | null;
}

type FetchFn = (input: string, init?: RequestInit) => Promise<Response>;

/** http(s) origin of the server behind a ws(s) URL. */
export function httpBase(wsUrl: string): string {
  const u = new URL(wsUrl);
  return `${u.protocol === "wss:" ? "https:" : "http:"}//${u.host}`;
}

function headers(conn: ServerConn, json = false): Record<string, string> {
  const h: Record<string, string> = {};
  if (conn.token) h.authorization = `Bearer ${conn.token}`;
  if (json) h["content-type"] = "application/json";
  return h;
}

async function errorBody(r: Response): Promise<{ code: string; message: string }> {
  const body = (await r.json().catch(() => null)) as { code?: unknown; message?: unknown } | null;
  return { code: typeof body?.code === "string" ? body.code : "", message: typeof body?.message === "string" ? body.message : `HTTP ${r.status}` };
}

/** `GET /api/pipeline.d2` (text/plain). */
export async function fetchPipelineD2(conn: ServerConn, fetchImpl: FetchFn = fetch): Promise<string> {
  const r = await fetchImpl(`${httpBase(conn.wsUrl)}/api/pipeline.d2`, { headers: headers(conn), signal: AbortSignal.timeout(10_000) });
  if (!r.ok) throw new Error(`pipeline.d2: ${(await errorBody(r)).message}`);
  return r.text();
}

export type RecordResult =
  /** The server has no record route (older server: 404 without a JSON error, 405, 501). */
  | { supported: false }
  /** 403: recording disabled (no --record-dir, or unauthenticated LAN bind). */
  | { supported: true; ok: false; disabled: true; message: string }
  | { supported: true; ok: false; disabled: false; code: string; message: string }
  | { supported: true; ok: true; recording: RecordingInfo };

/** The viewer's text for a server refusal; 403 / `forbidden` means recording is switched off server-side. */
export const RECORD_DISABLED = "server recording disabled";

/**
 * `POST /api/record` `{stream_id, action}` → `{"op":"recording","recording":{…}}` (one stream per call).
 * The viewer prefers the control-channel `record` op (same body, already authenticated); this REST form
 * is for callers without a socket.
 */
export async function serverRecord(conn: ServerConn, action: RecordAction, streamId: number, fetchImpl: FetchFn = fetch): Promise<RecordResult> {
  let r: Response;
  try {
    r = await fetchImpl(`${httpBase(conn.wsUrl)}/api/record`, {
      method: "POST",
      headers: headers(conn, true),
      body: JSON.stringify({ stream_id: streamId, action }),
      signal: AbortSignal.timeout(10_000),
    });
  } catch {
    return { supported: false };
  }
  const json = (r.headers.get("content-type") ?? "").includes("json");
  if (r.status === 405 || r.status === 501 || !json) return { supported: false };
  if (!r.ok) {
    const e = await errorBody(r);
    if (r.status === 403) return { supported: true, ok: false, disabled: true, message: e.message };
    return { supported: true, ok: false, disabled: false, code: e.code, message: e.message };
  }
  const body = (await r.json().catch(() => null)) as { recording?: RecordingInfo } | null;
  if (!body?.recording || typeof body.recording.file !== "string") return { supported: false };
  return { supported: true, ok: true, recording: body.recording };
}
