import { useEffect, useMemo, useState, type FormEvent } from "react";
import { Icon } from "../components/Icon";
import { FilmPicker } from "../components/FilmPicker";
import { Banner, Chip, Empty, Page, PathText, Poster, RevealButton, useAction } from "../components/ui";
import { RECONNECT_FAILED } from "../lib/copy";
import { dayLabel, jobName, plural, runtime, size } from "../lib/format";
import { normalise, search } from "../lib/fuzzy";
import { libraryVersion } from "../lib/libraryVersion";
import { useApp } from "../lib/store";
import type {
  CatalogueView,
  Details,
  DetailsView,
  FilmEntry,
  Job,
  MovieChoice,
  RefileReport,
  SeasonGaps,
  SeriesSummary,
  ShowEntry,
  VideoFile,
} from "../lib/types";

type Tab = "all" | "films" | "shows";
type Sort = "title" | "added" | "year";
/**
 * Which discs to show: any, only what came from one kind, or only what no
 * file says the kind of.
 */
type Disc = "any" | "bluray" | "dvd" | "unknown";

function fromDisc(item: Item, disc: Disc): boolean {
  return disc === "any" || (disc === "unknown" ? item.disc == null : item.disc === disc);
}

/** A film or a show, with what every list needs about it worked out once. */
type Item =
  | ({ kind: "film"; film: FilmEntry } & Common)
  | ({ kind: "show"; show: ShowEntry; gaps: SeasonGaps[] } & Common);

interface Common {
  key: string;
  title: string;
  year: number | null;
  details?: Details;
  added: number;
  bytes: number;
  identified: boolean;
  /** What it was ripped from, told from its sharpest file; null when no file says. */
  disc: "bluray" | "dvd" | null;
}

// Kept between visits: reading a big library takes a moment. `readAt` is the
// library's fingerprint when it was read, so a finished rip or an organise
// run brings a fresh read without anyone pressing Read again.
let remembered: CatalogueView | null = null;
let readAt = "";
/** Counts reads, so only the newest one updates the page. */
let readGeneration = 0;

const TMDB = "https://www.themoviedb.org";

function filesOf(entry: FilmEntry | ShowEntry): VideoFile[] {
  return "files" in entry
    ? entry.files
    : entry.seasons.flatMap((s) => s.episodes.flatMap((e) => [e.file, ...(e.copies ?? [])]));
}

function episodeCount(show: ShowEntry): number {
  return show.seasons.reduce(
    (sum, s) => sum + s.episodes.reduce((n, e) => n + e.last_episode - e.episode + 1, 0),
    0,
  );
}

/** Episodes missing from the seasons held, from the backend's reckoning. */
function gapCount(gaps: SeasonGaps[]): number {
  return gaps.reduce((n, s) => n + s.missing.length, 0);
}

function ep(n: number): string {
  return `E${String(n).padStart(2, "0")}`;
}

/** Episode numbers as short runs: "E04, E06–E24". */
function episodeRuns(numbers: number[]): string {
  const runs: [number, number][] = [];
  for (const n of [...numbers].sort((a, b) => a - b)) {
    const last = runs[runs.length - 1];
    if (last && n === last[1] + 1) last[1] = n;
    else runs.push([n, n]);
  }
  return runs.map(([a, b]) => (a === b ? ep(a) : b === a + 1 ? `${ep(a)}, ${ep(b)}` : `${ep(a)}–${ep(b)}`)).join(", ");
}

/** What a show's seasons are missing; a list from before the backend sent them is told from the gaps it read. */
function gapsOf(view: CatalogueView, show: ShowEntry): SeasonGaps[] {
  return (
    view.gaps?.[show.folder] ??
    show.seasons
      .filter((s) => s.number > 0)
      .map((s) => ({ number: s.number, held: true, aired: null, missing: s.gaps }))
  );
}

/** Every film and show as one list. Titles from TMDB win over folder names. */
function itemsOf(view: CatalogueView): Item[] {
  const common = (entry: FilmEntry | ShowEntry, key: string, details?: Details): Common => {
    const files = filesOf(entry);
    // A DVD's picture is 480 or 576 high and a Blu-ray's 1080 or more. An
    // item with both counts as the Blu-ray it can be watched as.
    // A show's videos not yet named as episodes are not among its files, so
    // the catalogue sends their tallest picture on its own.
    const loose = "files" in entry ? 0 : (entry.unrecognised_height ?? 0);
    const height = Math.max(loose, ...files.map((f) => f.height ?? 0));
    return {
      disc: height === 0 ? null : height >= 700 ? "bluray" : "dvd",
      key,
      title: details?.title ?? entry.title,
      year: entry.year ?? details?.year ?? null,
      details,
      added: Math.max(0, ...files.map((f) => f.added_unix)),
      bytes: files.reduce((n, f) => n + f.size_bytes, 0),
      identified: entry.tmdb_id != null,
    };
  };
  const films: Item[] = view.films.map((film) => ({
    kind: "film",
    film,
    ...common(film, `film:${film.folder}:${film.files[0]?.path}`, film.tmdb_id != null ? view.details[`movie:${film.tmdb_id}`] : undefined),
  }));
  const shows: Item[] = view.shows.map((show) => ({
    kind: "show",
    show,
    gaps: gapsOf(view, show),
    ...common(show, `show:${show.folder}`, show.tmdb_id != null ? view.details[`tv:${show.tmdb_id}`] : undefined),
  }));
  return [...films, ...shows];
}

