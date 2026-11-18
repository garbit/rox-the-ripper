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
        className="btn btn--sm btn--primary"
        disabled={busy}
        onClick={() => {
          go("rip");
          void backend.ripAgain();
        }}
      >
        <Icon name="disc" size={13} />
        {busy ? "Disc in the drive" : "Insert a disc"}
      </button>
      <a className="btn btn--sm" href={RELEASES}>
        <Icon name="download" size={13} />
        Download free
      </a>
    </div>
  );
}
