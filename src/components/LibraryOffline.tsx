import { useEffect, useState } from "react";
import { libraryAway, RECONNECT_FAILED } from "../lib/copy";
import { useApp } from "../lib/store";
import { Banner, PathText, useAction } from "./ui";

/**
 * The one notice for library folders whose drive or network share isn't
 * connected, wherever it is shown, with Reconnect. `paths` are the folders
 * out of reach; `onBack` runs when Reconnect brought at least one back, after
 * the checks Setup shows are run again. `waiting` says what that holds up.
 */
export function LibraryOffline({
  paths,
  onBack,
  waiting,
  busy = false,
}: {
  paths: string[];
  onBack?: () => void;
  waiting?: string | null;
  /** Something else is reading the library: Reconnect waits for it. */
  busy?: boolean;
}) {
  const { backend, state, refreshPreflight } = useApp();
  const reconnecting = useAction();
  const [stillAway, setStillAway] = useState(false);
  const key = paths.join("\n");
  // A different set of folders away is a fresh notice, not a failed reconnect.
  useEffect(() => setStillAway(false), [key]);
  if (paths.length === 0) return null;

  const reconnect = () =>
    void reconnecting.run(async () => {
      setStillAway(false);
      const back = await backend.reconnectLibraries();
      // Each folder on its own: the films may be on the share and the TV folder not.
      const reached = (path: string) =>
        (path === state.settings.movies_dir && back.movies) || (path === state.settings.shows_dir && back.shows);
      const away = paths.filter((path) => !reached(path));
      await refreshPreflight().catch(() => undefined);
      if (away.length < paths.length) onBack?.();
      if (away.length > 0) setStillAway(true);
    });

  return (
    <Banner
      tone="warn"
      action={
        <button type="button" className="btn btn--sm" disabled={reconnecting.busy || busy} onClick={reconnect}>
          {reconnecting.busy ? "Reconnecting…" : "Reconnect"}
        </button>
      }
    >
      {stillAway ? RECONNECT_FAILED : libraryAway(paths.length)}
      {waiting && <> {waiting}</>}
      {reconnecting.error && <> {reconnecting.error}</>}
      <ul className="banner__paths">
        {paths.map((p) => (
          <li key={p}>
            <PathText path={p} />
          </li>
        ))}
      </ul>
    </Banner>
  );
}