function discName(disc: Disc): string {
  return disc === "dvd" ? "DVD" : disc === "bluray" ? "Blu-ray" : "Not known";
}

/** `path` is `folder` or inside it, whichever way its slashes go. */
function within(path: string, folder: string): boolean {
  const trimmed = folder.replace(/[\\/]+$/, "");
  return path === trimmed || path.startsWith(`${trimmed}/`) || path.startsWith(`${trimmed}\\`);
}

/**
 * The film or show a rip was filed as: the one holding the file it was filed
 * as, else the one whose own folder that file is in, else (for a film) the
 * one TMDB says is the same film. The library's top folders are no film's own.
 */
function itemForJob(items: Item[], job: Job, jobs: Job[], roots: string[]): Item | undefined {
  const onto = job.joined_onto ? jobs.find((other) => other.id === job.joined_onto) : undefined;
  const paths = [job.target, onto?.target, ...job.titles.map((t) => t.target)].filter((p): p is string => p != null);
  const holding = items.find((item) => paths.some((path) => filesOf(item.kind === "film" ? item.film : item.show).some((f) => f.path === path)));
  if (holding) return holding;
  const folders = (item: Item) =>
    (item.kind === "film" ? [item.film.folder] : item.show.folders).filter((f) => !roots.some((root) => within(root, f)));
  const inFolder = items.find((item) => folders(item).some((folder) => paths.some((path) => within(path, folder))));
  if (inFolder) return inFolder;
  const film = job.kind === "movie" ? job.choice?.tmdb_id : undefined;
  return film == null ? undefined : items.find((item) => item.kind === "film" && item.film.tmdb_id === film);
}

/** Sort ignoring a leading "The", "A" or "An", as the library folders do. */
function titleKey(title: string): string {
  return title.toLowerCase().replace(/^(the|a|an)\s+/, "");
}

