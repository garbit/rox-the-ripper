import { useEffect, useState, type ReactNode } from "react";
import { TmdbKeyForm } from "../components/TmdbKeyForm";
import { Banner, Page, PathText, Switch, useAction } from "../components/ui";
import { useApp } from "../lib/store";
import type { AudioPolicy, SubtitlePolicy } from "../lib/types";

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

const LANGUAGE_TAG = /^[a-z]{2,3}(-[A-Z]{2})?$/;

export function Settings() {
  const { state, backend, saveSettings, useMoviesFolder, useShowsFolder } = useApp();
  const action = useAction();
  const { settings, preflight } = state;
  const [changingKey, setChangingKey] = useState(false);

  const save = (patch: Parameters<typeof saveSettings>[0]) => void action.run(() => saveSettings(patch));

  // Text boxes save when you leave them, so half-typed values are never stored.
  const [language, setLanguage] = useState(settings.language);
  useEffect(() => setLanguage(settings.language), [settings.language]);
  const languageOk = LANGUAGE_TAG.test(language.trim());
  const commitLanguage = () => {
    const tag = language.trim();
    if (!languageOk) return;
    if (tag !== settings.language) save({ language: tag });
  };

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
      const picked = await backend.pickFile("Find makemkvcon");
      if (picked) await saveSettings({ makemkvcon_path: picked });
    });

  const found = preflight?.checks.find((c) => c.id === "makemkv");
  const key = settings.tmdb_credential;

  return (
    <Page title="Settings" width="form">
      {action.error && <Banner tone="err">{action.error}</Banner>}

      <Group title="Folders">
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
        <Row
          label="Staging"
          help="Rips wait here until they're filed. Best on a disk inside this computer."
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
          help={key ? `Saved, ending in ${key.slice(-4)}.` : "Not set. RoxTheRipper can't identify discs without one."}
          stacked={changingKey || !key}
        >
          {changingKey || !key ? (
            <TmdbKeyForm onDone={() => setChangingKey(false)} />
          ) : (
            <button type="button" className="btn btn--sm" onClick={() => setChangingKey(true)}>
              Change…
            </button>
          )}
        </Row>
        <Row
          label="My language"
          help={
            languageOk
              ? "Film titles are fetched in this language, and it decides which audio and subtitle tracks count as yours. Written like en-GB or fr-FR."
              : "Write it as a language and country, like en-GB or fr-FR."
          }
        >
          <input
            className={`input input--short${languageOk ? "" : " input--bad"}`}
            value={language}
            onChange={(e) => setLanguage(e.target.value)}
            onBlur={commitLanguage}
            onKeyDown={(e) => e.key === "Enter" && e.currentTarget.blur()}
            aria-label="My language"
            aria-invalid={!languageOk}
            spellCheck={false}
          />
        </Row>
        <Row
          label="Look discs up on TheDiscDB"
          help="TheDiscDB is a community record of what each title on a disc is. It helps with unhelpful disc names, TV episodes and bonus features. RoxTheRipper sends it a fingerprint of each disc, made from the sizes of its files, so TheDiscDB learns which discs you have."
        >
          <Switch label="Look discs up on TheDiscDB" checked={settings.discdb} onChange={(discdb) => save({ discdb })} />
        </Row>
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
          label="Bonus features"
          help="Rip a film's extras too, and file them beside it. With TheDiscDB on, they're sorted into featurettes, deleted scenes, trailers and so on. Ripping takes longer."
        >
          <Switch label="Bonus features" checked={settings.extras} onChange={(extras) => save({ extras })} />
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
        <Webhook />
      </Group>

      <Group title="MakeMKV">
        <Row
          label="Program"
          help={
            settings.makemkvcon_path
              ? found?.status === "ok"
                ? "Using the copy you pointed to."
                : "Nothing was found at the place you pointed to."
              : found?.status === "ok"
                ? "Found automatically."
                : "Not found. Install MakeMKV, or point RoxTheRipper at it."
          }
          path={settings.makemkvcon_path ?? found?.path}
        >
          <button type="button" className="btn btn--sm" onClick={locateMakemkv}>
            Locate…
          </button>
          {settings.makemkvcon_path && (
            <button type="button" className="btn btn--sm btn--quiet" onClick={() => save({ makemkvcon_path: null })}>
              Find it automatically
            </button>
          )}
        </Row>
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
