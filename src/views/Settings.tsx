import { useEffect, useMemo, useState, type ReactNode } from "react";
import { MakemkvKeyForm } from "../components/MakemkvSetup";
import { CheckSavedKey, TmdbKeyForm } from "../components/TmdbKeyForm";
import { Banner, Page, PathText, Switch, useAction } from "../components/ui";
import {
  blockerCopy,
  MAKEMKV_CHOSEN_UNUSABLE,
  MAKEMKV_CHOSEN_UNUSABLE_WHY,
  MAKEMKV_KEY_EXPIRED,
  MAKEMKV_KEY_EXPIRED_STILL_RIPPING,
  stagingRoom,
  TMDB_REFUSED,
  TMDB_UNCHECKED,
} from "../lib/copy";
import { languageOptions } from "../lib/languages";
import { useShowsSuggestion } from "../lib/showsSuggestion";
import { useApp } from "../lib/store";
import type { AudioPolicy, MediaServer, PlexChoice, SubtitleAllowance, SubtitlePolicy } from "../lib/types";
import { timeAhead } from "../lib/format";

function Row({
  label,
  help,
  path,
  children,
  stacked = false,
}: {
  label: string;
  help?: ReactNode;
  /** A folder or file this row is about, shown under the label. */
  path?: string | null;
  children: ReactNode;
  stacked?: boolean;
}) {
  return (
    <div className={`row${stacked ? " row--stacked" : ""}`}>
      <div className="row__label">
        <span>{label}</span>
        {help && <span className="row__help">{help}</span>}
        {path && <PathText path={path} />}
      </div>
      <div className="row__control">{children}</div>
    </div>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="group">
      <h2>{title}</h2>
      <div className="group__rows">{children}</div>
    </section>
  );
}

const AUDIO: { value: AudioPolicy; label: string }[] = [
  { value: "preferred_plus_original", label: "My language and the film's original language" },
  { value: "preferred_only", label: "My language only" },
  { value: "all", label: "Every audio track on the disc" },
];

const SUBTITLES: { value: SubtitlePolicy; label: string }[] = [
  { value: "preferred_only", label: "My language only" },
  { value: "same_as_audio", label: "My language and the film's original language" },
  { value: "all", label: "Every subtitle track on the disc" },
  { value: "none", label: "No subtitles" },
];


function serverName(server: MediaServer): string {
  return server === "plex" ? "Plex" : "Jellyfin";
}

