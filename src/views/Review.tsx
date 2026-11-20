import { useEffect, useState } from "react";
import { FilmPicker, toChoice } from "../components/FilmPicker";
import { Banner, ConfirmButton, Empty, Page, PathText, RevealButton, useAction } from "../components/ui";
import { reviewExplanation, reviewHeadline, tvDoubtCopy } from "../lib/copy";
import { dayLabel, filmName, jobName, plural, runtime, size, timeOfDay } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { DiscDbFinding, Job, JoinOffer, MovieChoice } from "../lib/types";

const DISCDB_CONTRIBUTE = "https://thediscdb.com/contribute";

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
          When RoxTheRipper can't name a disc with confidence, it rips it anyway and parks it here, so a stack of
          discs never stalls on one awkward label.
        </Empty>
      </Page>
    );
  }

  return (
    <Page title="Needs review">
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
  const hold = () => {
    if (picked == null || titleId == null) return;
    void filing.run(() => backend.holdForNextDisc(job.id, titleId, picked));
  };
  // Not when the film's earlier disc is already waiting: then this one is joined on.
  const waiting = state.jobs.some(
    (other) => other.state === "awaiting_part" && other.choice?.tmdb_id === picked?.tmdb_id,
  );
  const partial = waiting ? null : looksPartial(job, titleId, picked);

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

      <TurnOnDiscDb job={job} />
      <LookUpAgain job={job} />
      <JoinOntoFilm job={job} />
      <JoinOntoHeld job={job} titleId={titleId} />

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

      <DiscDbNote job={job} />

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
          {partial && <span className="review__warning">{partial}</span>}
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
          <button
            type="button"
            className={`btn${partial ? " btn--primary" : ""}`}
            disabled={!canFile}
            onClick={hold}
            title="Name it, but keep it here so the next disc can be joined on before anything is copied to the library"
          >
            Keep for the next disc
          </button>
          <button type="button" className={`btn${partial ? "" : " btn--primary"}`} disabled={!canFile} onClick={file}>
            {filing.busy ? "Working…" : "File it"}
          </button>
        </div>
      </footer>
    </article>
  );
}

/** The disc number a label carries, as in `FILM_D1` or `FILM_DISC_2`. */
function discNumber(label: string): number | null {
  const found = /(?:^|[_\s-])(?:D|DISC|DISK|CD)[_\s-]?([1-9])$/i.exec(label.trim());
  return found?.[1] ? Number(found[1]) : null;
}

/**
 * Why a rip looks like one disc of a longer film, if it does: it is well
 * short of the film's running time. Only said when the length is known.
 */
function looksPartial(job: Job, titleId: number | null, picked: MovieChoice | null): string | null {
  if (!picked || titleId == null) return null;
  const secs = job.titles.find((t) => t.title_id === titleId)?.duration_secs;
  const mins = job.candidates.find((c) => c.movie.id === picked.tmdb_id)?.runtime_mins;
  if (secs == null || mins == null || secs >= mins * 60 * 0.8) return null;
  const disc = discNumber(job.label);
  return `This rip runs ${runtime(secs)} but the film runs ${runtime(mins * 60)}${
    disc ? `, and the label says disc ${disc}` : ""
  }. If the film carries on onto another disc, keep this one for the next disc: they're joined here, then copied to the library once.`;
}

/**
 * A film waiting in staging for its next disc: offer to join this rip onto
 * the end of it. Both files are on this computer, so it is quick, and the
 * finished film is copied to the library once.
 */
