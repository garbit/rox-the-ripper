// Nothing else in the app appears until the legal notice has been read to the
// end and accepted. It is asked again only when an update changes its wording.

import { useEffect, useRef, useState, type ReactNode } from "react";
import { errorText, loadBackend, type Backend, type LegalStatus } from "../lib/backend";

type Gate =
  | { phase: "checking" }
  | { phase: "asking"; backend: Backend; status: LegalStatus }
  | { phase: "accepted" }
  | { phase: "failed"; message: string };

export function LegalGate({ children }: { children: ReactNode }) {
  const [gate, setGate] = useState<Gate>({ phase: "checking" });

  useEffect(() => {
    let live = true;
    (async () => {
      const backend = await loadBackend();
      const status = await backend.legalStatus();
      if (!live) return;
      setGate(status.accepted ? { phase: "accepted" } : { phase: "asking", backend, status });
    })().catch((error) => {
      // Fail closed: without knowing, the app does not start.
      if (live) setGate({ phase: "failed", message: errorText(error) });
    });
    return () => {
      live = false;
    };
  }, []);

  switch (gate.phase) {
    case "checking":
      return <div className="legal" data-tauri-drag-region />;
    case "failed":
      return (
        <div className="legal" data-tauri-drag-region>
          <div className="legal__card">
            <h1>RoxTheRipper could not start</h1>
            <p className="legal__error">{gate.message}</p>
          </div>
        </div>
      );
    case "asking":
      return (
        <Ask
          backend={gate.backend}
          status={gate.status}
          onAccepted={() => setGate({ phase: "accepted" })}
        />
      );
    case "accepted":
      return <>{children}</>;
  }
}

function Ask({
  backend,
  status,
  onAccepted,
}: {
  backend: Backend;
  status: LegalStatus;
  onAccepted: () => void;
}) {
  const textRef = useRef<HTMLDivElement>(null);
  const [readToEnd, setReadToEnd] = useState(false);
  const [ticked, setTicked] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const checkScrolled = () => {
    const el = textRef.current;
    if (el && el.scrollTop + el.clientHeight >= el.scrollHeight - 12) setReadToEnd(true);
  };

  // A window tall enough to show it all has nothing to scroll.
  useEffect(() => {
    checkScrolled();
    window.addEventListener("resize", checkScrolled);
    return () => window.removeEventListener("resize", checkScrolled);
  }, []);

  const accept = async () => {
    setBusy(true);
    setError(null);
    try {
      await backend.acceptLegal();
      onAccepted();
    } catch (e) {
      setError(`Your acceptance could not be saved: ${errorText(e)}`);
      setBusy(false);
    }
  };

  return (
    <div className="legal" data-tauri-drag-region>
      <div className="legal__card" role="dialog" aria-labelledby="legal-title" aria-modal="true">
        <header className="legal__head">
          <span className="brand__mark" aria-hidden="true" />
          <div>
            <h1 id="legal-title">Before you use RoxTheRipper</h1>
            <p className="muted">
              {status.notice_changed
                ? "This notice has changed since you accepted it. Please read it to the end."
                : `Version ${status.version}. Please read this notice to the end.`}{" "}
              You will be asked again only if its wording changes.
            </p>
          </div>
        </header>

        <div
          className="legal__text"
          ref={textRef}
          onScroll={checkScrolled}
          tabIndex={0}
          aria-label="Legal notice"
        >
          <Notice text={status.notice} />
        </div>

        <label className={`legal__check${readToEnd ? "" : " legal__check--locked"}`}>
          <input
            type="checkbox"
            checked={ticked}
            disabled={!readToEnd || busy}
            onChange={(event) => setTicked(event.target.checked)}
          />
          <span>
            I have read the legal notice and accept it. I will only copy discs I own, where the law where I
            live allows it, and I am responsible for how I use this software.
          </span>
        </label>
        {!readToEnd && <p className="legal__hint">Scroll to the end of the notice to continue.</p>}
        {error && <p className="legal__error">{error}</p>}

        <footer className="legal__actions">
          <button type="button" className="btn btn--quiet" disabled={busy} onClick={() => void backend.declineLegal()}>
            Decline and quit
          </button>
          <button
            type="button"
            className="btn btn--primary"
            disabled={!ticked || !readToEnd || busy}
            onClick={() => void accept()}
          >
            Accept and continue
          </button>
        </footer>
      </div>
    </div>
  );
}

/**
 * LEGAL.md is written as plain text: headings underlined with === or ---,
 * paragraphs separated by blank lines, and lists of "- " items.
 */
export function Notice({ text }: { text: string }) {
  const blocks = text.trim().split(/\n\s*\n/);
  return (
    <>
      {blocks.map((block, i) => {
        const [first = "", second = ""] = block.split("\n");
        const lines = block.split("\n");
        if (lines.length === 2 && /^=+$/.test(second)) return <h2 key={i}>{first}</h2>;
        if (lines.length === 2 && /^-+$/.test(second)) return <h3 key={i}>{first}</h3>;
        if (first.startsWith("- ")) {
          const items: string[] = [];
          for (const line of lines) {
            if (line.startsWith("- ")) items.push(line.slice(2));
            else if (items.length > 0) items[items.length - 1] += ` ${line.trim()}`;
          }
          return (
            <ul key={i}>
              {items.map((item, j) => (
                <li key={j}>{item}</li>
              ))}
            </ul>
          );
        }
        return <p key={i}>{lines.map((line) => line.trim()).join(" ")}</p>;
      })}
    </>
  );
}
