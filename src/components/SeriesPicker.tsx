import { useEffect, useState, type FormEvent } from "react";
import { useApp } from "../lib/store";
import { Icon } from "./Icon";
import { useAction } from "./ui";

/** A series as it is picked: what TMDB calls it and when it began. */
export interface SeriesPick {
  id: number;
  name: string;
  year: number | null;
}

/**
 * The series a disc's episodes belong to. A known series shows as one
 * "selected" row with a way to change it; otherwise TMDB is searched for
 * what the disc is called.
 */
export function SeriesPicker({
  picked,
  onPick,
  initialQuery,
  disabled,
}: {
  picked: SeriesPick | null;
  onPick: (series: SeriesPick | null) => void;
  initialQuery: string;
  disabled?: boolean;
}) {
  const { backend } = useApp();
  const searching = useAction();
  const [query, setQuery] = useState(picked?.name ?? initialQuery);
  const [results, setResults] = useState<SeriesPick[] | null>(null);
  const [browsing, setBrowsing] = useState(picked == null);

  const find = (text: string) => {
    if (text.trim()) void searching.run(async () => setResults(await backend.searchSeries(text.trim())));
  };
  // With no series to start from, look up what the disc is called straight away.
  useEffect(() => {
    if (picked == null) find(query);
  }, []);

  if (picked && !browsing) {
    return (
      <div className="picked">
        <span className="picked__name">
          {picked.name}
          {picked.year ? ` (${picked.year})` : ""}
        </span>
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

  const search = (event: FormEvent) => {
    event.preventDefault();
    find(query);
  };
  const listed = [...(picked && !results?.some((s) => s.id === picked.id) ? [picked] : []), ...(results ?? [])].slice(0, 6);

  return (
    <div className="picker">
      <form className="search" onSubmit={search} role="search">
        <Icon name="search" size={15} />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search TMDB for the series"
          aria-label="Search TMDB for the series"
          spellCheck={false}
        />
        <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
          {searching.busy ? "Searching…" : "Search"}
        </button>
      </form>
      {searching.error && <p className="review__error">{searching.error}</p>}
      {results && results.length === 0 && <p className="muted">Nothing found. Try another spelling.</p>}
      {listed.length > 0 && (
        <ul className="choices">
          {listed.map((s) => (
            <li key={s.id}>
              <button
                type="button"
                className={`choice choice--button${picked?.id === s.id ? " choice--on" : ""}`}
                disabled={disabled}
                onClick={() => {
                  setBrowsing(false);
                  onPick({ id: s.id, name: s.name, year: s.year });
                }}
              >
                <span className="choice__name">{s.name}</span>
                <span className="choice__facts">{s.year ?? ""}</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
