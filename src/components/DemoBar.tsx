import { useState } from "react";
import { useApp } from "../lib/store";
import { Icon } from "./Icon";

const RELEASES = "https://github.com/garbit/rox-the-ripper/releases/latest";

/** The strip across the top of the website's demo. It is not part of the app. */
export function DemoBar() {
  const { state, backend, go } = useApp();
  const busy = state.status.activity.kind === "working";
  return (
    <div className="demobar" role="region" aria-label="About this demo">
      <a className="btn btn--sm btn--quiet" href="../">
        ← Home
      </a>
      <p>
        <strong>Demo.</strong> Everything here is scripted, with example films: no drive is used
        and no file is touched. A disc takes half a minute, not half an hour.
      </p>
      <button
        type="button"
        className="btn btn--sm"
        disabled={busy}
        onClick={() => {
          go("rip");
          void backend.ripAgain();
        }}
      >
        <Icon name="disc" size={13} />
        {busy ? "Disc in the drive" : "Insert a disc"}
      </button>
      <a className="btn btn--sm btn--primary" href={RELEASES}>
        <Icon name="download" size={13} />
        Download free
      </a>
    </div>
  );
}

/** The download card in the demo's bottom-right corner. It is not part of the app. */
export function DemoDownload() {
  const [open, setOpen] = useState(true);
  if (!open) return null;
  return (
    <aside className="demo-download" aria-label="Download RoxTheRipper">
      <button type="button" className="demo-download__close" aria-label="Hide" onClick={() => setOpen(false)}>
        <Icon name="x" size={14} />
      </button>
      <p className="demo-download__title">Rip your own discs</p>
      <p className="demo-download__text">Free for macOS, Windows and Linux.</p>
      <a className="btn btn--primary demo-download__btn" href={RELEASES}>
        <Icon name="download" size={15} />
        Download RoxTheRipper
      </a>
    </aside>
  );
}
