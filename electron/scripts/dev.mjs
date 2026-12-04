// `npm run dev`: run the Electron shell against the Vite dev server (web/, `npm run dev` there)
// while still spawning the hertzscape sidecar. Override the URL with HERTZSCAPE_WEB_URL.
import { start } from "./launch.mjs";

start({
  env: { ...process.env, HERTZSCAPE_WEB_URL: process.env.HERTZSCAPE_WEB_URL || "http://localhost:5173", HERTZSCAPE_DEVTOOLS: "1" },
});
