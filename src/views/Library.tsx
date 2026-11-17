import { useEffect, useMemo, useState } from "react";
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
  const [selected, setSelected] = useState<string | null>(null);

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
  const film = tab === "films" ? view.films.find((f) => f.folder + f.files[0]?.path === selected) : undefined;
  const show = tab === "shows" ? view.shows.find((s) => s.folder === selected) : undefined;
  const list = tab === "films" ? films : shows;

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
                  className={`segmented__item${tab === t ? " segmented__item--on" : ""}`}
                  onClick={() => {
                    setTab(t);
                    setSelected(null);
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

          <div className={`library${selected ? " library--detail" : ""}`}>
            {list.length === 0 ? (
              <p className="muted">Nothing matches “{query}”.</p>
            ) : (
              <ul className="films library__grid">
                {tab === "films"
                  ? films.map((f) => {
                      const key = f.folder + f.files[0]?.path;
                      const d = detailsOf(view, "movie", f.tmdb_id);
                      return (
                        <li key={key}>
                          <Card
                            on={selected === key}
                            onClick={() => setSelected(selected === key ? null : key)}
                            poster={d?.poster_path ?? null}
                            title={d?.title ?? f.title}
                            facts={[f.year ?? d?.year, runtime(f.files[0]?.duration_secs)].filter(Boolean).join(" · ")}
                            flag={f.tmdb_id == null ? "Not identified" : null}
                          />
                        </li>
                      );
                    })
                  : shows.map((s) => {
                      const d = detailsOf(view, "tv", s.tmdb_id);
                      const gaps = s.seasons.reduce((n, x) => n + x.gaps.length, 0);
                      return (
                        <li key={s.folder}>
                          <Card
                            on={selected === s.folder}
                            onClick={() => setSelected(selected === s.folder ? null : s.folder)}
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
            {film && <FilmDetail film={film} details={detailsOf(view, "movie", film.tmdb_id)} onClose={() => setSelected(null)} />}
            {show && <ShowDetail show={show} details={detailsOf(view, "tv", show.tmdb_id)} onClose={() => setSelected(null)} />}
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
  on,
  onClick,
  poster,
  title,
  facts,
  flag,
}: {
  on: boolean;
  onClick: () => void;
  poster: string | null;
  title: string;
  facts: string;
  flag: string | null;
}) {
  return (
    <button type="button" className={`filmcard${on ? " filmcard--on" : ""}`} aria-pressed={on} onClick={onClick}>
      <Poster path={poster} title={title} size="md" />
      <span className="filmcard__title">{title}</span>
      <span className="filmcard__facts">{facts}</span>
      {flag && <span className="filmcard__fit filmcard__fit--warn">{flag}</span>}
    </button>
  );
}

function DetailHead({
  poster,
  title,
  year,
  tmdbUrl,
  onClose,
}: {
  poster: string | null;
  title: string;
  year: number | null | undefined;
  tmdbUrl: string | null;
  onClose: () => void;
}) {
  const { backend } = useApp();
  return (
    <header className="libdetail__head">
      <Poster path={poster} title={title} size="lg" />
      <div>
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
      </div>
      <button type="button" className="btn btn--quiet libdetail__close" aria-label="Close" onClick={onClose}>
        <Icon name="x" size={14} />
      </button>
    </header>
  );
}

function FilmDetail({ film, details, onClose }: { film: FilmEntry; details?: Details; onClose: () => void }) {
  const main = film.files[0];
  const listed = details?.runtime_mins;
  return (
    <aside className="libdetail">
      <DetailHead
        poster={details?.poster_path ?? null}
        title={details?.title ?? film.title}
        year={film.year ?? details?.year}
        tmdbUrl={film.tmdb_id ? `${TMDB}/movie/${film.tmdb_id}` : null}
        onClose={onClose}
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
    </aside>
  );
}

function ShowDetail({ show, details, onClose }: { show: ShowEntry; details?: Details; onClose: () => void }) {
  const sizes = new Map(details?.season_sizes ?? []);
  return (
    <aside className="libdetail">
      <DetailHead
        poster={details?.poster_path ?? null}
        title={details?.title ?? show.title}
        year={show.year ?? details?.year}
        tmdbUrl={show.tmdb_id ? `${TMDB}/tv/${show.tmdb_id}` : null}
        onClose={onClose}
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
    </aside>
  );
}
