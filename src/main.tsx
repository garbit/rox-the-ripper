import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import { demo, inTauri } from "./lib/backend";
import "./styles/base.css";
import "./styles/app.css";

// The macOS window draws its buttons over the page, so the layout leaves room.
const mac = /Mac/i.test(navigator.userAgent);
document.documentElement.dataset.platform = mac ? "macos" : "other";
document.documentElement.dataset.shell = inTauri ? "app" : "browser";

// The website's demo is a desktop window on a web page: name the tab for it, and
// have a phone show the whole window, not a slice of it.
if (demo) {
  document.title = "RoxTheRipper demo";
  document.querySelector('meta[name="viewport"]')?.setAttribute("content", "width=1100");
}

// Development and the demo: `?theme=light` or `?theme=dark` overrides the system's choice.
if (import.meta.env.DEV || demo) {
  const theme = new URLSearchParams(window.location.search).get("theme");
  if (theme === "light") document.documentElement.dataset.theme = "light";
}

// A desktop app has no use for the browser's right-click menu, except in
// text boxes, where paste lives.
if (inTauri && !import.meta.env.DEV) {
  window.addEventListener("contextmenu", (event) => {
    const target = event.target as HTMLElement | null;
    if (!target?.closest("input, textarea")) event.preventDefault();
  });
}

// Errors in this window have nowhere to show themselves; send them to the app's log.
if (inTauri) {
  const report = (message: string) => {
    void import("@tauri-apps/api/core").then(({ invoke }) =>
      invoke("report_window_error", { message }).catch(() => undefined),
    );
  };
  window.addEventListener("error", (event) => {
    report(`${event.message} (${event.filename}:${event.lineno})`);
  });
  window.addEventListener("unhandledrejection", (event) => {
    report(`unhandled rejection: ${String(event.reason)}`);
  });
  document.addEventListener("securitypolicyviolation", (event) => {
    report(`blocked by the content policy (${event.violatedDirective}): ${event.blockedURI}`);
  });
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
