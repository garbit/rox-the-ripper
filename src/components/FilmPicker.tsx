import { useState, type FormEvent } from "react";
import { filmName, runtime } from "../lib/format";
import { useApp } from "../lib/store";
import type { MovieCandidate, MovieChoice, MovieSummary } from "../lib/types";
import { Icon } from "./Icon";
import type { SeriesPick } from "./SeriesPicker";
import { Banner, Poster, useAction } from "./ui";

export function toChoice(movie: MovieSummary): MovieChoice {
  return { tmdb_id: movie.id, title: movie.title, year: movie.year, poster_path: movie.poster_path };
}

/** How well a suggestion fits, in words a person would use. */
function fit(candidate: MovieCandidate): { label: string; tone: "ok" | "warn" | "muted" } {
  if (candidate.score >= 0.8) return { label: "Strong match", tone: "ok" };
  if (candidate.score >= 0.6) return { label: "Possible", tone: "warn" };
  return { label: "Unlikely", tone: "muted" };
}

/** A running time in minutes, as `1h 57m`, when known. */
function length(mins: number | null | undefined): string | null {
  return mins ? runtime(mins * 60) : null;
}

function lengthNote(candidate: MovieCandidate): string | null {
  const delta = candidate.runtime_delta_mins;
  if (delta == null) return null;
  if (delta < 1.5) return "Same length as the disc";
  return `${Math.round(delta)} min off the disc's length`;
}

/**
 * Suggestions for a disc, plus a search of TMDB, as cards to pick from.
 * Picking a card commits to it: the list folds away into one "selected" row
 * with a way to change it.
 */
export function FilmPicker({
  candidates,
  initialQuery,
  picked,
  onPick,
  limit,
  disabled,
  autoFocus,
  emptyHint,
  onSeries,
}: {
  candidates: MovieCandidate[];
  initialQuery: string;
  picked: MovieChoice | null;
  onPick: (choice: MovieChoice | null) => void;
  /** Show at most this many cards. */
  limit?: number;
  disabled?: boolean;
  /** Put the cursor in the search box: for when searching is the only way on. */
  autoFocus?: boolean;
  /** What to say when there are no suggestions and nothing has been searched yet. */
  emptyHint?: string;
  /**
   * Where the disc may turn out to be TV: a search also lists the series
   * under that name, and choosing one is handed over here.
   */
  onSeries?: (series: SeriesPick) => void;
}) {
  const { backend } = useApp();
  const searching = useAction();
  const [query, setQuery] = useState(initialQuery);
  const [results, setResults] = useState<MovieSummary[] | null>(null);
  const [series, setSeries] = useState<SeriesPick[]>([]);
  const [browsing, setBrowsing] = useState(false);

  if (picked && !browsing) {
    return (
      <div className="picked">
        <Poster path={picked.poster_path} title={picked.title} size="sm" />
        <span className="picked__name">{filmName(picked)}</span>
        <span className="picked__tick">
          <Icon name="check" size={13} />
          Selected
        </span>
        <button type="button" className="btn btn--sm" disabled={disabled} onClick={() => setBrowsing(true)}>
          Change
        </button>
      </div>
    );
  }
  const pick = (choice: MovieChoice | null) => {
    setBrowsing(false);
    onPick(choice);
  };

  const search = (event: FormEvent) => {
    event.preventDefault();
    const text = query.trim();
    if (!text) return;
    void searching.run(async () => {
      // The series are an extra: the films still show if that search fails.
      const [films, shows] = await Promise.all([
        backend.searchMovies(text),
        onSeries ? backend.searchSeries(text).catch(() => []) : [],
      ]);
      setResults(films);
      setSeries(shows.slice(0, 4).map((s) => ({ id: s.id, name: s.name, year: s.year })));
    });
  };

  const films: { movie: MovieSummary; candidate?: MovieCandidate }[] = (
    results != null
      ? results.map((movie) => ({ movie }))
      : candidates.map((candidate) => ({ movie: candidate.movie, candidate }))
  ).slice(0, limit);

  return (
    <div className="picker">
      <form className="search" onSubmit={search} role="search">
        <Icon name="search" size={15} />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="A title, with its year if you like, or a TMDB link"
          aria-label="Search TMDB by title"
          spellCheck={false}
          autoFocus={autoFocus}
        />
        <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
          {searching.busy ? "Searching…" : "Search"}
        </button>
        {results != null && candidates.length > 0 && (
          <button
            type="button"
            className="link"
            onClick={() => {
              setResults(null);
              setSeries([]);
            }}
          >
            Suggestions
          </button>
        )}
      </form>
      {searching.error && <Banner tone="err">{searching.error}</Banner>}

      {onSeries && series.length > 0 && (
        <div className="picker__series">
          <p className="muted">Not a film? TV series under that name:</p>
          <ul className="choices">
            {series.map((s) => (
              <li key={s.id}>
                <button
                  type="button"
                  className="choice choice--button"
                  disabled={disabled}
                  title="Treat this disc as TV episodes of this series"
                  onClick={() => onSeries(s)}
                >
                  <span className="choice__name">{s.name}</span>
                  <span className="choice__facts">{[s.year, "TV series"].filter(Boolean).join(" · ")}</span>
                </button>
              </li>
            ))}
          </ul>
        </div>
      )}

      {films.length > 0 ? (
        <ul className="films">
          {films.map(({ movie, candidate }) => {
            const on = picked?.tmdb_id === movie.id;
            const match = candidate ? fit(candidate) : null;
            const note = candidate ? lengthNote(candidate) : null;
            return (
              <li key={movie.id}>
                <button
                  type="button"
                  className={`filmcard${on ? " filmcard--on" : ""}`}
                  aria-pressed={on}
                  disabled={disabled}
                  onClick={() => pick(on ? null : toChoice(movie))}
                >
                  <Poster path={movie.poster_path} title={movie.title} size="md" />
                  <span className="filmcard__title">{movie.title}</span>
                  <span className="filmcard__facts">
                    {[movie.year, length(candidate?.runtime_mins ?? movie.runtime_mins)]
                      .filter(Boolean)
                      .join(" · ") || "Year unknown"}
                  </span>
                  {match && <span className={`filmcard__fit filmcard__fit--${match.tone}`}>{match.label}</span>}
                  {note && <span className="filmcard__note">{note}</span>}
                  {on && (
                    <span className="filmcard__tick" aria-hidden="true">
                      <Icon name="check" size={14} />
                    </span>
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <p className="muted review__none">
          {results != null
            ? "TMDB has nothing under that title. Try a shorter or different spelling."
            : (emptyHint ?? "No suggestions. Search for the film by its title.")}
        </p>
      )}
    </div>
  );
}
