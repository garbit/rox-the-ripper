import { useApp } from "../lib/store";

/** The strip across the top of the website's demo. It is not part of the app. */
export function DemoBar() {
  const { state, backend, go } = useApp();
  const busy = state.status.activity.kind === "working";
  return (
    <div className="demobar" role="note">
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
        {busy ? "Disc in the drive" : "Put in a disc"}
      </button>
      <a className="btn btn--sm" href="../">
        About RoxTheRipper
      </a>
    </div>
  );
}
