import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon } from "../components/Icon";
import { Banner, Chip, Empty, Page, PathText, Poster, RevealButton, useAction } from "../components/ui";
import { dayLabel, plural, runtime, size } from "../lib/format";
import { useApp } from "../lib/store";
import type { CatalogueView, Details, FilmEntry, ShowEntry } from "../lib/types";

type Tab = "films" | "shows";
type Sort = "title" | "added" | "year";

// Kept between visits: reading a big library takes a moment.
let remembered: CatalogueView | null = null;

const TMDB = "https://www.themoviedb.org";

function detailsOf(view: CatalogueView, kind: "movie" | "tv", id: number | null): Details | undefined {
  return id == null ? undefined : view.details[`${kind}:${id}`];
}

function addedAt(entry: FilmEntry | ShowEntry): number {
  const files = "files" in entry ? entry.files : entry.seasons.flatMap((s) => s.episodes.map((e) => e.file));
  return Math.max(0, ...files.map((f) => f.added_unix));
}

function bytesOf(entry: FilmEntry | ShowEntry): number {
  const files = "files" in entry ? entry.files : entry.seasons.flatMap((s) => s.episodes.map((e) => e.file));
  return files.reduce((sum, f) => sum + f.size_bytes, 0);
}

function episodeCount(show: ShowEntry): number {
  return show.seasons.reduce(
    (sum, s) => sum + s.episodes.reduce((n, e) => n + e.last_episode - e.episode + 1, 0),
    0,
  );
}

function ep(n: number): string {
  return `E${String(n).padStart(2, "0")}`;
}

