import { useEffect, useState } from "react";
import { FilmPicker, toChoice } from "../components/FilmPicker";
import { Banner, ConfirmButton, Empty, Page, PathText, RevealButton, useAction } from "../components/ui";
import { reviewExplanation, reviewHeadline } from "../lib/copy";
import { dayLabel, filmName, jobName, plural, runtime, size, timeOfDay } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { Job, MovieChoice } from "../lib/types";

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

function ReviewDetail({ job }: { job: Job }) {
  const { backend, state } = useApp();
  const filing = useAction();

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
        <h3>Which film is it?</h3>
        <FilmPicker
          candidates={job.candidates}
          initialQuery={job.disc_name ?? ""}
          picked={picked}
          onPick={setPicked}
        />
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
