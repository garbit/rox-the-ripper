import { useEffect, useState, type FormEvent } from "react";
import { Icon } from "../components/Icon";
import { Banner, ConfirmButton, Empty, Page, PathText, Poster, RevealButton, useAction } from "../components/ui";
import { reviewExplanation, reviewHeadline } from "../lib/copy";
import { dayLabel, filmName, jobName, plural, runtime, size, timeOfDay } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { Job, MovieCandidate, MovieChoice, MovieSummary } from "../lib/types";

export function Review() {
  const { state, focusJob } = useApp();
  const queue = reviewQueue(state.jobs);
  const [selectedId, setSelectedId] = useState<string | null>(focusJob);
  useEffect(() => {
    if (focusJob) setSelectedId(focusJob);
  }, [focusJob]);

  const selected = queue.find((job) => job.id === selectedId) ?? queue[0];

  if (!selected) {
    return (
      <Page title="Needs review">
        <Empty icon="inbox" title="Nothing needs a look">
          When Rox can't name a disc with confidence, it rips it anyway and parks it here, so a stack of
          discs never stalls on one awkward label.
        </Empty>
      </Page>
    );
  }

  return (
    <Page title="Needs review" wide>
      <div className="review">
        <ul className="review__list" aria-label="Rips waiting for review">
          {queue.map((job) => (
            <li key={job.id}>
              <button
                type="button"
                className={`review__item${job.id === selected.id ? " review__item--current" : ""}`}
                aria-current={job.id === selected.id ? "true" : undefined}
                onClick={() => setSelectedId(job.id)}
              >
                <span className="review__item-name">{jobName(job)}</span>
                <span className="review__item-why">{reviewHeadline(job.review)}</span>
              </button>
            </li>
          ))}
        </ul>
        <ReviewDetail key={selected.id} job={selected} />
      </div>
    </Page>
  );
}

function toChoice(movie: MovieSummary): MovieChoice {
  return { tmdb_id: movie.id, title: movie.title, year: movie.year, poster_path: movie.poster_path };
}

/** How well a suggestion fits, in words a person would use. */
function fit(candidate: MovieCandidate): { label: string; tone: "ok" | "warn" | "muted" } {
  if (candidate.score >= 0.8) return { label: "Strong match", tone: "ok" };
  if (candidate.score >= 0.6) return { label: "Possible", tone: "warn" };
  return { label: "Unlikely", tone: "muted" };
}

function lengthNote(candidate: MovieCandidate): string | null {
  const delta = candidate.runtime_delta_mins;
  if (delta == null) return null;
  if (delta < 1.5) return "Same length as the disc";
  return `${Math.round(delta)} min off the disc's length`;
}

