import { useState, type ReactNode } from "react";
import { Icon } from "../components/Icon";
import { MakemkvInstall, MakemkvKeyForm } from "../components/MakemkvSetup";
import { TmdbGuide, TmdbKeyForm } from "../components/TmdbKeyForm";
import { Banner, Page, PathText, useAction } from "../components/ui";
import { blockerCopy } from "../lib/copy";
import { useApp } from "../lib/store";
import type { Check, CheckId, MediaServer } from "../lib/types";

type Mark = "ok" | "todo" | "warn";

function Step({
  mark,
  title,
  children,
  actions,
}: {
  mark: Mark;
  title: string;
  children?: ReactNode;
  actions?: ReactNode;
}) {
  const label = mark === "ok" ? "Done" : mark === "warn" ? "Worth fixing" : "To do";
  return (
    <li className={`step step--${mark}`}>
      <span className="step__mark" role="img" aria-label={label}>
        {mark === "ok" ? <Icon name="check" size={15} /> : mark === "warn" ? <Icon name="alert" size={15} /> : null}
      </span>
      <div className="step__body">
        <h2>{title}</h2>
        {children}
        {actions && <div className="step__actions">{actions}</div>}
      </div>
    </li>
  );
}

export function Setup() {
  const { state, backend, go, saveSettings, useMoviesFolder, refreshPreflight } = useApp();
  const action = useAction();
  const [changingKey, setChangingKey] = useState(false);
  const [addingMakemkvKey, setAddingMakemkvKey] = useState(false);
  const { settings, preflight, status } = state;

  const check = (id: CheckId): Check | undefined => preflight?.checks.find((c) => c.id === id);
  const run = (work: () => Promise<unknown>) => () => void action.run(work);
  const recheck = run(async () => {
    await backend.checkAgain();
    await refreshPreflight();
  });

  const makemkv = check("makemkv");
  const tmdb = check("tmdb");
  const movies = check("movies");
  const staging = check("staging");
  const autoplay = check("autoplay");

  // MakeMKV can be installed and still refuse to work; the drive loop finds that out.
  const refusal =
    status.activity.kind === "blocked" &&
    (status.activity.blocker === "makemkv_expired" ||
      status.activity.blocker === "makemkv_key_expired" ||
      status.activity.blocker === "makemkv_too_old")
      ? blockerCopy(status.activity.blocker)
      : null;
  // The key has run out, but MakeMKV is managing without one so far.
  const keyLapsed = !refusal && (status.makemkv_key_expired ?? false);
  // A new version is the cure only when the version is the trouble.
  const offerUpdate = status.activity.kind === "blocked" && status.activity.blocker !== "makemkv_key_expired";

  const chooseMovies = run(async () => {
    const picked = await backend.pickFolder("Choose the folder for films", settings.movies_dir);
    if (picked) await useMoviesFolder(picked, false);
  });
  const useMovies = (create: boolean) => run(() => useMoviesFolder(settings.movies_dir, create));
  const chooseStaging = run(async () => {
    const picked = await backend.pickFolder("Choose the staging folder", settings.staging_dir);
    if (picked) await saveSettings({ staging_dir: picked });
  });

  const ready = preflight?.ready ?? false;
  const finish = run(async () => {
    await saveSettings({ setup_done: true });
    go("rip");
  });

  return (
    <Page
      title="Setup"
      width="form"
      actions={
        <button type="button" className="btn btn--quiet" disabled={action.busy} onClick={recheck}>
          <Icon name="refresh" size={14} />
          Check again
        </button>
      }
    >
      <p className="lede">
        {settings.setup_done
          ? ready
            ? "Everything RoxTheRipper needs is in place."
            : "Something RoxTheRipper needs has gone missing. Ripping carries on where it can; fix the steps marked below."
          : "Three things to do once, then RoxTheRipper rips every disc you feed it."}
      </p>
      {action.error && <Banner tone="err">{action.error}</Banner>}

      <ol className="steps">
        {makemkv && (
          <Step
            mark={makemkv.status === "ok" ? (refusal || keyLapsed ? "warn" : "ok") : "todo"}
            title={
              makemkv.status === "ok"
                ? refusal
                  ? refusal.headline
                  : keyLapsed
                    ? "MakeMKV's key has expired"
                    : "MakeMKV is installed"
                : "Install MakeMKV"
            }
            actions={
              makemkv.status === "ok" &&
              !refusal &&
              !keyLapsed &&
              !addingMakemkvKey && (
                <button type="button" className="btn" onClick={() => setAddingMakemkvKey(true)}>
                  Enter a MakeMKV key…
                </button>
              )
            }
          >
            {makemkv.status === "ok" ? (
              <p>
                {refusal
                  ? refusal.detail
                  : keyLapsed
                    ? "MakeMKV has dropped its key and is carrying on without one. Discs it reads for nothing are still ripped; add the current key for the rest."
                    : "RoxTheRipper uses it to read discs."}{" "}
                Keep MakeMKV's own window closed while
                RoxTheRipper is ripping: only one program can use the drive at a time.
                {makemkv.path && (
                  <>
                    <br />
                    <PathText path={makemkv.path} />
                  </>
                )}
              </p>
            ) : (
              <p>The free program that reads discs.</p>
            )}
            {refusal && !offerUpdate && <MakemkvKeyForm lead="Enter the new key." />}
            {(makemkv.status !== "ok" || (refusal && offerUpdate)) && (
              <MakemkvInstall update={makemkv.status === "ok"} />
            )}
            {refusal && offerUpdate && <MakemkvKeyForm />}
            {makemkv.status === "ok" && !refusal && (keyLapsed || addingMakemkvKey) && (
              <MakemkvKeyForm
                lead={
                  keyLapsed
                    ? "Enter the new key."
                    : "A key isn't needed for most DVDs. Enter one here if you have it, or when the last one runs out."
                }
              />
            )}
          </Step>
        )}

        {tmdb && (
          <Step
            mark={tmdb.status === "ok" ? "ok" : "todo"}
            title={tmdb.status === "ok" ? "TMDB key saved" : "Add a TMDB key"}
            actions={
              tmdb.status === "ok" &&
              !changingKey && (
                <button type="button" className="btn" onClick={() => setChangingKey(true)}>
                  Change key…
                </button>
              )
            }
          >
            <p>The free film database RoxTheRipper uses to name discs. About five minutes.</p>
            {tmdb.status !== "ok" && <TmdbGuide />}
            {tmdb.status === "ok" && changingKey && <TmdbKeyForm onDone={() => setChangingKey(false)} />}
          </Step>
        )}

        {movies && (
          <Step
            mark={movies.status === "ok" ? "ok" : "todo"}
            title={
              movies.code === "ready"
                ? "Films folder chosen"
                : movies.code === "unmarked"
                  ? "Confirm the films folder"
                  : "Choose a films folder"
            }
            actions={
              <>
                {movies.code === "not_found" && (
                  <button type="button" className="btn btn--primary" disabled={action.busy} onClick={useMovies(true)}>
                    Create this folder
                  </button>
                )}
                {movies.code === "unmarked" && (
                  <button type="button" className="btn btn--primary" disabled={action.busy} onClick={useMovies(false)}>
                    Use this folder
                  </button>
                )}
                <button type="button" className="btn" disabled={action.busy} onClick={chooseMovies}>
                  {movies.code === "ready" ? "Change…" : "Choose another folder…"}
                </button>
              </>
            }
          >
            <p>
              {movies.code === "ready"
                ? "Finished films are filed here, one folder per film."
                : movies.code === "unmarked"
                  ? "This folder exists, but hasn't been chosen in RoxTheRipper yet. RoxTheRipper only files into a folder you've confirmed, so nothing lands on the wrong disk."
                  : "Point this at your Jellyfin or Plex films library, or anywhere you like. An external drive or network share is fine."}
              <br />
              <PathText path={movies.path ?? settings.movies_dir} />
            </p>
            <label className="serverpick">
              <span>Name files for</span>
              <select
                className="select"
                value={settings.media_server}
                disabled={action.busy}
                onChange={(e) => {
                  const media_server = e.target.value as MediaServer;
                  void action.run(() => saveSettings({ media_server }));
                }}
              >
                <option value="jellyfin">Jellyfin</option>
                <option value="plex">Plex</option>
              </select>
            </label>
          </Step>
        )}

        {staging && (
          <Step
            mark={staging.status === "ok" ? "ok" : "todo"}
            title={staging.status === "ok" ? "Staging folder" : "Choose a staging folder"}
            actions={
              <button type="button" className="btn" disabled={action.busy} onClick={chooseStaging}>
                {staging.status === "ok" ? "Change…" : "Choose a folder…"}
              </button>
            }
          >
            <p>
              {staging.code === "not_writable"
                ? "RoxTheRipper can't write to this folder."
                : staging.code === "not_a_folder"
                  ? "There's a file where this folder should be."
                  : staging.code === "not_found"
                    ? "This folder's disk isn't available."
                    : "Rips land here first, then move to the films folder once RoxTheRipper knows what they are. Allow 5 to 8 GB per disc, on a disk inside this computer."}
              {staging.code === "will_create" && " It's made on the first rip."}
              <br />
              <PathText path={staging.path ?? settings.staging_dir} />
            </p>
          </Step>
        )}

        {autoplay && (
          <Step
            mark={autoplay.status === "ok" ? "ok" : "warn"}
            title={
              autoplay.status === "ok"
                ? "macOS leaves DVDs alone"
                : "macOS opens DVD Player when a disc goes in"
            }
            actions={
              autoplay.status !== "ok" && (
                <button
                  type="button"
                  className="btn"
                  disabled={action.busy}
                  onClick={run(async () => {
                    await backend.disableAutoplay();
                    await refreshPreflight();
                  })}
                >
                  Turn that off
                </button>
              )
            }
          >
            <p>
              {autoplay.status === "ok"
                ? "No player opens by itself, so nothing competes with RoxTheRipper for the drive."
                : "DVD Player takes over the drive and RoxTheRipper can't read the disc. Turning this off changes one macOS setting; the right-hand side of the menu bar blinks once as it takes effect."}
            </p>
          </Step>
        )}
      </ol>

      {!settings.setup_done && (
        <div className="finish">
          <button type="button" className="btn btn--primary btn--lg" disabled={!ready || action.busy} onClick={finish}>
            Start ripping
          </button>
          <span className="muted">
            {ready
              ? "RoxTheRipper starts watching the drive straight away."
              : "Finish the steps without a tick first."}
          </span>
        </div>
      )}
    </Page>
  );
}
