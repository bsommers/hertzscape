import "@fontsource-variable/jetbrains-mono";
import "@fontsource-variable/orbitron";
import { createRoot } from "react-dom/client";
import { App } from "./app/App";
import "./app/styles.css";
import { registerAll } from "./plugins/index";

registerAll();
createRoot(document.getElementById("app")!).render(<App />);