export function Library() {
  const { backend, state, go } = useApp();
  const loading = useAction();
  const [view, setView] = useState<CatalogueView | null>(remembered);
  const [filling, setFilling] = useState(false);
  const [tab, setTab] = useState<Tab>("films");
  const [sort, setSort] = useState<Sort>("title");
  const [query, setQuery] = useState("");
  /** Index into the list on screen of the title whose sheet is open. */
  const [open, setOpen] = useState<number | null>(null);

  const load = () =>
    void loading.run(async () => {
      let next = await backend.libraryCatalogue();
      remembered = next;
      setView(next);
      // Posters and overviews arrive in batches after the list is shown.
      setFilling(next.missing > 0);
      try {
        while (next.missing > 0) {
          const [details, missing] = await backend.libraryFillDetails();
          next = { ...next, details, missing };
          remembered = next;
          setView(next);
        }
      } catch {
        // Offline or no key: the list still works without posters.
      } finally {
        setFilling(false);
      }
    });

  useEffect(() => {
    if (!remembered) load();
  }, []); // eslint-disable-line react-hooks/exhaustive-deps

  const needle = query.trim().toLowerCase();
  const films = useMemo(() => {
    if (!view) return [];
    const list = view.films.filter((f) => !needle || f.title.toLowerCase().includes(needle));
    return sortEntries(list, sort);
  }, [view, needle, sort]);
  const shows = useMemo(() => {
    if (!view) return [];
    const list = view.shows.filter((s) => !needle || s.title.toLowerCase().includes(needle));
    return sortEntries(list, sort);
  }, [view, needle, sort]);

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
          <Banner tone="err">{loading.error}</Banner>
        ) : (
          <div className="reading">
            <div className="spinner" aria-hidden="true" />
            <h2>Reading your library</h2>
          </div>
        )}
      </Page>
    );
  }

  const empty = view.films.length === 0 && view.shows.length === 0;
  const list = tab === "films" ? films : shows;
  const film = tab === "films" && open != null ? films[open] : undefined;
  const show = tab === "shows" && open != null ? shows[open] : undefined;
  const step = (by: number) => setOpen((i) => (i == null ? i : Math.min(list.length - 1, Math.max(0, i + by))));

  return (
    <Page title="Library" wide actions={refresh}>
      {view.unavailable.length > 0 && (
        <Banner tone="warn">
          Can't read {view.unavailable.length === 1 ? "this folder" : "these folders"}:{" "}
          {view.unavailable.map((p) => (
            <PathText key={p} path={p} />
          ))}
          . Is the drive or network share connected?
        </Banner>
      )}

      {empty ? (
        <Empty icon="film" title="Nothing in your library yet">
          Rip a disc, or file rips you already have with{" "}
          <button type="button" className="link" onClick={() => go("organise")}>
            Organise a folder
          </button>
          .
        </Empty>
      ) : (
        <>
          <div className="libbar">
            <div className="segmented" role="tablist">
              {(["films", "shows"] as const).map((t) => (
                <button
                  key={t}
                  type="button"
                  role="tab"
                  aria-selected={tab === t}
                  className={tab === t ? "segmented--on" : undefined}
                  onClick={() => {
                    setTab(t);
                    setOpen(null);
                  }}
                >
                  {t === "films" ? "Films" : "Shows"} <span className="muted">{(t === "films" ? view.films : view.shows).length}</span>
                </button>
              ))}
            </div>
            <div className="search libbar__search">
              <Icon name="search" size={15} />
              <input
                type="search"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={tab === "films" ? "Find a film" : "Find a show"}
                aria-label="Filter the library"
                spellCheck={false}
              />
            </div>
            <select className="select libbar__sort" value={sort} onChange={(e) => setSort(e.target.value as Sort)} aria-label="Sort by">
              <option value="title">A to Z</option>
              <option value="added">Recently added</option>
              <option value="year">Year</option>
            </select>
          </div>
          <p className="muted libsummary">
            {tab === "films"
              ? `${plural(view.films.length, "film")} · ${size(view.films.reduce((n, f) => n + bytesOf(f), 0))}`
              : `${plural(view.shows.length, "show")} · ${plural(view.shows.reduce((n, s) => n + episodeCount(s), 0), "episode")}`}
            {filling && ` · fetching posters (${view.missing} to go)`}
          </p>

          <div className="library">
            {list.length === 0 ? (
              <p className="muted">Nothing matches “{query}”.</p>
            ) : (
              <ul className="films library__grid">
                {tab === "films"
                  ? films.map((f, index) => {
                      const d = detailsOf(view, "movie", f.tmdb_id);
                      return (
                        <li key={f.folder + f.files[0]?.path}>
                          <Card
                            onClick={() => setOpen(index)}
                            poster={d?.poster_path ?? null}
                            title={d?.title ?? f.title}
                            facts={[f.year ?? d?.year, runtime(f.files[0]?.duration_secs)].filter(Boolean).join(" · ")}
                            flag={f.tmdb_id == null ? "Not identified" : null}
                          />
                        </li>
                      );
                    })
                  : shows.map((s, index) => {
                      const d = detailsOf(view, "tv", s.tmdb_id);
                      const gaps = s.seasons.reduce((n, x) => n + x.gaps.length, 0);
                      return (
                        <li key={s.folder}>
                          <Card
                            onClick={() => setOpen(index)}
                            poster={d?.poster_path ?? null}
                            title={d?.title ?? s.title}
                            facts={`${plural(s.seasons.length, "season")} · ${plural(episodeCount(s), "episode")}`}
                            flag={s.tmdb_id == null ? "Not identified" : gaps > 0 ? `${plural(gaps, "gap")}` : null}
                          />
                        </li>
                      );
                    })}
              </ul>
            )}
            {(film || show) && open != null && (
              <Sheet
                onClose={() => setOpen(null)}
                onPrev={open > 0 ? () => step(-1) : null}
                onNext={open < list.length - 1 ? () => step(1) : null}
                position={`${open + 1} of ${list.length}`}
              >
                {film && <FilmDetail key={film.folder} film={film} details={detailsOf(view, "movie", film.tmdb_id)} />}
                {show && <ShowDetail key={show.folder} show={show} details={detailsOf(view, "tv", show.tmdb_id)} />}
              </Sheet>
            )}
          </div>
        </>
      )}
      {loading.error && view && <Banner tone="err">{loading.error}</Banner>}
      {!state.settings.tmdb_credential && <Banner tone="info">Add a TMDB key in Setup to see posters.</Banner>}
    </Page>
  );
}

function sortEntries<T extends FilmEntry | ShowEntry>(list: T[], sort: Sort): T[] {
  const sorted = [...list];
  if (sort === "added") sorted.sort((a, b) => addedAt(b) - addedAt(a));
  if (sort === "year") sorted.sort((a, b) => (b.year ?? 0) - (a.year ?? 0));
  return sorted;
}

function Card({
  onClick,
  poster,
  title,
  facts,
  flag,
}: {
  onClick: () => void;
  poster: string | null;
  title: string;
  facts: string;
  flag: string | null;
}) {
  return (
    <button type="button" className="filmcard" onClick={onClick}>
      <Poster path={poster} title={title} size="md" />
      <span className="filmcard__title">{title}</span>
      <span className="filmcard__facts">{facts}</span>
      {flag && <span className="filmcard__fit filmcard__fit--warn">{flag}</span>}
    </button>
  );
}