function ReviewDetail({ job }: { job: Job }) {
  const { backend, state } = useApp();
  const filing = useAction();
  const searching = useAction();

  const ripped = job.titles.filter((t) => t.file != null);
  // With several titles, only suggest one when the disc was read as a film.
  const [titleId, setTitleId] = useState<number | null>(
    ripped.length === 1 ? (ripped[0]?.title_id ?? null) : job.main_title,
  );

  // Offer the suggestion as already chosen only where the film itself was not in doubt.
  const trusted = job.review === "several_features";
  const [picked, setPicked] = useState<MovieChoice | null>(
    trusted && job.candidates[0] ? toChoice(job.candidates[0].movie) : null,
  );

  const [query, setQuery] = useState(job.disc_name ?? "");
  const [results, setResults] = useState<MovieSummary[] | null>(null);
  const search = (event: FormEvent) => {
    event.preventDefault();
    const text = query.trim();
    if (!text) return;
    void searching.run(async () => setResults(await backend.searchMovies(text)));
  };

  // Where the chosen film would land, worked out by the same code that files it.
  const [target, setTarget] = useState<string | null>(null);
  useEffect(() => {
    setTarget(null);
    if (!picked) return;
    let live = true;
    backend.movieTarget(picked).then(
      (path) => live && setTarget(path),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [backend, picked]);

  const others = ripped.length - 1;
  const canFile = picked != null && titleId != null && !filing.busy;
  const file = () => {
    if (picked == null || titleId == null) return;
    void filing.run(() => backend.resolveReview(job.id, titleId, picked));
  };

  const films: { movie: MovieSummary; candidate?: MovieCandidate }[] =
    results != null
      ? results.map((movie) => ({ movie }))
      : job.candidates.map((candidate) => ({ movie: candidate.movie, candidate }));
  const totalBytes = ripped.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0);

  return (
    <article className="review__detail">
      <header className="review__head">
        <div>
          <h2>{jobName(job)}</h2>
          <p className="muted">
            Disc label {job.label || "(none)"} · ripped {dayLabel(job.created_at).toLowerCase()} at{" "}
            {timeOfDay(job.created_at)} · {plural(ripped.length, "file")}, {size(totalBytes)}
          </p>
        </div>
        <RevealButton path={ripped[0]?.file ?? job.staging_dir} label="Show files" />
      </header>

      <Banner tone={job.review === "conflict" ? "err" : "warn"}>
        {reviewExplanation(job)}
        {job.review === "conflict" && job.target && (
          <>
            {" "}
            The file in the way: <PathText path={job.target} />
          </>
        )}
      </Banner>

      {ripped.length > 1 && (
        <section className="review__block">
          <h3>Which title is the film?</h3>
          <ul className="choices">
            {ripped.map((title, index) => (
              <li key={title.title_id}>
                <label className={`choice${titleId === title.title_id ? " choice--on" : ""}`}>
                  <input
                    type="radio"
                    name={`title-${job.id}`}
                    checked={titleId === title.title_id}
                    onChange={() => setTitleId(title.title_id)}
                  />
                  <span className="choice__name">Title {index + 1}</span>
                  <span className="choice__facts">
                    {runtime(title.duration_secs)} · {size(title.size_bytes)}
                  </span>
                </label>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section className="review__block">
        <div className="review__block-head">
          <h3>Which film is it?</h3>
          {results != null && job.candidates.length > 0 && (
            <button type="button" className="link" onClick={() => setResults(null)}>
              Back to suggestions
            </button>
          )}
        </div>
        <form className="search" onSubmit={search} role="search">
          <Icon name="search" size={15} />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search TMDB by title"
            aria-label="Search TMDB by title"
            spellCheck={false}
          />
          <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
            {searching.busy ? "Searching…" : "Search"}
          </button>
        </form>
        {searching.error && <Banner tone="err">{searching.error}</Banner>}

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
                    onClick={() => setPicked(on ? null : toChoice(movie))}
                  >
                    <Poster path={movie.poster_path} title={movie.title} size="md" />
                    <span className="filmcard__title">{movie.title}</span>
                    <span className="filmcard__facts">
                      {[movie.year, candidate?.runtime_mins ? runtime(candidate.runtime_mins * 60) : null]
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
              : "No suggestions. Search for the film by its title."}
          </p>
        )}
      </section>

      <footer className="review__foot">
        <div className="review__target">
          {picked ? (
            <>
              <span className="review__target-label">Will be filed as</span>
              {target ? <PathText path={target.replace(state.settings.movies_dir, "Films folder")} /> : <span className="muted">{filmName(picked)}</span>}
              {others > 0 && (
                <span className="review__warning">
                  {others === 1
                    ? "The other ripped title will be deleted."
                    : `The other ${others} ripped titles will be deleted.`}
                </span>
              )}
            </>
          ) : (
            <span className="muted">Choose a film to file this rip.</span>
          )}
          {filing.error && <span className="review__error">{filing.error}</span>}
        </div>
        <div className="review__buttons">
          <ConfirmButton
            label="Discard rip"
            icon="trash"
            confirmLabel={`Delete ${plural(ripped.length, "file")}`}
            disabled={filing.busy}
            onConfirm={() => void filing.run(() => backend.discardJob(job.id))}
          />
          <button type="button" className="btn btn--primary" disabled={!canFile} onClick={file}>
            {filing.busy ? "Filing…" : "File it"}
          </button>
        </div>
      </footer>
    </article>
  );
}