export function Library() {
  const { backend, state, go, focusJob } = useApp();
  const loading = useAction();
  const reconnecting = useAction();
  const [stillAway, setStillAway] = useState(false);
  const [view, setView] = useState<CatalogueView | null>(remembered);
  const [filling, setFilling] = useState(false);
  const [tab, setTab] = useState<Tab>("all");
  const [sort, setSort] = useState<Sort>("title");
  const [disc, setDisc] = useState<Disc>("any");
  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<string | null>(null);
  // Opened from History for a rip: the rip whose title is still to be found and shown.
  const [finding, setFinding] = useState<string | null>(focusJob);
  // Whether the page reads the library again on opening, so a title not in the list it remembers may yet turn up.
  const [readsOnOpening] = useState(
    () =>
      !remembered ||
      readAt !== libraryVersion(state) ||
      (remembered.behind && !state.jobs.some((job) => job.state === "moving")),
  );
  const [readHere, setReadHere] = useState(false);

  const version = libraryVersion(state);

  const load = () =>
    void loading.run(async () => {
      // Whatever the last reconnect came to, this read says how things are now.
      setStillAway(false);
      readAt = version;
      // A newer read (something landed in the library meanwhile) takes
      // over: this one stops showing results and filling in posters.
      const mine = ++readGeneration;
      const current = () => mine === readGeneration;
      // The library as last read goes up at once: the folders can take
      // minutes to answer when they are on a share that is busy.
      if (!remembered) {
        const last = await backend.libraryRemembered().catch(() => null);
        if (last && current() && !remembered) {
          remembered = last;
          setView(last);
        }
      }
      let next = await backend.libraryCatalogue();
      if (!current()) return;
      remembered = next;
      setView(next);
      setReadHere(true);
      // Posters and overviews arrive in batches after the list is shown.
      setFilling(next.missing > 0);
      try {
        while (next.missing > 0 && current()) {
          const got = await backend.libraryFillDetails();
          if (!current()) return;
          next = { ...next, ...got };
          remembered = next;
          setView(next);
        }
      } catch {
        // Offline or no key: the list still works without posters.
      } finally {
        if (current()) setFilling(false);
      }
    });

  // A refile's outcome, kept here because the item it was about is gone
  // from the list once its folder has a new name.
  const [notice, setNotice] = useState<string | null>(null);
  const changed = (message: string) => {
    setNotice(message);
    setSelected(null);
    load();
  };

  // Read on first visit, and again whenever something lands in (or leaves)
  // the library folders: on opening the page, or while it is open.
  // A list shown while a rip was being copied in is the one from before,
  // so it is read again when the copy ends, however it ended.
  const moving = state.jobs.some((job) => job.state === "moving");
  useEffect(() => {
    if (!remembered || readAt !== version || (remembered.behind && !moving)) load();
  }, [version, moving]); // eslint-disable-line react-hooks/exhaustive-deps

  const all = useMemo(() => (view ? itemsOf(view) : []), [view]);
  const needle = normalise(query);
  // How well each item fits the search, allowing for typos; items missing
  // from the map do not match.
  const scores = useMemo(() => {
    const found = search(needle, all, (item) => [
      item.title,
      item.kind === "film" ? item.film.title : item.show.title,
    ]);
    return new Map([...found].map(([item, score]) => [item.key, score]));
  }, [all, needle]);
  const shown = useMemo(() => {
    const list = all.filter(
      (item) =>
        (tab === "all" || (tab === "films") === (item.kind === "film")) &&
        fromDisc(item, disc) &&
        scores.has(item.key),
    );
    const order =
      sort === "added"
        ? (a: Item, b: Item) => b.added - a.added
        : sort === "year"
          ? (a: Item, b: Item) => (b.year ?? 0) - (a.year ?? 0)
          : (a: Item, b: Item) => titleKey(a.title).localeCompare(titleKey(b.title));
    // While searching, titles as typed come before ones found despite a typo.
    return list.sort((a, b) => (scores.get(a.key) ?? 0) - (scores.get(b.key) ?? 0) || order(a, b));
  }, [all, tab, disc, scores, sort]);

  const current = all.find((item) => item.key === selected);

  // One title's details fetched again: the rest of the page keeps up.
  const gotDetails = (got: DetailsView) =>
    setView((was) => {
      if (!was) return was;
      const next = { ...was, details: got.details, missing: got.missing, gaps: { ...was.gaps, ...got.gaps } };
      remembered = next;
      return next;
    });

  // A rip opened from History: select its title once the list has it, or say
  // why not once the list is as fresh as it will get. A reading that failed
  // ends the search too, so a later one doesn't jump to the title unasked.
  useEffect(() => {
    if (!finding) return;
    const job = state.jobs.find((j) => j.id === finding);
    const roots = [state.settings.movies_dir, state.settings.shows_dir].filter(Boolean);
    const item = view && job && itemForJob(all, job, state.jobs, roots);
    if (item) {
      setTab("all");
      setDisc("any");
      setQuery("");
      setSelected(item.key);
      setFinding(null);
      return;
    }
    if (loading.busy) return;
    const name = job ? jobName(job) : "That rip";
    if (readsOnOpening && !readHere) {
      // Not read yet, or the reading failed: only a failure is the end of it.
      if (!loading.error) return;
      setNotice(`${name} can't be shown, because your library couldn't be read just now.`);
      setFinding(null);
      return;
    }
    if (!view) return;
    setNotice(`${name} isn't in the library as it was read just now. It may have been moved or renamed since it was filed.`);
    setFinding(null);
  }, [finding, view, all, loading.busy, loading.error, readHere]); // eslint-disable-line react-hooks/exhaustive-deps

  // Bring a title chosen from History into view.
  useEffect(() => {
    if (selected && focusJob) document.querySelector(".libcard--on")?.scrollIntoView({ block: "nearest" });
  }, [selected]); // eslint-disable-line react-hooks/exhaustive-deps

  // Arrow keys step through the titles on screen; Esc clears the selection.
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.target instanceof HTMLInputElement || event.target instanceof HTMLSelectElement) return;
      if (event.key === "Escape" && selected) {
        setSelected(null);
      } else if ((event.key === "ArrowRight" || event.key === "ArrowLeft") && shown.length > 0) {
        const at = shown.findIndex((item) => item.key === selected);
        const by = event.key === "ArrowRight" ? 1 : -1;
        const next = at < 0 ? 0 : Math.min(shown.length - 1, Math.max(0, at + by));
        setSelected(shown[next]?.key ?? null);
      } else {
        return;
      }
      event.preventDefault();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [selected, shown]);

  const refresh = (
    <button type="button" className="btn btn--quiet" disabled={loading.busy} onClick={load}>
      <Icon name="refresh" size={14} />
      {loading.busy ? "Reading…" : "Read again"}
    </button>
  );

  if (!view) {
    return (
      <Page title="Library" actions={refresh}>
        {loading.error ? (
          <>
            <Banner tone="err">{loading.error}</Banner>
            {notice && <Banner tone="info">{notice}</Banner>}
          </>
        ) : (
          <div className="reading">
            <div className="spinner" aria-hidden="true" />
            <h2>Reading your library</h2>
          </div>
        )}
      </Page>
    );
  }

  // Counts follow the search, so each tab says how many it would show.
  const matching = all.filter((item) => scores.has(item.key) && fromDisc(item, disc));
  // What no file says the disc of: files of a kind that isn't read (.avi,
  // .ts), and everything in a list kept from before heights were read.
  const unknown = all.filter((item) => item.disc == null).length;
  const stillReading = loading.busy || view.behind === true;
  const films = matching.filter((i) => i.kind === "film").length;
  const shows = matching.length - films;

  return (
    <Page
      title="Library"
      actions={refresh}
      paneOpen={current != null}
      pane={
        all.length === 0 ? null : current ? (
          <>
            <button
              type="button"
              className="btn btn--quiet btn--sm pane__close"
              aria-label="Close"
              onClick={() => setSelected(null)}
            >
              <Icon name="x" size={14} />
            </button>
            {current.kind === "film" ? (
              <FilmDetail
                key={current.key}
                item={current}
                film={current.film}
                onChanged={changed}
                onDetails={gotDetails}
              />
            ) : (
              <ShowDetail
                key={current.key}
                item={current}
                show={current.show}
                onChanged={changed}
                onDetails={gotDetails}
              />
            )}
          </>
        ) : (
          <Overview all={all} filling={filling} missing={view.missing} onPick={setSelected} />
        )
      }
    >
      {view.behind && moving && !loading.busy && (
        <Banner tone="info">
          A rip is being copied into your library, so this is the list from before it started. It's read again when
          the copy is in.
        </Banner>
      )}
      {view.unavailable.length > 0 && (
        <Banner
          tone="warn"
          action={
            <button
              type="button"
              className="btn btn--sm"
              disabled={reconnecting.busy || loading.busy}
              onClick={() =>
                void reconnecting.run(async () => {
                  setStillAway(false);
                  const back = await backend.reconnectLibraries();
                  // Each folder on its own: the films may be on the share and the TV folder not.
                  const reached = (path: string) =>
                    (path === state.settings.movies_dir && back.movies) ||
                    (path === state.settings.shows_dir && back.shows);
                  const away = view.unavailable.filter((path) => !reached(path));
                  if (away.length < view.unavailable.length) load();
                  if (away.length > 0) setStillAway(true);
                })
              }
            >
              {reconnecting.busy ? "Reconnecting…" : "Reconnect"}
            </button>
          }
        >
          {stillAway
            ? RECONNECT_FAILED
            : `Can't read ${view.unavailable.length === 1 ? "this folder" : "these folders"}. Is the drive or network share connected?`}
          <ul className="banner__paths">
            {view.unavailable.map((p) => (
              <li key={p}>
                <PathText path={p} />
              </li>
            ))}
          </ul>
        </Banner>
      )}

      {all.length === 0 ? (
        <Empty icon="film" title="Nothing in your library yet">
          Rip a disc, or file rips you already have with{" "}
          <button type="button" className="link" onClick={() => go("organise")}>
            Organise a folder
          </button>
          .
        </Empty>
      ) : (
        <div className="library">
          <div className="library__main">
            <div className="libbar">
              <div className="segmented" role="tablist">
                {(
                  [
                    ["all", "All", matching.length],
                    ["films", "Films", films],
                    ["shows", "Shows", shows],
                  ] as const
                ).map(([t, label, count]) => (
                  <button
                    key={t}
                    type="button"
                    role="tab"
                    aria-selected={tab === t}
                    className={tab === t ? "segmented--on" : undefined}
                    onClick={() => setTab(t)}
                  >
                    {label}{" "}
                    {/* As wide as the whole library's count, so the tabs and the
                        search box beside them hold still while the counts change. */}
                    <span className="muted libbar__count" style={{ minWidth: `${String(all.length).length}ch` }}>
                      {count}
                    </span>
                  </button>
                ))}
              </div>
              <div className="segmented" role="group" aria-label="Ripped from">
                {(
                  [
                    ["any", "Any disc"],
                    ["bluray", "Blu-ray"],
                    ["dvd", "DVD"],
                    // Only there when something is, so the three add up to All.
                    ...(unknown > 0 || disc === "unknown" ? ([["unknown", "Not known"]] as const) : []),
                  ] as const
                ).map(([d, label]) => (
                  <button
                    key={d}
                    type="button"
                    aria-pressed={disc === d}
                    className={disc === d ? "segmented--on" : undefined}
                    onClick={() => setDisc(d)}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <div className="search libbar__search">
                <Icon name="search" size={15} />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder="Search films and shows"
                  aria-label="Search the library"
                  spellCheck={false}
                />
              </div>
              <select
                className="select libbar__sort"
                value={sort}
                onChange={(e) => setSort(e.target.value as Sort)}
                aria-label="Sort by"
              >
                <option value="title">A to Z</option>
                <option value="added">Recently added</option>
                <option value="year">Year</option>
              </select>
            </div>

            {shown.length === 0 ? (
              <p className="muted">
                {query.trim()
                  ? `Nothing matches “${query}”${disc === "any" ? "" : ` under ${discName(disc)}`}.`
                  : disc === "unknown"
                    ? "Everything here says what disc it came from."
                    : unknown === 0
                      ? `Nothing here came from ${disc === "dvd" ? "a DVD" : "a Blu-ray"}.`
                      : stillReading
                        ? `Nothing found from ${disc === "dvd" ? "a DVD" : "a Blu-ray"} so far. Your library is still being read, and ${plural(unknown, "title")} ${unknown === 1 ? "hasn't" : "haven't"} been looked at yet.`
                        : `Nothing here is known to be from ${disc === "dvd" ? "a DVD" : "a Blu-ray"}. ${plural(unknown, "title")} under Not known ${unknown === 1 ? "doesn't" : "don't"} say.`}
              </p>
            ) : (
              <ul className="films library__grid">
                {shown.map((item) => (
                  <li key={item.key}>
                    <Card
                      item={item}
                      on={item.key === selected}
                      showKind={tab === "all"}
                      onClick={() => setSelected(item.key === selected ? null : item.key)}
                    />
                  </li>
                ))}
              </ul>
            )}
          </div>

        </div>
      )}
      {loading.error && <Banner tone="err">{loading.error}</Banner>}
      {notice && <Banner tone="info">{notice}</Banner>}
      {!state.settings.tmdb_credential && <Banner tone="info">Add a TMDB key in Setup to see posters.</Banner>}
    </Page>
  );
}

function Card({
  item,
  on,
  showKind,
  onClick,
}: {
  item: Item;
  on: boolean;
  showKind: boolean;
  onClick: () => void;
}) {
  const facts =
    item.kind === "film"
      ? [item.year, runtime(item.film.files[0]?.duration_secs)]
      : [
          item.year,
          episodeCount(item.show) > 0 || item.show.unrecognised === 0
            ? plural(episodeCount(item.show), "episode")
            : plural(item.show.unrecognised, "video"),
        ];
  const flag = !item.identified
    ? "Not identified"
    : item.kind === "show" && gapCount(item.gaps) > 0
      ? `Missing ${gapCount(item.gaps)}`
      : null;
  // Exactly two lines of text under every poster; anything else is a badge
  // on the poster, so every card is the same height.
  return (
    <button
      type="button"
      className={`libcard${on ? " libcard--on" : ""}`}
      aria-pressed={on}
      title={item.title}
      onClick={onClick}
    >
      <span className="libcard__art">
        <Poster path={item.details?.poster_path ?? null} title={item.title} size="md" />
        {showKind && item.kind === "show" && <span className="libcard__badge">TV</span>}
        {flag && <span className="libcard__badge libcard__badge--warn">{flag}</span>}
      </span>
      <span className="libcard__title">{item.title}</span>
      <span className="libcard__facts">{facts.filter(Boolean).join(" · ") || "\u00a0"}</span>
    </button>
  );
}

/** What the details column shows with nothing selected. */
function Overview({
  all,
  filling,
  missing,
  onPick,
}: {
  all: Item[];
  filling: boolean;
  missing: number;
  onPick: (key: string) => void;
}) {
  const films = all.filter((i) => i.kind === "film");
  const shows = all.filter((i): i is Extract<Item, { kind: "show" }> => i.kind === "show");
  const recent = [...all].sort((a, b) => b.added - a.added).slice(0, 5);
  const unidentified = all.filter((i) => !i.identified);
  const gappy = shows.filter((i) => gapCount(i.gaps) > 0);

  const row = (item: Item, note: string) => (
    <li key={item.key}>
      <button type="button" className="overview__row" onClick={() => onPick(item.key)}>
        <Poster path={item.details?.poster_path ?? null} title={item.title} size="sm" />
        <span className="overview__name">{item.title}</span>
        <span className="muted overview__note">{note}</span>
      </button>
    </li>
  );

  return (
    <div className="overview">
      <h2>Your library</h2>
      <dl className="facts">
        <dt>Films</dt>
        <dd>{films.length}</dd>
        <dt>Shows</dt>
        <dd>
          {shows.length}
          {shows.length > 0 && (
            <span className="muted"> · {plural(shows.reduce((n, s) => n + episodeCount(s.show), 0), "episode")}</span>
          )}
        </dd>
        <dt>Size</dt>
        <dd>{size(all.reduce((n, i) => n + i.bytes, 0))}</dd>
      </dl>
      {filling && <p className="muted overview__note">Fetching posters and details: {missing} to go…</p>}

      {recent.length > 0 && (
        <section>
          <h3>Recently added</h3>
          <ul className="overview__list">{recent.map((item) => row(item, dayLabel(item.added)))}</ul>
        </section>
      )}

      {(unidentified.length > 0 || gappy.length > 0) && (
        <section>
          <h3>Needs attention</h3>
          <ul className="overview__list">
            {unidentified.map((item) => row(item, "Not identified"))}
            {gappy.map((item) => row(item, `missing ${plural(gapCount(item.gaps), "episode")}`))}
          </ul>
        </section>
      )}
      <p className="muted overview__hint">Select a title to see its details. ← → step through them.</p>
    </div>
  );
}

type OnDetails = (got: DetailsView) => void;

function DetailHead({
  item,
  tmdbUrl,
  detailsKey,
  onDetails,
}: {
  item: Item;
  tmdbUrl: string | null;
  /** Where TMDB keeps this title's details (`movie:<id>`, `tv:<id>`); null when it isn't identified. */
  detailsKey: string | null;
  onDetails: OnDetails;
}) {
  const { backend } = useApp();
  const refreshing = useAction();
  const [refreshed, setRefreshed] = useState(false);
  const refresh = () =>
    void refreshing.run(async () => {
      if (!detailsKey) return;
      setRefreshed(false);
      onDetails(await backend.libraryRefreshDetails(detailsKey));
      setRefreshed(true);
    });
  return (
    <header className="inspector__head">
      <Poster path={item.details?.poster_path ?? null} title={item.title} size="lg" />
      <div>
        <span className="filmcard__kind">{item.kind === "film" ? "Film" : "Show"}</span>
        <h2>
          {item.title}
          {item.year ? <span className="muted"> ({item.year})</span> : null}
        </h2>
        <div className="libdetail__links">
          {tmdbUrl && (
            <button type="button" className="link" onClick={() => void backend.openUrl(tmdbUrl)}>
              On TMDB
              <Icon name="external" size={12} />
            </button>
          )}
          {detailsKey && (
            <button type="button" className="link" disabled={refreshing.busy} onClick={refresh}>
              {refreshing.busy ? "Refreshing…" : "Refresh details"}
            </button>
          )}
        </div>
        <p className="muted libdetail__note" role="status">
          {refreshed ? "Details refreshed from TMDB." : ""}
        </p>
        {refreshing.error && <p className="review__error">{refreshing.error}</p>}
      </div>
    </header>
  );
}

function FilmDetail({
  item,
  film,
  onChanged,
  onDetails,
}: {
  item: Item;
  film: FilmEntry;
  onChanged: (message: string) => void;
  onDetails: OnDetails;
}) {
  const main = film.files[0];
  const listed = item.details?.runtime_mins;
  return (
    <div className="inspector__body">
      <DetailHead
        item={item}
        tmdbUrl={film.tmdb_id ? `${TMDB}/movie/${film.tmdb_id}` : null}
        detailsKey={film.tmdb_id != null ? `movie:${film.tmdb_id}` : null}
        onDetails={onDetails}
      />
      {item.details?.overview && <p className="libdetail__overview">{item.details.overview}</p>}
      {!item.identified && <Banner tone="warn">Not identified. Use Organise a folder on it to name it.</Banner>}
      <dl className="facts">
        <dt>Length</dt>
        <dd>
          {runtime(main?.duration_secs)}
          {listed ? <span className="muted"> · TMDB lists {listed} min</span> : null}
        </dd>
        <dt>Size</dt>
        <dd>{size(item.bytes)}</dd>
        {main && (
          <>
            <dt>Added</dt>
            <dd>{dayLabel(main.added_unix)}</dd>
          </>
        )}
        {film.files.length > 1 && (
          <>
            <dt>Versions</dt>
            <dd>{film.files.length}</dd>
          </>
        )}
        {film.extras > 0 && (
          <>
            <dt>Extras</dt>
            <dd>{film.extras}</dd>
          </>
        )}
      </dl>
      {film.files.map((f) => (
        <div className="libdetail__file" key={f.path}>
          <PathText path={f.path} />
        </div>
      ))}
      <RevealButton path={main?.path ?? film.folder} />
      <ChangeFilm film={film} onChanged={onChanged} />
    </div>
  );
}

/**
 * Seasons with nothing in the library. With TMDB's season list, every
 * numbered season it knows of that has begun to air; without it, only those
 * between the first and last held.
 */
function absentSeasons(show: ShowEntry, sizes: Map<number, number>, gaps: SeasonGaps[]): number[] {
  const held = new Set(show.seasons.map((s) => s.number));
  if (sizes.size > 0) return gaps.filter((g) => !g.held).map((g) => g.number);
  const numbered = [...held].filter((n) => n > 0);
  if (numbered.length === 0) return [];
  const [first, last] = [Math.min(...numbered), Math.max(...numbered)];
  return Array.from({ length: last - first + 1 }, (_, i) => first + i).filter((n) => !held.has(n));
}

function ShowDetail({
  item,
  show,
  onChanged,
  onDetails,
}: {
  item: Item;
  show: ShowEntry;
  onChanged: (message: string) => void;
  onDetails: OnDetails;
}) {
  const sizes = new Map(item.details?.season_sizes ?? []);
  const gaps = item.kind === "show" ? item.gaps : [];
  const absent = absentSeasons(show, sizes, gaps);
  const listed = [
    ...show.seasons.map((season) => ({ number: season.number, season })),
    ...absent.map((number) => ({ number, season: null })),
  ].sort((a, b) => a.number - b.number);
  const doubled = show.seasons.reduce((n, s) => n + s.episodes.filter((e) => e.copies?.length).length, 0);
  return (
    <div className="inspector__body">
      <DetailHead
        item={item}
        tmdbUrl={show.tmdb_id ? `${TMDB}/tv/${show.tmdb_id}` : null}
        detailsKey={show.tmdb_id != null ? `tv:${show.tmdb_id}` : null}
        onDetails={onDetails}
      />
      {item.details?.overview && <p className="libdetail__overview">{item.details.overview}</p>}
      {show.folders.length > 1 && (
        <Banner tone="warn">
          This show is in {show.folders.length} folders, and your media server may list each one as a separate show. Move the
          episodes into one folder to keep them together.
        </Banner>
      )}
      {listed.length > 0 && (
        <ul className="seasons">
          {listed.map(({ number, season }) => {
            const name = number === 0 ? "Specials" : `Season ${number}`;
            const total = sizes.get(number);
            if (!season) {
              return (
                <li key={number}>
                  <div className="seasons__head">
                    <strong className="muted">{name}</strong>
                    <Chip tone="warn">{total ? `none of ${total} episodes` : "none"}</Chip>
                  </div>
                </li>
              );
            }
            const held = season.episodes.reduce((n, e) => n + e.last_episode - e.episode + 1, 0);
            const missing = gaps.find((g) => g.number === number)?.missing ?? (number === 0 ? [] : season.gaps);
            return (
              <li key={number}>
                <div className="seasons__head">
                  <strong>{name}</strong>
                  <span className="muted">{total ? `${held} of ${total} episodes` : plural(held, "episode")}</span>
                  {missing.length > 0 && <Chip tone="warn">missing {episodeRuns(missing)}</Chip>}
                </div>
                <div className="seasons__eps">
                  {season.episodes.map((e) => {
                    const copies = e.copies?.length ?? 0;
                    return (
                      <span
                        key={`${e.episode}-${e.last_episode}`}
                        className={`seasons__ep${copies ? " seasons__ep--twice" : ""}`}
                        title={
                          copies
                            ? [e.file, ...(e.copies ?? [])].map((f) => f.path).join("\n")
                            : runtime(e.file.duration_secs)
                        }
                      >
                        {ep(e.episode)}
                        {e.last_episode > e.episode ? `–${ep(e.last_episode)}` : ""}
                        {copies ? ` ×${copies + 1}` : ""}
                      </span>
                    );
                  })}
                </div>
              </li>
            );
          })}
        </ul>
      )}
      {doubled > 0 && (
        <p className="muted libdetail__note">
          {plural(doubled, "episode")} {doubled === 1 ? "is" : "are"} here more than once (marked ×2). Hover one to
          see where the copies are.
        </p>
      )}
      {show.unrecognised > 0 && (
        <p className="muted libdetail__note">
          {plural(show.unrecognised, "video")} {show.unrecognised === 1 ? "isn't" : "aren't"} named as an episode
          (like S01E02), so {show.unrecognised === 1 ? "it isn't" : "they aren't"} counted. Organise a folder can name
          {show.unrecognised === 1 ? " it" : " them"}.
        </p>
      )}
      <dl className="facts">
        <dt>Size</dt>
        <dd>{size(item.bytes)}</dd>
      </dl>
      {show.folders.length > 1 ? (
        show.folders.map((folder) => (
          <div className="libdetail__folder" key={folder}>
            <PathText path={folder} />
            <RevealButton path={folder} />
          </div>
        ))
      ) : (
        <RevealButton path={show.folder} />
      )}
      <ChangeSeries show={show} onChanged={onChanged} />
    </div>
  );
}

/** What a refile did, in a sentence. */
function refiled(report: RefileReport, loose: boolean): string {
  const moved = plural(report.moved.length, "file");
  const folder = report.new_folder.split("/").pop() ?? report.new_folder;
  if (loose && report.moved.length > 0 && report.left.length === 0) {
    return report.into_existing
      ? `Done: moved into ${folder}, the folder that film already has.`
      : `Done: moved into a new folder, ${folder}.`;
  }
  if (report.left.length === 0) return `Done: ${moved} moved.`;
  return `${moved} moved; ${plural(report.left.length, "file")} couldn't be, because something is already there under the new name. Nothing was replaced.`;
}

/**
 * Put a film filed under the wrong name right: pick the film it really is,
 * and its folder and every file in it take that film's name.
 */
function ChangeFilm({ film, onChanged }: { film: FilmEntry; onChanged: (message: string) => void }) {
  const { backend, state } = useApp();
  const action = useAction();
  const [open, setOpen] = useState(false);
  const [picked, setPicked] = useState<MovieChoice | null>(null);
  // A film loose at the top of the films folder, with no folder of its own.
  const loose = film.folder === state.settings.movies_dir ? film.files[0]?.path : undefined;
  if (!open) {
    return (
      <button type="button" className="btn btn--sm btn--quiet libdetail__change" onClick={() => setOpen(true)}>
        Wrong film? Change it
      </button>
    );
  }
  const apply = () =>
    void action.run(async () => {
      if (!picked) return;
      const report = await backend.refileFilm(film.folder, picked, loose);
      onChanged(refiled(report, !!loose));
    });
  return (
    <section className="libdetail__changer">
      <h3>Which film is it really?</h3>
      <FilmPicker candidates={[]} initialQuery={film.title} picked={picked} onPick={setPicked} limit={6} />
      {picked &&
        (loose ? (
          <p className="muted">
            The file and any subtitles named after it will be moved into the folder for {picked.title}
            {picked.year ? ` (${picked.year})` : ""} in your films folder, made for it if that film doesn't have one
            yet. Nothing already in the library is replaced.
          </p>
        ) : (
          <p className="muted">
            The folder and its {plural(film.files.length + film.extras, "file")} will be renamed to{" "}
            {picked.title}
            {picked.year ? ` (${picked.year})` : ""}. Nothing already in the library is replaced.
          </p>
        ))}
      <div className="libdetail__changer-actions">
        <button type="button" className="btn btn--sm btn--primary" disabled={!picked || action.busy} onClick={apply}>
          {action.busy ? (loose ? "Moving…" : "Renaming…") : loose ? "Move" : "Rename"}
        </button>
        <button type="button" className="btn btn--sm btn--quiet" onClick={() => setOpen(false)}>
          Cancel
        </button>
      </div>
      {action.error && <p className="review__error">{action.error}</p>}
    </section>
  );
}

/**
 * Put a show filed under the wrong series right, or give its episode files
 * their names. Episodes keep their numbers either way.
 */
function ChangeSeries({ show, onChanged }: { show: ShowEntry; onChanged: (message: string) => void }) {
  const { backend } = useApp();
  const action = useAction();
  const searching = useAction();
  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState(show.title);
  const [results, setResults] = useState<SeriesSummary[] | null>(null);
  const [picked, setPicked] = useState<SeriesSummary | null>(null);

  const refile = (seriesId: number) =>
    void action.run(async () => {
      const report = await backend.refileShow(show.folders, seriesId);
      onChanged(refiled(report, false));
    });
  const search = (e: FormEvent) => {
    e.preventDefault();
    void searching.run(async () => setResults(await backend.searchSeries(query)));
  };

  return (
    <section className="libdetail__changer">
      <div className="libdetail__changer-actions">
        {show.tmdb_id != null && (
          <button
            type="button"
            className="btn btn--sm btn--quiet"
            disabled={action.busy}
            onClick={() => show.tmdb_id != null && refile(show.tmdb_id)}
            title="Rename the episode files to include each episode's name from TMDB"
          >
            Add episode names
          </button>
        )}
        {!open && (
          <button type="button" className="btn btn--sm btn--quiet" onClick={() => setOpen(true)}>
            Wrong series? Change it
          </button>
        )}
      </div>
      {open && (
        <>
          <h3>Which series is it really?</h3>
          <form className="search" onSubmit={search}>
            <input
              className="input"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              aria-label="Search TMDB for a series"
              spellCheck={false}
            />
            <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
              {searching.busy ? "Searching…" : "Search"}
            </button>
          </form>
          {results && results.length === 0 && <p className="muted">Nothing found. Try another spelling.</p>}
          {results && results.length > 0 && (
            <ul className="choices">
              {results.slice(0, 6).map((series) => (
                <li key={series.id}>
                  <label className={`choice${picked?.id === series.id ? " choice--on" : ""}`}>
                    <input
                      type="radio"
                      name={`series-${show.folder}`}
                      checked={picked?.id === series.id}
                      onChange={() => setPicked(series)}
                    />
                    <span className="choice__name">{series.name}</span>
                    <span className="choice__facts">{series.year ?? ""}</span>
                  </label>
                </li>
              ))}
            </ul>
          )}
          {picked && (
            <p className="muted">
              Every episode keeps its season and episode number and is renamed under {picked.name}
              {picked.year ? ` (${picked.year})` : ""}, with that series' episode names. Nothing already in
              the library is replaced.
            </p>
          )}
          <div className="libdetail__changer-actions">
            <button
              type="button"
              className="btn btn--sm btn--primary"
              disabled={!picked || action.busy}
              onClick={() => picked && refile(picked.id)}
            >
              {action.busy ? "Renaming…" : "Rename"}
            </button>
            <button type="button" className="btn btn--sm btn--quiet" onClick={() => setOpen(false)}>
              Cancel
            </button>
          </div>
        </>
      )}
      {action.error && <p className="review__error">{action.error}</p>}
    </section>
  );
}