export function Settings() {
  const { state, backend, saveSettings, useMoviesFolder, useShowsFolder, useMakemkv } = useApp();
  const action = useAction();
  const { settings, preflight } = state;
  const [changingKey, setChangingKey] = useState(false);
  const [changingMakemkvKey, setChangingMakemkvKey] = useState(false);
  // MakeMKV took the key just entered: said here, as the form that would say so has closed.
  const [makemkvKeyAccepted, setMakemkvKeyAccepted] = useState(false);
  const showsSuggestion = useShowsSuggestion();

  const save = (patch: Parameters<typeof saveSettings>[0]) => void action.run(() => saveSettings(patch));

  const languages = useMemo(() => languageOptions(settings.language), [settings.language]);

  const minutes = Math.round(settings.min_length_secs / 60);
  const [minLength, setMinLength] = useState(String(minutes));
  useEffect(() => setMinLength(String(minutes)), [minutes]);
  const commitMinLength = () => {
    const value = Number(minLength);
    // An emptied box means nothing was meant, not "keep every title".
    if (minLength.trim() === "" || !Number.isFinite(value) || value < 0 || value > 60) {
      setMinLength(String(minutes));
      return;
    }
    const secs = Math.round(value * 60);
    if (secs !== settings.min_length_secs) save({ min_length_secs: secs });
  };

  const chooseShows = () =>
    void action.run(async () => {
      const picked = await backend.pickFolder("Choose the folder for TV shows", settings.shows_dir);
      if (picked) await useShowsFolder(picked, false);
    });

  const chooseMovies = () =>
    void action.run(async () => {
      const picked = await backend.pickFolder("Choose the folder for films", settings.movies_dir);
      if (picked) await useMoviesFolder(picked, false);
    });
  const chooseStaging = () =>
    void action.run(async () => {
      const picked = await backend.pickFolder("Choose the staging folder", settings.staging_dir);
      if (picked) await saveSettings({ staging_dir: picked });
    });
  const locateMakemkv = () =>
    void action.run(async () => {
      const picked = await backend.pickFile("Find MakeMKV");
      if (picked) await useMakemkv(picked);
    });
  const findMakemkv = () => void action.run(() => useMakemkv(null));

  const activity = state.status.activity;
  const check = preflight?.checks.find((c) => c.id === "makemkv");
  // The copy chosen is there but won't start (broken by an update, say): only trying it shows that, and the
  // drive loop has, so this says what the Rip screen says.
  const wontStart =
    !!settings.makemkvcon_path && activity.kind === "blocked" && activity.blocker === "makemkv_chosen_unusable";
  const found = check && wontStart ? { ...check, status: "action" as const } : check;
  // MakeMKV won't read discs until it has a key: its trial is over, or its key ran out and it refused one.
  const keyRefusal =
    activity.kind === "blocked" && (activity.blocker === "makemkv_expired" || activity.blocker === "makemkv_key_expired")
      ? blockerCopy(activity.blocker)
      : null;
  // Its key ran out, though it may be managing without one so far.
  const keyLapsed = !keyRefusal && !!state.status.makemkv_key_expired;
  const keyFormOpen = changingMakemkvKey || !!keyRefusal || keyLapsed;
  const stagingCheck = preflight?.checks.find((c) => c.id === "staging");
  const room = stagingCheck?.status === "ok" && stagingCheck.room ? stagingRoom(stagingCheck.room) : null;
  const key = settings.tmdb_credential;
  // Refused by TMDB: the form is open, as nothing can be looked up until a key it takes is in.
  const refused = !!key && !!state.status.tmdb_key_refused;
  // Saved without TMDB checking it, in place of one it refused.
  const unchecked = !!key && !refused && !!state.status.tmdb_key_unchecked;

  return (
    <Page title="Settings" width="form">
      {action.error && <Banner tone="err">{action.error}</Banner>}

      <Group title="Folders">
        <Row
          label="Media server"
          help={`Files and folders are named the way ${serverName(settings.media_server)} reads them. Changing this affects what is filed from now on; what's already in the library stays as it is, and is still found.`}
        >
          <select
            className="select"
            value={settings.media_server}
            aria-label="Media server"
            onChange={(e) => save({ media_server: e.target.value as MediaServer })}
          >
            <option value="jellyfin">Jellyfin</option>
            <option value="plex">Plex</option>
          </select>
        </Row>
        <Row label="Films" help="Finished films are filed here, one folder per film." path={settings.movies_dir}>
          <button type="button" className="btn btn--sm" onClick={chooseMovies}>
            Change…
          </button>
        </Row>
        <Row label="TV shows" help="Episodes are filed here, one folder per series." path={settings.shows_dir}>
          <button type="button" className="btn btn--sm" onClick={chooseShows}>
            Change…
          </button>
        </Row>
        {showsSuggestion?.kind === "choose" && (
          <Row
            label="A folder for TV shows"
            help="The TV shows folder isn't there, and your films folder is a whole drive or share, so there's no folder beside it to offer. Choose your TV folder."
          >
            <button type="button" className="btn btn--sm btn--primary" disabled={action.busy} onClick={chooseShows}>
              Choose your TV folder…
            </button>
          </Row>
        )}
        {showsSuggestion?.kind === "folder" && (
          <Row
            label="A folder for TV shows"
            help={
              showsSuggestion.exists
                ? "No TV shows folder has been chosen yet. This one is beside your films folder."
                : "No TV shows folder has been chosen yet. This Shows folder beside your films folder is made when you create it."
            }
            path={showsSuggestion.path}
          >
            <button
              type="button"
              className="btn btn--sm btn--primary"
              disabled={action.busy}
              onClick={() =>
                void action.run(() => useShowsFolder(showsSuggestion.path, !showsSuggestion.exists))
              }
            >
              {showsSuggestion.exists ? "Use this folder" : "Create this folder"}
            </button>
          </Row>
        )}
        <Row
          label="Staging"
          help={
            room ? (
              <>
                Rips wait here until they're filed. Best on a disk inside this computer.{" "}
                <span className={room.short ? "row__warn" : undefined}>{room.text}</span>
              </>
            ) : (
              "Rips wait here until they're filed. Best on a disk inside this computer."
            )
          }
          path={settings.staging_dir}
        >
          <button type="button" className="btn btn--sm" onClick={chooseStaging}>
            Change…
          </button>
        </Row>
      </Group>

      <Group title="Looking films up">
        <Row
          label="TMDB key"
          help={
            refused ? (
              <>
                <strong>{TMDB_REFUSED}</strong>, the one ending in {key.slice(-4)}. Discs wait in review until TMDB
                accepts a new one; then they're looked up again by themselves.
              </>
            ) : unchecked ? (
              <>
                <strong>{TMDB_UNCHECKED}</strong>, the one ending in {key.slice(-4)}. Rips your old key was refused
                for wait in review until TMDB has been asked with it.
              </>
            ) : key ? (
              `Saved, ending in ${key.slice(-4)}.`
            ) : (
              "Not set. RoxTheRipper can't identify discs without one."
            )
          }
          stacked={changingKey || !key || refused}
        >
          {changingKey || !key || refused ? (
            <TmdbKeyForm onDone={() => setChangingKey(false)} />
          ) : (
            <>
              {unchecked && <CheckSavedKey />}
              <button type="button" className="btn btn--sm" onClick={() => setChangingKey(true)}>
                Change…
              </button>
            </>
          )}
        </Row>
        <Row
          label="My language"
          help="Film titles are fetched in this language and country's spelling, and it decides which audio and subtitle tracks count as yours."
        >
          <select
            className="select"
            value={settings.language}
            aria-label="My language"
            onChange={(e) => save({ language: e.target.value })}
          >
            {languages.map((option) => (
              <option key={option.tag} value={option.tag}>
                {option.label}
              </option>
            ))}
          </select>
        </Row>
        <Row
          label="Look discs up on TheDiscDB"
          help="TheDiscDB is a community record of what each title on a disc is. It helps with unhelpful disc names, TV episodes and bonus features. RoxTheRipper sends it a fingerprint of each disc, made from the sizes of its files, so TheDiscDB learns which discs you have."
        >
          <Switch label="Look discs up on TheDiscDB" checked={settings.discdb} onChange={(discdb) => save({ discdb })} />
        </Row>
        <OpenSubtitles />
      </Group>

      <Group title="What to keep from each disc">
        <Row label="Audio" help="When the film isn't identified, every audio track is kept to be safe.">
          <select
            className="select"
            value={settings.tracks.audio}
            aria-label="Audio tracks to keep"
            onChange={(e) => save({ tracks: { ...settings.tracks, audio: e.target.value as AudioPolicy } })}
          >
            {AUDIO.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </Row>
        <Row label="Subtitles">
          <select
            className="select"
            value={settings.tracks.subtitles}
            aria-label="Subtitle tracks to keep"
            onChange={(e) =>
              save({ tracks: { ...settings.tracks, subtitles: e.target.value as SubtitlePolicy } })
            }
          >
            {SUBTITLES.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </Row>
        <Row
          label="Skip short titles"
          help="Menus, trailers and adverts shorter than this are ignored. Applies from the next disc."
        >
          <input
            className="input input--number"
            type="number"
            min={0}
            max={60}
            step={1}
            value={minLength}
            onChange={(e) => setMinLength(e.target.value)}
            onBlur={commitMinLength}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            aria-label="Skip titles shorter than, in minutes"
          />
          <span className="muted">minutes</span>
        </Row>
        <Row
          label="Other cuts"
          help="Some discs hold more than one cut of a film, such as a director's cut. Off, only the film is copied, and its other cuts are offered while it copies. On, every cut is always copied and filed as a version of the film, and ripping takes longer."
        >
          <Switch
            label="Other cuts"
            checked={settings.other_cuts ?? false}
            onChange={(other_cuts) => save({ other_cuts })}
          />
        </Row>
        <Row
          label="Bonus features"
          help="Off, a film's extras are offered while the film copies, for you to tick the ones you want. On, they are always copied and filed beside the film, and ripping takes longer. With TheDiscDB on, they're sorted into featurettes, deleted scenes, trailers and so on."
        >
          <Switch label="Bonus features" checked={settings.extras} onChange={(extras) => save({ extras })} />
        </Row>
        <Row
          label="Unlock each DVD once"
          help="Some DVDs take ten minutes to unlock, and that normally happens twice: once to read the disc, once to copy it. This copies the whole DVD first, then works from the copy, so it happens once. The whole disc is copied, extras and all, so it needs that much room in the staging folder for a while."
        >
          <Switch
            label="Unlock each DVD once"
            checked={settings.unlock_once ?? false}
            onChange={(unlock_once) => save({ unlock_once })}
          />
        </Row>
      </Group>

      <Group title="The drive">
        <Row label="Open the tray when a disc is done" help="The tray popping open is your cue for the next disc.">
          <Switch
            label="Open the tray when a disc is done"
            checked={settings.auto_eject}
            onChange={(auto_eject) => save({ auto_eject })}
          />
        </Row>
        <Row label="Open the tray when RoxTheRipper starts" help="Only if the drive is empty.">
          <Switch
            label="Open the tray when RoxTheRipper starts"
            checked={settings.open_tray_when_idle}
            onChange={(open_tray_when_idle) => save({ open_tray_when_idle })}
          />
        </Row>
      </Group>

      <Group title="Telling other apps">
        <Jellyfin />
        <Plex />
        <Webhook />
      </Group>

      <Group title="Updates">
        <Row
          label="Look for updates"
          help="Now and then RoxTheRipper asks GitHub whether a newer version is out, and tells you. Nothing is downloaded until you choose to update."
        >
          <Switch
            label="Look for updates"
            checked={settings.check_for_updates ?? true}
            onChange={(check_for_updates) => save({ check_for_updates })}
          />
        </Row>
        <Row
          label="Include pre-releases"
          help="Also offer release candidates: trial builds of the next version, which can have problems the release fixes."
        >
          <Switch
            label="Include pre-releases"
            checked={settings.prerelease_updates ?? false}
            onChange={(prerelease_updates) =>
              void action.run(async () => {
                await saveSettings({ prerelease_updates });
                // What counts as newer has changed.
                await backend.checkForUpdates();
              })
            }
          />
        </Row>
      </Group>

      <Group title="MakeMKV">
        <Row
          label="Program"
          help={
            settings.makemkvcon_path
              ? found?.status === "ok"
                ? "Using the copy you chose."
                : `${MAKEMKV_CHOSEN_UNUSABLE}. ${MAKEMKV_CHOSEN_UNUSABLE_WHY}`
              : found?.status === "ok"
                ? "Found automatically."
                : "Not found. Install MakeMKV, or use Locate… to show RoxTheRipper where it is."
          }
          path={settings.makemkvcon_path ?? found?.path}
        >
          <button type="button" className="btn btn--sm" disabled={action.busy} onClick={locateMakemkv}>
            Locate…
          </button>
          {settings.makemkvcon_path && (
            <button
              type="button"
              className={`btn btn--sm${found?.status === "ok" ? " btn--quiet" : ""}`}
              disabled={action.busy}
              onClick={findMakemkv}
            >
              {found?.status === "ok" ? "Find it automatically" : "Find it for me"}
            </button>
          )}
        </Row>
        {found?.status === "ok" && (
          <Row
            label="MakeMKV key"
            help={
              keyRefusal ? (
                <>
                  <strong>{keyRefusal.headline}</strong>. {keyRefusal.detail}
                </>
              ) : keyLapsed ? (
                <>
                  <strong>{MAKEMKV_KEY_EXPIRED}</strong>. {MAKEMKV_KEY_EXPIRED_STILL_RIPPING}
                </>
              ) : makemkvKeyAccepted ? (
                <span role="status">
                  MakeMKV accepted the key. You'll be told here and on the Rip screen if it runs out.
                </span>
              ) : state.status.makemkv_has_key ? (
                "A key is entered. You'll be told here and on the Rip screen if it runs out."
              ) : state.status.makemkv_has_key === false ? (
                "None entered. Most DVDs are read without one; Blu-rays need one once MakeMKV's trial is over."
              ) : (
                // MakeMKV keeps its key where the app can't look (the registry, on Windows).
                "RoxTheRipper can't see whether MakeMKV has a key on this computer. Most DVDs are read without one; Blu-rays need one once MakeMKV's trial is over. You'll be told here and on the Rip screen if one runs out."
              )
            }
            stacked={keyFormOpen}
          >
            {keyFormOpen ? (
              <MakemkvKeyForm
                lead={
                  keyLapsed || (activity.kind === "blocked" && activity.blocker === "makemkv_key_expired")
                    ? "Enter the new key."
                    : "Enter a key."
                }
                onDone={() => {
                  setChangingMakemkvKey(false);
                  setMakemkvKeyAccepted(true);
                }}
              />
            ) : (
              <button
                type="button"
                className="btn btn--sm"
                onClick={() => {
                  setMakemkvKeyAccepted(false);
                  setChangingMakemkvKey(true);
                }}
              >
                {state.status.makemkv_has_key ? "Enter a new key…" : "Enter a key…"}
              </button>
            )}
          </Row>
        )}
      </Group>
    </Page>
  );
}

/** What a test of a connection found. */
type Tested = { ok: true; message: string } | { ok: false; message: string } | null;

function TestResult({ tested }: { tested: Tested }) {
  if (!tested) return null;
  return <span className={tested.ok ? "test test--ok" : "test test--err"}>{tested.message}</span>;
}

/** Text that is saved when you leave the box, so half-typed values are never stored. */
function useDraft(saved: string | null): [string, (value: string) => void, string | null] {
  const [draft, setDraft] = useState(saved ?? "");
  useEffect(() => setDraft(saved ?? ""), [saved]);
  const value = draft.trim();
  return [draft, setDraft, value === "" ? null : value];
}

function Jellyfin() {
  const { state, backend, saveSettings } = useApp();
  const { settings } = state;
  const [url, setUrl, urlValue] = useDraft(settings.jellyfin_url);
  const [key, setKey, keyValue] = useDraft(settings.jellyfin_api_key);
  const [tested, setTested] = useState<Tested>(null);
  const testing = useAction();
  const saving = useAction();

  const commit = () => {
    setTested(null);
    if (urlValue !== settings.jellyfin_url || keyValue !== settings.jellyfin_api_key) {
      void saving.run(() => saveSettings({ jellyfin_url: urlValue, jellyfin_api_key: keyValue }));
    }
  };
  const test = () =>
    void testing.run(async () => {
      setTested(null);
      try {
        const name = await backend.testJellyfin(urlValue ?? "", keyValue ?? "");
        setTested({ ok: true, message: name ? `Connected to ${name}.` : "Connected." });
      } catch (e) {
        setTested({ ok: false, message: `Couldn't connect: ${String(e)}.` });
      }
    });

  return (
    <Row
      label="Jellyfin server"
      help="RoxTheRipper asks Jellyfin to look for new files as soon as a disc is filed, so it shows up without waiting for the next scan. Make an API key in Jellyfin under Dashboard → API Keys."
      stacked
    >
      <div className="connect">
        <input
          className="input"
          value={url}
          placeholder="http://192.168.1.10:8096"
          onChange={(e) => setUrl(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="Jellyfin server address"
          spellCheck={false}
        />
        <input
          className="input"
          type="password"
          value={key}
          placeholder="API key"
          onChange={(e) => setKey(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="Jellyfin API key"
          spellCheck={false}
          autoComplete="off"
        />
        <div className="connect__test">
          <button type="button" className="btn btn--sm" disabled={!urlValue || !keyValue || testing.busy} onClick={test}>
            {testing.busy ? "Testing…" : "Test"}
          </button>
          <TestResult tested={tested} />
          {saving.error && <span className="test test--err">Not saved: {saving.error}</span>}
        </div>
      </div>
    </Row>
  );
}

/** How long to wait for the sign-in to be approved in the browser. */
const PLEX_SIGN_IN_WAIT_MS = 5 * 60 * 1000;

/** Where a sign-in with Plex has got to. */
type PlexStep =
  | { at: "idle" }
  | { at: "waiting"; pinId: number; url: string }
  | { at: "choosing"; servers: PlexChoice[] };

function Plex() {
  const { state, backend, saveSettings } = useApp();
  const { settings } = state;
  const [step, setStep] = useState<PlexStep>({ at: "idle" });
  const [problem, setProblem] = useState<string | null>(null);
  const [tested, setTested] = useState<Tested>(null);
  const starting = useAction();
  const testing = useAction();
  const saving = useAction();
  const connected = Boolean(settings.plex_url && settings.plex_token);

  const use = (server: PlexChoice) =>
    void saving.run(async () => {
      await saveSettings({ plex_url: server.url, plex_token: server.token });
      setStep({ at: "idle" });
      setTested({ ok: true, message: `Connected to ${server.name}.` });
    });

  // While waiting, ask every two seconds whether the sign-in was approved.
  const pinId = step.at === "waiting" ? step.pinId : null;
  useEffect(() => {
    if (pinId === null) return;
    let stopped = false;
    const started = Date.now();
    const ask = async () => {
      if (stopped) return;
      try {
        const servers = await backend.plexSignInResult(pinId);
        if (stopped) return;
        if (servers) {
          const only = servers.length === 1 ? servers.find((s) => s.url) : undefined;
          if (servers.length === 0) {
            setProblem("This Plex account has no Plex Media Server of its own.");
            setStep({ at: "idle" });
          } else if (only) {
            use(only);
          } else {
            setStep({ at: "choosing", servers });
          }
          return;
        }
        if (Date.now() - started > PLEX_SIGN_IN_WAIT_MS) {
          setProblem("The sign-in wasn't finished in time. Try again.");
          setStep({ at: "idle" });
          return;
        }
        setTimeout(() => void ask(), 2000);
      } catch (e) {
        if (stopped) return;
        setProblem(`Couldn't sign in: ${String(e)}.`);
        setStep({ at: "idle" });
      }
    };
    void ask();
    return () => {
      stopped = true;
    };
  }, [pinId]); // eslint-disable-line react-hooks/exhaustive-deps

  const signIn = () =>
    void starting.run(async () => {
      setProblem(null);
      setTested(null);
      try {
        const started = await backend.plexSignIn();
        setStep({ at: "waiting", pinId: started.pin_id, url: started.url });
        await backend.openUrl(started.url);
      } catch (e) {
        setProblem(`Couldn't start signing in: ${String(e)}.`);
      }
    });
  const test = () =>
    void testing.run(async () => {
      setTested(null);
      try {
        const name = await backend.testPlex(settings.plex_url ?? "", settings.plex_token ?? "");
        setTested({ ok: true, message: name ? `Connected to ${name}.` : "Connected." });
      } catch (e) {
        setTested({ ok: false, message: `Couldn't connect: ${String(e)}.` });
      }
    });
  const disconnect = () => {
    setTested(null);
    void saving.run(() => saveSettings({ plex_url: null, plex_token: null }));
  };

  return (
    <Row
      label="Plex server"
      help={
        connected && step.at === "idle"
          ? "RoxTheRipper asks Plex to look for new files as soon as a disc is filed."
          : "RoxTheRipper asks Plex to look for new files as soon as a disc is filed. You sign in on plex.tv in your browser, so RoxTheRipper never sees your password."
      }
      path={connected && step.at === "idle" ? settings.plex_url : null}
      stacked
    >
      <div className="connect">
        {step.at === "waiting" && (
          <div className="connect__test">
            <span className="muted">Waiting for you to sign in, in your browser…</span>
            <button type="button" className="btn btn--sm" onClick={() => void backend.openUrl(step.url)}>
              Open the page again
            </button>
            <button type="button" className="btn btn--sm btn--quiet" onClick={() => setStep({ at: "idle" })}>
              Cancel
            </button>
          </div>
        )}
        {step.at === "choosing" && (
          <>
            <span className="muted">
              {step.servers.some((s) => s.url)
                ? "Which server holds this library?"
                : "None of your servers answered from this computer. Check the server is running, then try again."}
            </span>
            <div className="servers">
              {step.servers.map((server) => (
                <button
                  key={server.token}
                  type="button"
                  className="btn btn--sm"
                  disabled={!server.url || saving.busy}
                  onClick={() => use(server)}
                >
                  {server.url ? server.name : `${server.name} (not reachable)`}
                </button>
              ))}
              <button type="button" className="btn btn--sm btn--quiet" onClick={() => setStep({ at: "idle" })}>
                Cancel
              </button>
            </div>
          </>
        )}
        {step.at === "idle" && (
          <div className="connect__test">
            {connected ? (
              <>
                <button type="button" className="btn btn--sm" disabled={testing.busy} onClick={test}>
                  {testing.busy ? "Testing…" : "Test"}
                </button>
                <button type="button" className="btn btn--sm btn--quiet" disabled={saving.busy} onClick={disconnect}>
                  Disconnect
                </button>
              </>
            ) : (
              <button type="button" className="btn btn--sm" disabled={starting.busy} onClick={signIn}>
                {starting.busy ? "Starting…" : "Sign in with Plex"}
              </button>
            )}
            <TestResult tested={tested} />
          </div>
        )}
        {problem && step.at === "idle" && <span className="test test--err">{problem}</span>}
        {saving.error && <span className="test test--err">Not saved: {saving.error}</span>}
        {connected && step.at === "idle" && settings.media_server !== "plex" && (
          <span className="muted">
            Files are still named for Jellyfin. To name them for Plex, change Media server at the top of this page.
          </span>
        )}
      </div>
    </Row>
  );
}

const OPENSUBTITLES_KEYS = "https://www.opensubtitles.com/consumers";

function OpenSubtitles() {
  const { state, backend, saveSettings } = useApp();
  const { settings } = state;
  const [key, setKey, keyValue] = useDraft(settings.opensubtitles_api_key ?? null);
  const saving = useAction();
  // What the service last said is left of the day's downloads.
  const [allowance, setAllowance] = useState<SubtitleAllowance | null | undefined>(undefined);
  useEffect(() => {
    let current = true;
    void backend.subtitleAllowance().then(
      (left) => current && setAllowance(left),
      () => current && setAllowance(null),
    );
    return () => {
      current = false;
    };
  }, [backend, settings.opensubtitles_api_key]);
  const again = allowance?.resets_at != null ? timeAhead(allowance.resets_at) : null;
  const [username, setUsername, usernameValue] = useDraft(settings.opensubtitles_username ?? null);
  const [password, setPassword, passwordValue] = useDraft(settings.opensubtitles_password ?? null);
  const [tested, setTested] = useState<Tested>(null);
  const testing = useAction();
  const commit = () => {
    setTested(null);
    if (
      keyValue !== (settings.opensubtitles_api_key ?? null) ||
      usernameValue !== (settings.opensubtitles_username ?? null) ||
      passwordValue !== (settings.opensubtitles_password ?? null)
    ) {
      void saving.run(() =>
        saveSettings({
          opensubtitles_api_key: keyValue,
          opensubtitles_username: usernameValue,
          opensubtitles_password: passwordValue,
        }),
      );
    }
  };
  const check = () =>
    void testing.run(async () => {
      setTested(null);
      try {
        setAllowance(await backend.checkSubtitleAccount());
        setTested({ ok: true, message: "Signed in." });
      } catch (e) {
        setTested({ ok: false, message: `${String(e)}.` });
      }
    });
  const complete = Boolean(keyValue && usernameValue && passwordValue);

  return (
    <Row
      label="OpenSubtitles key"
      help="Optional. For TV discs whose episodes can't be told apart any other way. With a key here, a disc waiting for a look gets a button that reads its subtitles and compares them with published ones to find its episodes. Nothing is sent until you press that button. OpenSubtitles only hands out files to a signed-in account, so it needs your username and password as well as the key; a free account allows about 20 episodes a day."
      stacked
    >
      <div className="connect">
        <input
          className="input"
          type="password"
          value={key}
          placeholder="API key"
          onChange={(e) => setKey(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="OpenSubtitles API key"
          spellCheck={false}
          autoComplete="off"
        />
        <input
          className="input"
          value={username}
          placeholder="OpenSubtitles username"
          onChange={(e) => setUsername(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="OpenSubtitles username"
          spellCheck={false}
          autoComplete="off"
        />
        <input
          className="input"
          type="password"
          value={password}
          placeholder="OpenSubtitles password"
          onChange={(e) => setPassword(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="OpenSubtitles password"
          spellCheck={false}
          autoComplete="off"
        />
        <div className="connect__test">
          <button type="button" className="btn btn--sm" disabled={!complete || testing.busy} onClick={check}>
            {testing.busy ? "Signing in…" : "Check sign-in"}
          </button>
          <button type="button" className="link" onClick={() => void backend.openUrl(OPENSUBTITLES_KEYS)}>
            Get a key from OpenSubtitles
          </button>
          <TestResult tested={tested} />
          {settings.opensubtitles_api_key &&
            allowance !== undefined &&
            (allowance == null ? (
              <span className="muted">Check sign-in to see how many downloads are left today.</span>
            ) : allowance.remaining > 0 ? (
              <span className="muted">
                {allowance.remaining} {allowance.remaining === 1 ? "download" : "downloads"} left today
                {again ? `; the count starts again at ${again}` : ""}.
              </span>
            ) : (
              <span className="test test--err">
                No downloads left today{again ? `; more at ${again}` : ""}.
              </span>
            ))}
          {saving.error && <span className="test test--err">Not saved: {saving.error}</span>}
        </div>
      </div>
    </Row>
  );
}

function Webhook() {
  const { state, backend, saveSettings } = useApp();
  const { settings } = state;
  const [url, setUrl, urlValue] = useDraft(settings.webhook_url);
  const [tested, setTested] = useState<Tested>(null);
  const testing = useAction();
  const saving = useAction();

  const commit = () => {
    setTested(null);
    if (urlValue !== settings.webhook_url) void saving.run(() => saveSettings({ webhook_url: urlValue }));
  };
  const test = () =>
    void testing.run(async () => {
      setTested(null);
      try {
        await backend.testWebhook(urlValue ?? "");
        setTested({ ok: true, message: "Sent a test message." });
      } catch (e) {
        setTested({ ok: false, message: `Couldn't send it: ${String(e)}.` });
      }
    });

  return (
    <Row
      label="Webhook"
      help="Each notification (a disc filed, needing a look, or failing) is also sent here as JSON. Works with Home Assistant, n8n, and Discord or Slack webhook addresses."
      stacked
    >
      <div className="connect">
        <input
          className="input"
          value={url}
          placeholder="https://"
          onChange={(e) => setUrl(e.target.value)}
          onBlur={commit}
          onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
          aria-label="Webhook address"
          spellCheck={false}
        />
        <div className="connect__test">
          <button type="button" className="btn btn--sm" disabled={!urlValue || testing.busy} onClick={test}>
            {testing.busy ? "Sending…" : "Send a test"}
          </button>
          <TestResult tested={tested} />
          {saving.error && <span className="test test--err">Not saved: {saving.error}</span>}
        </div>
      </div>
    </Row>
  );
}
