import { useEffect, useState, type ReactNode } from "react";
import { Icon } from "../components/Icon";
import { MakemkvInstall, MakemkvKeyForm } from "../components/MakemkvSetup";
import { CheckSavedKey, TmdbGuide, TmdbKeyForm } from "../components/TmdbKeyForm";
import { Banner, Page, PathText, useAction } from "../components/ui";
import {
  blockerCopy,
  stagingRoom,
  MAKEMKV_CHOSEN_UNUSABLE,
  MAKEMKV_CHOSEN_UNUSABLE_DETAIL,
  MAKEMKV_KEY_EXPIRED,
  RECONNECT_FAILED,
  TMDB_REFUSED,
  TMDB_REFUSED_DETAIL,
  TMDB_UNCHECKED,
  TMDB_UNCHECKED_DETAIL,
} from "../lib/copy";
import { useShowsSuggestion } from "../lib/showsSuggestion";
import { useApp } from "../lib/store";
import type { Check, CheckId, MediaServer, ShowsSuggestion } from "../lib/types";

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

/** One library folder in the folders step: where it is, and the way to confirm or change it. */
function LibraryFolder({
  label,
  check,
  fallback,
  busy,
  onUse,
  onChoose,
  onReconnect,
  reconnecting = false,
  stillAway = false,
  suggestion,
}: {
  label: string;
  check: Check;
  fallback: string;
  busy: boolean;
  onUse: (create: boolean) => () => void;
  onChoose: () => void;
  /** For a folder whose disk or share isn't connected. */
  onReconnect?: () => void;
  reconnecting?: boolean;
  /** True when Reconnect was pressed and the folder is still out of reach. */
  stillAway?: boolean;
  /** A folder offered in place of this one, used only once confirmed, or a prompt to choose one. */
  suggestion?: (ShowsSuggestion & { kind: "choose" }) | (ShowsSuggestion & { kind: "folder"; onUse: () => void });
}) {
  if (suggestion?.kind === "choose") {
    return (
      <div className="libfolder">
        <div className="libfolder__text">
          <span className="libfolder__label">{label}</span>
          <span className="libfolder__note">
            Your films folder is a whole drive or share, so there's no folder beside it to offer. Choose your TV
            folder.
          </span>
        </div>
        <div className="libfolder__actions">
          <button type="button" className="btn btn--sm btn--primary" disabled={busy} onClick={onChoose}>
            Choose your TV folder…
          </button>
        </div>
      </div>
    );
  }
  if (suggestion) {
    return (
      <div className="libfolder">
        <div className="libfolder__text">
          <span className="libfolder__label">{label}</span>
          <PathText path={suggestion.path} />
          <span className="libfolder__note">
            {suggestion.exists
              ? "This folder is beside your films folder. Use it for TV shows?"
              : "A Shows folder beside your films folder. It's made when you create it."}
          </span>
        </div>
        <div className="libfolder__actions">
          <button type="button" className="btn btn--sm btn--primary" disabled={busy} onClick={suggestion.onUse}>
            {suggestion.exists ? "Use this folder" : "Create this folder"}
          </button>
          <button type="button" className="btn btn--sm" disabled={busy} onClick={onChoose}>
            Choose another…
          </button>
        </div>
      </div>
    );
  }
  return (
    <div className="libfolder">
      <div className="libfolder__text">
        <span className="libfolder__label">{label}</span>
        <PathText path={check.path ?? fallback} />
        {check.code === "not_found" && <span className="libfolder__note">This folder doesn't exist yet.</span>}
        {check.code === "not_connected" && (
          <span className="libfolder__note">
            {stillAway
              ? RECONNECT_FAILED
              : "The drive or network share this folder is on isn't connected. Plug the drive in or switch the NAS on, then reconnect."}
          </span>
        )}
        {check.code === "unmarked" && (
          <span className="libfolder__note">This folder exists, but hasn't been chosen in RoxTheRipper yet.</span>
        )}
      </div>
      <div className="libfolder__actions">
        {check.code === "not_found" && (
          <button type="button" className="btn btn--sm btn--primary" disabled={busy} onClick={onUse(true)}>
            Create this folder
          </button>
        )}
        {check.code === "not_connected" && onReconnect && (
          <button type="button" className="btn btn--sm btn--primary" disabled={busy || reconnecting} onClick={onReconnect}>
            {reconnecting ? "Reconnecting…" : "Reconnect"}
          </button>
        )}
        {check.code === "unmarked" && (
          <button type="button" className="btn btn--sm btn--primary" disabled={busy} onClick={onUse(false)}>
            Use this folder
          </button>
        )}
        <button type="button" className="btn btn--sm" disabled={busy} onClick={onChoose}>
          {check.code === "ready" ? "Change…" : "Choose another…"}
        </button>
      </div>
    </div>
  );
}

export function Setup() {
  const { state, backend, go, saveSettings, useMoviesFolder, useShowsFolder, useMakemkv, refreshPreflight } =
    useApp();
  const action = useAction();
  const [changingKey, setChangingKey] = useState(false);
  const [addingMakemkvKey, setAddingMakemkvKey] = useState(false);
  // Per folder: Reconnect was pressed and it is still out of reach.
  const [stillAway, setStillAway] = useState({ movies: false, shows: false });
  const showsSuggestion = useShowsSuggestion();
  const { settings, preflight, status } = state;

  const check = (id: CheckId): Check | undefined => preflight?.checks.find((c) => c.id === id);
  const run = (work: () => Promise<unknown>) => () => void action.run(work);
  const recheck = run(async () => {
    await backend.checkAgain();
    await refreshPreflight();
  });

  // The copy chosen in Settings is there but won't start (broken by an update, say): only trying it shows that,
  // and the drive loop has, so this says what the Rip screen says.
  const wontStart =
    settings.makemkvcon_path != null &&
    status.activity.kind === "blocked" &&
    status.activity.blocker === "makemkv_chosen_unusable";
  const checked = check("makemkv");
  const makemkv = checked && wontStart ? { ...checked, status: "action" as const } : checked;
  // The copy chosen in Settings has gone or won't run; no other is used in its place unasked.
  const chosenUnusable = makemkv != null && makemkv.status !== "ok" && settings.makemkvcon_path != null;
  const tmdb = check("tmdb");
  const movies = check("movies");
  const shows = check("shows");
  const staging = check("staging");
  const room = staging?.room ? stagingRoom(staging.room) : null;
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
  const chooseShows = run(async () => {
    const picked = await backend.pickFolder("Choose the folder for TV shows", settings.shows_dir);
    if (picked) await useShowsFolder(picked, false);
  });
  const useShows = (create: boolean) => run(() => useShowsFolder(settings.shows_dir, create));
  const suggestion =
    showsSuggestion?.kind === "folder"
      ? { ...showsSuggestion, onUse: run(() => useShowsFolder(showsSuggestion.path, !showsSuggestion.exists)) }
      : (showsSuggestion ?? undefined);
  // For a library folder on a drive or share that isn't connected.
  const reconnecting = useAction();
  const reconnect = () =>
    void reconnecting.run(async () => {
      const back = await backend.reconnectLibraries();
      setStillAway({ movies: !back.movies, shows: !back.shows });
      await refreshPreflight();
    });
  // A folder that is connected again (by Reconnect or otherwise) no longer
  // says Reconnect failed, should its share drop again later.
  const moviesAway = movies?.code === "not_connected";
  const showsAway = shows?.code === "not_connected";
  useEffect(() => {
    if (!moviesAway) setStillAway((away) => (away.movies ? { ...away, movies: false } : away));
  }, [moviesAway]);
  useEffect(() => {
    if (!showsAway) setStillAway((away) => (away.shows ? { ...away, shows: false } : away));
  }, [showsAway]);
  const foldersReady = movies?.status === "ok" && shows?.status === "ok";
  const chooseStaging = run(async () => {
    const picked = await backend.pickFolder("Choose the staging folder", settings.staging_dir);
    if (picked) await saveSettings({ staging_dir: picked });
  });

  const ready = (preflight?.ready ?? false) && !wontStart;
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
      {(action.error ?? reconnecting.error) && <Banner tone="err">{action.error ?? reconnecting.error}</Banner>}

      <ol className="steps">
        {makemkv && (
          <Step
            mark={makemkv.status === "ok" ? (refusal || keyLapsed ? "warn" : "ok") : "todo"}
            title={
              makemkv.status === "ok"
                ? refusal
                  ? refusal.headline
                  : keyLapsed
                    ? MAKEMKV_KEY_EXPIRED
                    : "MakeMKV is installed"
                : chosenUnusable
                  ? MAKEMKV_CHOSEN_UNUSABLE
                  : "Install MakeMKV"
            }
            actions={
              chosenUnusable ? (
                <button type="button" className="btn btn--primary" disabled={action.busy} onClick={run(() => useMakemkv(null))}>
                  Find it for me
                </button>
              ) : (
                makemkv.status === "ok" &&
                !refusal &&
                !keyLapsed &&
                !addingMakemkvKey && (
                  <button type="button" className="btn" onClick={() => setAddingMakemkvKey(true)}>
                    Enter a MakeMKV key…
                  </button>
                )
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
            ) : chosenUnusable ? (
              <p>
                {MAKEMKV_CHOSEN_UNUSABLE_DETAIL}
                {settings.makemkvcon_path && (
                  <>
                    <br />
                    <PathText path={settings.makemkvcon_path} />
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

        {tmdb && tmdb.status === "ok" && status.tmdb_key_refused ? (
          <Step mark="todo" title={TMDB_REFUSED}>
            <p>{TMDB_REFUSED_DETAIL}</p>
            <TmdbKeyForm />
          </Step>
        ) : tmdb && tmdb.status === "ok" && status.tmdb_key_unchecked ? (
          <Step mark="todo" title={TMDB_UNCHECKED}>
            <p>{TMDB_UNCHECKED_DETAIL}</p>
            <CheckSavedKey />
          </Step>
        ) : (
          tmdb && (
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
          )
        )}

        {movies && shows && (
          <Step
            mark={foldersReady ? "ok" : "todo"}
            title={foldersReady ? "Films and TV shows folders chosen" : "Choose folders for films and TV shows"}
          >
            <p>
              {foldersReady
                ? "Finished discs are filed here: one folder per film, one per series."
                : "Point these at your Jellyfin or Plex libraries, or anywhere you like. An external drive or network share is fine. RoxTheRipper only files into folders you've confirmed, so nothing lands on the wrong disk."}
            </p>
            <LibraryFolder
              label="Films"
              check={movies}
              fallback={settings.movies_dir}
              busy={action.busy}
              onUse={useMovies}
              onChoose={chooseMovies}
              onReconnect={reconnect}
              reconnecting={reconnecting.busy}
              stillAway={stillAway.movies}
            />
            <LibraryFolder
              label="TV shows"
              check={shows}
              fallback={settings.shows_dir}
              busy={action.busy}
              onUse={useShows}
              onChoose={chooseShows}
              onReconnect={reconnect}
              reconnecting={reconnecting.busy}
              stillAway={stillAway.shows}
              suggestion={suggestion}
            />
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
            mark={staging.status === "ok" ? (room?.short ? "warn" : "ok") : "todo"}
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
                    : "Rips land here first, then move to your films or TV shows folder once RoxTheRipper knows what they are. Allow 5 to 8 GB per disc, on a disk inside this computer."}
              {staging.code === "will_create" && " It's made on the first rip."}
              <br />
              <PathText path={staging.path ?? settings.staging_dir} />
            </p>
            {staging.status === "ok" && room && (room.short ? <Banner tone="warn">{room.text}</Banner> : <p>{room.text}</p>)}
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