/** A title's details over a dimmed library. Esc or a click outside closes it; arrow keys step through titles. */
function Sheet({
  children,
  onClose,
  onPrev,
  onNext,
  position,
}: {
  children: ReactNode;
  onClose: () => void;
  onPrev: (() => void) | null;
  onNext: (() => void) | null;
  position: string;
}) {
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const key = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
      else if (event.key === "ArrowLeft" && onPrev) onPrev();
      else if (event.key === "ArrowRight" && onNext) onNext();
      else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [onClose, onPrev, onNext]);
  useEffect(() => panel.current?.focus(), []);

  return (
    <div className="sheet-backdrop" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="sheet" role="dialog" aria-modal="true" ref={panel} tabIndex={-1}>
        <div className="sheet__bar">
          <button type="button" className="btn btn--quiet btn--sm" disabled={!onPrev} onClick={onPrev ?? undefined} aria-label="Previous title">
            <span className="flip"><Icon name="chevron" size={14} /></span>
          </button>
          <span className="muted sheet__pos">{position}</span>
          <button type="button" className="btn btn--quiet btn--sm" disabled={!onNext} onClick={onNext ?? undefined} aria-label="Next title">
            <Icon name="chevron" size={14} />
          </button>
          <button type="button" className="btn btn--quiet btn--sm sheet__close" aria-label="Close" onClick={onClose}>
            <Icon name="x" size={14} />
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}

function DetailHead({
  title,
  year,
  tmdbUrl,
}: {
  title: string;
  year: number | null | undefined;
  tmdbUrl: string | null;
}) {
  const { backend } = useApp();
  return (
    <header className="sheet__head">
      <h2>
        {title}
        {year ? <span className="muted"> ({year})</span> : null}
      </h2>
      {tmdbUrl && (
        <button type="button" className="link" onClick={() => void backend.openUrl(tmdbUrl)}>
          On TMDB
          <Icon name="external" size={12} />
        </button>
      )}
    </header>
  );
}

function FilmDetail({ film, details }: { film: FilmEntry; details?: Details }) {
  const main = film.files[0];
  const listed = details?.runtime_mins;
  const title = details?.title ?? film.title;
  return (
    <div className="sheet__content">
      <Poster path={details?.poster_path ?? null} title={title} size="lg" />
      <div className="sheet__body">
      <DetailHead
        title={title}
        year={film.year ?? details?.year}
        tmdbUrl={film.tmdb_id ? `${TMDB}/movie/${film.tmdb_id}` : null}
      />
      {details?.overview && <p className="libdetail__overview">{details.overview}</p>}
      {film.tmdb_id == null && (
        <Banner tone="warn">Not identified. Use Organise a folder on this folder to name it.</Banner>
      )}
      <dl className="facts">
        <dt>Length</dt>
        <dd>
          {runtime(main?.duration_secs)}
          {listed ? <span className="muted"> · TMDB lists {listed} min</span> : null}
        </dd>
        <dt>Size</dt>
        <dd>{size(film.files.reduce((n, f) => n + f.size_bytes, 0))}</dd>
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
      </div>
    </div>
  );
}

function ShowDetail({ show, details }: { show: ShowEntry; details?: Details }) {
  const sizes = new Map(details?.season_sizes ?? []);
  const title = details?.title ?? show.title;
  return (
    <div className="sheet__content">
      <Poster path={details?.poster_path ?? null} title={title} size="lg" />
      <div className="sheet__body">
      <DetailHead
        title={title}
        year={show.year ?? details?.year}
        tmdbUrl={show.tmdb_id ? `${TMDB}/tv/${show.tmdb_id}` : null}
      />
      {details?.overview && <p className="libdetail__overview">{details.overview}</p>}
      <ul className="seasons">
        {show.seasons.map((season) => {
          const held = season.episodes.reduce((n, e) => n + e.last_episode - e.episode + 1, 0);
          const total = sizes.get(season.number);
          return (
            <li key={season.number}>
              <div className="seasons__head">
                <strong>{season.number === 0 ? "Specials" : `Season ${season.number}`}</strong>
                <span className="muted">
                  {total ? `${held} of ${total} episodes` : plural(held, "episode")}
                </span>
                {season.gaps.length > 0 && (
                  <Chip tone="warn">missing {season.gaps.map(ep).join(", ")}</Chip>
                )}
              </div>
              <div className="seasons__eps">
                {season.episodes.map((e) => (
                  <span key={e.episode} className="seasons__ep" title={runtime(e.file.duration_secs)}>
                    {ep(e.episode)}
                    {e.last_episode > e.episode ? `–${ep(e.last_episode)}` : ""}
                  </span>
                ))}
              </div>
            </li>
          );
        })}
      </ul>
      <RevealButton path={show.folder} />
      </div>
    </div>
  );
}
