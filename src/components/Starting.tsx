// What the window shows before the app is ready: a start-up screen while it
// starts, and a way out if starting fails.

import { useEffect, useState } from "react";
import { closeWindow } from "../lib/backend";

/** After this long, the start-up screen says it is taking longer than usual. */
const SLOW_MS = 15_000;

/** While the app starts. Fades in, so a quick start doesn't flash it. */
export function Starting() {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setSlow(true), SLOW_MS);
    return () => clearTimeout(timer);
  }, []);
  return (
    <main className="boot" data-tauri-drag-region>
      <div className="boot__card boot__card--starting" role="status">
        <span className="brand__mark brand__mark--lg boot__mark" aria-hidden="true" />
        <h1>Starting RoxTheRipper</h1>
        <p className="muted">
          {slow
            ? "This is taking longer than usual. If nothing happens, quit and open RoxTheRipper again."
            : "Getting your drives, rips and settings ready."}
        </p>
        {slow && (
          <div className="boot__actions">
            <button type="button" className="btn" onClick={() => void closeWindow()}>
              Quit
            </button>
          </div>
        )}
      </div>
    </main>
  );
}

/** Starting failed: what went wrong, and Retry or Quit. */
export function StartFailed({ message, onRetry }: { message: string; onRetry: () => void }) {
  return (
    <main className="boot" data-tauri-drag-region>
      <div className="boot__card" role="alert">
        <h1>RoxTheRipper couldn't start</h1>
        <p className="boot__error">{message}</p>
        <p className="muted">Try again. If it keeps happening, quit and open RoxTheRipper again.</p>
        <div className="boot__actions">
          <button type="button" className="btn" onClick={() => void closeWindow()}>
            Quit
          </button>
          <button type="button" className="btn btn--primary" onClick={onRetry}>
            Try again
          </button>
        </div>
      </div>
    </main>
  );
}