function JoinOntoHeld({ job, titleId }: { job: Job; titleId: number | null }) {
  const { backend, state } = useApp();
  const action = useAction();
  const [tool, setTool] = useState<boolean | null>(null);
  const [asked, setAsked] = useState(0);
  const held = state.jobs.filter((other) => other.state === "awaiting_part" && other.id !== job.id);
  const any = held.length > 0;
  useEffect(() => {
    if (!any) return;
    let live = true;
    backend.canJoin().then(
      (found) => live && setTool(found),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [backend, any, asked]);
  if (!any || job.kind === "tv" || tool == null) return null;

  const part = job.titles.find((t) => t.title_id === titleId)?.duration_secs ?? null;
  const join = (heldId: string, fileNow: boolean) => {
    if (titleId == null) return;
    void action.run(() => backend.joinHeld(job.id, titleId, heldId, fileNow));
  };
  return (
    <section className="review__block review__offer">
      <h3>Is this the next disc of a film that's waiting?</h3>
      {held.map((film) => {
        const sofar = film.titles.find((t) => t.file != null)?.duration_secs ?? null;
        return (
          <div key={film.id}>
            <p className="muted">
              {jobName(film)} is waiting for its next disc
              {sofar != null ? ` (${runtime(sofar)} so far)` : ""}. Joining puts this rip
              {part != null ? ` (${runtime(part)})` : ""} on the end of it
              {sofar != null && part != null ? `, making ${runtime(sofar + part)}` : ""}. The picture and sound
              are copied as they are, not re-encoded.
            </p>
            {tool && (
              <div className="review__discdb">
                <button
                  type="button"
                  className="btn btn--sm btn--primary"
                  disabled={action.busy || titleId == null}
                  onClick={() => join(film.id, true)}
                >
                  {action.busy ? "Joining…" : "Join and file"}
                </button>
                <button
                  type="button"
                  className="btn btn--sm"
                  disabled={action.busy || titleId == null}
                  onClick={() => join(film.id, false)}
                  title="Join this disc on and keep waiting: the film has yet another disc"
                >
                  Join, another disc to come
                </button>
              </div>
            )}
          </div>
        );
      })}
      {!tool && (
        <div className="review__discdb">
          <span className="muted">
            Joining needs MKVToolNix, which isn't installed. In Terminal: <code>brew install mkvtoolnix</code>
          </span>
          <button type="button" className="btn btn--sm" onClick={() => setAsked((n) => n + 1)}>
            Check again
          </button>
        </div>
      )}
      {titleId == null && <p className="muted">Choose which title carries the film on first.</p>}
      {action.error && <p className="review__error">{action.error}</p>}
    </section>
  );
}

/**
 * A film that came on several discs: when a rip is held because its film is
 * already in the library, offer to join it onto the end of that file.
 */
function JoinOntoFilm({ job }: { job: Job }) {
  const { backend } = useApp();
  const action = useAction();
  const [offer, setOffer] = useState<JoinOffer | null>(null);
  const [asked, setAsked] = useState(0);
  const eligible = job.review === "conflict" && job.kind === "movie";
  useEffect(() => {
    if (!eligible) return;
    let live = true;
    backend.joinOffer(job.id).then(
      (found) => live && setOffer(found),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [backend, job.id, eligible, asked]);
  if (!eligible || !offer) return null;

  const { film_secs: film, part_secs: part } = offer;
  return (
    <section className="review__block review__offer">
      <h3>Is this the next disc of the same film?</h3>
      <p className="muted">
        {film != null && part != null
          ? `The film in your library runs ${runtime(film)} and this rip runs ${runtime(part)}. `
          : ""}
        If the film came on more than one disc, RoxTheRipper can join this rip onto the end of the one in your
        library, making a single file{film != null && part != null ? ` of ${runtime(film + part)}` : ""}. The
        picture and sound are copied as they are, not re-encoded. Put the discs in in order: this one goes on
        the end.
      </p>
      {offer.mkvmerge ? (
        <div className="review__discdb">
          <ConfirmButton
            label={action.busy ? "Joining…" : "Join onto the end"}
            icon="check"
            outlined
            danger={false}
            cancelLabel="Not now"
            confirmLabel="Join them into one file"
            disabled={action.busy}
            onConfirm={() => void action.run(() => backend.joinPart(job.id))}
          />
          {action.busy && <span className="muted">This takes a few minutes. You can carry on ripping.</span>}
          {action.error && <span className="review__error">{action.error}</span>}
        </div>
      ) : (
        <div className="review__discdb">
          <span className="muted">
            Joining needs MKVToolNix, which isn't installed. In Terminal: <code>brew install mkvtoolnix</code>
          </span>
          <button type="button" className="btn btn--sm" onClick={() => setAsked((n) => n + 1)}>
            Check again
          </button>
        </div>
      )}
    </section>
  );
}

/** Why TheDiscDB's record for a disc was not used, in a few words. */
function setAside(found: DiscDbFinding): string {
  switch (found.skipped?.reason) {
    case "titles_differ":
      return "its record is for a different pressing";
    case "tmdb_disagrees":
      return "TMDB does not agree with its record";
    case "several_films":
      return "its record lists several different films";
    case "several_seasons":
      return "its record spans several seasons";
    default:
      return "its record does not say enough to file it";
  }
}

/**
 * An offer to add a disc TheDiscDB does not know to it, so it is recognised
 * next time. Only shown when RoxTheRipper asked TheDiscDB and kept MakeMKV's
 * description of the disc, which is what TheDiscDB asks for.
 */
function DiscDbNote({ job }: { job: Job }) {
  const { backend } = useApp();
  const found = job.discdb;
  if (!found || !job.scan_log || found.used || found.skipped?.reason === "lookup_failed") return null;
  return (
    <section className="review__block">
      <h3>Help RoxTheRipper recognise this disc next time</h3>
      <p className="muted">
        {found.record
          ? `TheDiscDB knows this disc as ${found.record.title}, but ${setAside(found)}.`
          : "TheDiscDB doesn't know this disc yet."}{" "}
        Once you know what each title is, you can add the disc there with a free account. It asks
        for MakeMKV's description of the disc, which RoxTheRipper has saved for you.
      </p>
      <div className="review__discdb">
        <RevealButton path={job.scan_log} label="Show MakeMKV's description" />
        <button type="button" className="btn btn--quiet btn--sm" onClick={() => void backend.openUrl(DISCDB_CONTRIBUTE)}>
          Open TheDiscDB
        </button>
      </div>
    </section>
  );
}

/** The best guess for a TV disc, in words: "Blackadder (1983), season 2, episodes 1–6". */
function tvGuess(job: Job): string | null {
  const tv = job.tv;
  const series = tv?.candidates[0]?.series;
  if (!tv || !series) return null;
  const name = series.year ? `${series.name} (${series.year})` : series.name;
  if (tv.season == null) return name;
  const numbers = tv.assignments.flatMap((a) => [a.episode, a.last_episode ?? a.episode]);
  if (numbers.length === 0) return `${name}, season ${tv.season}`;
  const first = Math.min(...numbers);
  const last = Math.max(...numbers);
  return `${name}, season ${tv.season}, episode${first === last ? ` ${first}` : `s ${first}–${last}`}`;
}

/**
 * Ask RoxTheRipper to identify a rip again from what it recorded: identification may
 * have improved since it was ripped, or TMDB may have been out of reach.
 */
function LookUpAgain({ job }: { job: Job }) {
  const { backend } = useApp();
  const action = useAction();
  const [stillUnsure, setStillUnsure] = useState(false);
  if (job.review === "conflict") return null;
  const guess = job.kind === "tv" ? tvGuess(job) : null;
  const doubts = job.kind === "tv" ? (job.tv?.doubts ?? []) : [];
  const again = () =>
    void action.run(async () => {
      setStillUnsure(false);
      const filed = await backend.identifyAgain(job.id);
      setStillUnsure(!filed);
    });
  return (
    <section className="review__block">
      {guess && (
        <p>
          <span className="muted">Best guess:</span> {guess}
        </p>
      )}
      {doubts.length > 0 && (
        <ul className="review__doubts">
          {doubts.map((doubt) => (
            <li key={doubt}>{tvDoubtCopy(doubt)}</li>
          ))}
        </ul>
      )}
      <div className="review__discdb">
        <button type="button" className="btn btn--sm" disabled={action.busy} onClick={again}>
          {action.busy ? "Looking it up…" : "Look it up again"}
        </button>
        {stillUnsure && <span className="muted">Still not sure, so it stays here.</span>}
        {action.error && <span className="review__error">{action.error}</span>}
      </div>
    </section>
  );
}

/**
 * With TheDiscDB lookup off, say so where it would have helped, and offer to
 * turn it on. A rip that kept its fingerprint and MakeMKV's description can
 * be looked up straight away; an older one only helps the next disc.
 */
function TurnOnDiscDb({ job }: { job: Job }) {
  const { state, backend, saveSettings, go } = useApp();
  const action = useAction();
  const [stillUnsure, setStillUnsure] = useState(false);
  if (state.settings.discdb || job.review === "conflict") return null;
  const canAskNow = Boolean(job.disc_hash && job.scan_log);
  const turnOn = () =>
    void action.run(async () => {
      setStillUnsure(false);
      await saveSettings({ discdb: true });
      if (canAskNow) setStillUnsure(!(await backend.identifyAgain(job.id)));
    });
  return (
    <section className="review__block review__offer">
      <h3>TheDiscDB might know this disc</h3>
      <p className="muted">
        TheDiscDB is a community record of what each title on a disc is: which is the film, which
        episode is which. RoxTheRipper can ask it, but that's off. Turning it on sends TheDiscDB a fingerprint
        of each disc, made from the sizes of its files.{" "}
        {canAskNow
          ? "RoxTheRipper kept what it needs to ask about this rip right away."
          : "This rip was made before RoxTheRipper kept what it needs, so it helps from the next disc on (or put this one in again)."}
      </p>
      <div className="review__discdb">
        <button type="button" className="btn btn--sm btn--primary" disabled={action.busy} onClick={turnOn}>
          {action.busy ? "Asking TheDiscDB…" : canAskNow ? "Turn on TheDiscDB and look it up" : "Turn on TheDiscDB"}
        </button>
        <button type="button" className="btn btn--sm btn--quiet" onClick={() => go("settings")}>
          Settings
        </button>
        {stillUnsure && <span className="muted">TheDiscDB couldn't name it either, so it stays here.</span>}
        {action.error && <span className="review__error">{action.error}</span>}
      </div>
    </section>
  );
}
