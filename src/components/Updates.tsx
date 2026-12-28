import { useState } from "react";
import { percent } from "../lib/format";
import { useApp } from "../lib/store";
import type { UpdateStatus } from "../lib/types";
import { Icon } from "./Icon";
import { ProgressBar } from "./ui";

/** The update in a few words, for the strip in the sidebar; nothing when there is none. */
export function updateLine(update: UpdateStatus): string | null {
  switch (update.state) {
    case "available":
      return `Version ${update.version} is out`;
    case "downloading":
      return `Downloading version ${update.version}`;
    case "waiting":
      return `Version ${update.version} waiting to install`;
    case "installing":
      return `Installing version ${update.version}`;
    case "failed":
      return update.version ? `Version ${update.version} is out` : null;
    case "idle":
    case "checking":
      return null;
  }
}

/** What an update is waiting for, as the subject of "… finished". */
function waitingFor(update: UpdateStatus & { state: "waiting" }): string {
  if (update.disc && update.organising) {
    return "the disc being ripped or filed, and the folder being organised, are";
  }
  if (update.organising) return "the folder being organised is";
  return "the disc being ripped or filed is";
}

function fraction(update: UpdateStatus & { state: "downloading" }): number | null {
  return update.total ? Math.min(1, update.downloaded / update.total) : null;
}

/** When the app last looked, in words: "today at 14:05", or a date. */
function when(seconds: number): string {
  const date = new Date(seconds * 1000);
  const time = date.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (date.toDateString() === new Date().toDateString()) return `today at ${time}`;
  return date.toLocaleDateString(undefined, { day: "numeric", month: "long" });
}

/** The About page's account of updates: what is out, and the way to it. */
export function UpdatePanel() {
  const { backend, update, state } = useApp();
  const looking = state.settings.check_for_updates ?? true;
  // Pressed "Check for updates", so "you have the latest" can be said.
  const [asked, setAsked] = useState(false);

  const check = () => {
    setAsked(true);
    void backend.checkForUpdates();
  };
  const install = () => void backend.installUpdate();
  const notes = (url: string, label = "What's new") => (
    <button type="button" className="link" onClick={() => void backend.openUrl(url)}>
      {label}
      <Icon name="external" size={12} />
    </button>
  );
  const checkButton = (
    <button type="button" className="btn btn--sm" onClick={check}>
      Check for updates
    </button>
  );

  switch (update.state) {
    case "idle":
      return (
        <div className="update">
          <p className="update__text">
            {update.checked_at != null
              ? `You have the latest version. Last checked ${when(update.checked_at)}.`
              : asked
                ? "Could not find out whether a newer version is out."
                : looking
                  ? "RoxTheRipper looks for a newer version now and then, and tells you here."
                  : "You turned off looking for updates in Settings. Check here whenever you like."}
          </p>
          <div className="update__actions">{checkButton}</div>
        </div>
      );
    case "checking":
      return (
        <div className="update">
          <p className="update__text">Checking for a newer version…</p>
        </div>
      );
    case "available":
      return (
        <div className="update update--new">
          <p className="update__text">
            <strong>Version {update.version} is out.</strong>{" "}
            {update.can_install
              ? "Updating downloads it, then installs it once no disc is being ripped or filed. RoxTheRipper opens again by itself."
              : "This copy of RoxTheRipper can't install it itself: download it from the release page."}
          </p>
          <div className="update__actions">
            {update.can_install ? (
              <button type="button" className="btn btn--primary btn--sm" onClick={install}>
                Update to {update.version}
              </button>
            ) : (
              <button type="button" className="btn btn--primary btn--sm" onClick={() => void backend.openUrl(update.notes_url)}>
                Open the release page
              </button>
            )}
            {update.can_install && notes(update.notes_url)}
          </div>
        </div>
      );
    case "downloading": {
      const done = fraction(update);
      return (
        <div className="update update--new">
          <p className="update__text">
            Downloading version {update.version}
            {done != null ? `: ${percent(done)}` : "…"}
          </p>
          <ProgressBar fraction={done} label="Downloading the update" />
        </div>
      );
    }
    case "waiting":
      return (
        <div className="update update--new">
          <p className="update__text">
            <strong>Version {update.version} is ready.</strong> It will be installed as soon as{" "}
            {waitingFor(update)} finished. No new disc is started until then.
          </p>
          <div className="update__actions">
            <button type="button" className="btn btn--sm" onClick={() => void backend.cancelUpdate()}>
              Don't update now
            </button>
          </div>
        </div>
      );
    case "installing":
      return (
        <div className="update update--new">
          <p className="update__text">Installing version {update.version}. RoxTheRipper will open again in a moment.</p>
          <ProgressBar fraction={null} />
        </div>
      );
    case "failed":
      return (
        <div className="update update--failed">
          <p className="update__text">{update.message}</p>
          <div className="update__actions">
            {update.version ? (
              <button type="button" className="btn btn--sm" onClick={install}>
                Try again
              </button>
            ) : (
              checkButton
            )}
            {update.notes_url && notes(update.notes_url, "Release page")}
          </div>
        </div>
      );
  }
}
