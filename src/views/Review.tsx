import { useEffect, useRef, useState } from "react";
import { FilmPicker, toChoice } from "../components/FilmPicker";
import { SeriesPicker, type SeriesPick } from "../components/SeriesPicker";
import { Icon } from "../components/Icon";
import { WhichCopy, likelyAnotherPart, useInTheWay } from "../components/WhichCopy";
import { Banner, ConfirmButton, Empty, Page, PathText, ProgressBar, RevealButton, useAction } from "../components/ui";
import { stagedTitles } from "../components/JobRow";
import {
  canUseAnotherTitle,
  filedAlreadyCopy,
  reviewExplanation,
  reviewHeadline,
  TMDB_REFUSED,
  TMDB_UNCHECKED,
  tvDoubtCopy,
} from "../lib/copy";
import { dayLabel, filmName, jobName, plural, runtime, size, timeAhead, timeOfDay } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { ListedFit } from "../lib/backend";
import type {
  DiscDbFinding,
  FiledEpisode,
  IfFiled,
  Job,
  JoinOffer,
  MovieChoice,
  SubtitleAllowance,
  SubtitleStep,
  TvIdentification,
} from "../lib/types";

const DISCDB_CONTRIBUTE = "https://thediscdb.com/contribute";

/** Kept across visits: the pitch for TheDiscDB is made once, not on every rip. */
const PITCH_HIDDEN = "rox.review.discdb-pitch-hidden";

/** A rip that has just left the queue, and how. */
interface Settled {
  id: string;
  name: string;
  how: "filed" | "held" | "discarded" | "joined";
  /** What was worked out about it on the way, such as `season 1, episodes 4–7`. */
  found?: string;
}

export function Review() {
  const { state, focusJob } = useApp();
  const queue = reviewQueue(state.jobs);
  const [selectedId, setSelectedId] = useState<string | null>(focusJob);
  useEffect(() => {
    if (focusJob) setSelectedId(focusJob);
  }, [focusJob]);
  const [settled, setSettled] = useState<Settled | null>(null);

  // When the rip being looked at leaves the queue, the one after it takes
  // its place, so a stack is worked through in order.
  const place = useRef(0);
  const found = queue.findIndex((job) => job.id === selectedId);
  const index = found >= 0 ? found : Math.min(place.current, queue.length - 1);
  const selected = queue[index];
  place.current = Math.max(index, 0);

  if (!selected) {
    return (
      <Page title="Needs review">
        {settled && <Outcome settled={settled} onClose={() => setSettled(null)} />}
        <Empty icon="inbox" title="Nothing needs a look">
          When RoxTheRipper can't name a disc with confidence, it rips it anyway and parks it here, so a stack of
          discs never stalls on one awkward label.
        </Empty>
      </Page>
    );
  }

  return (
    <Page title="Needs review">
      {settled && <Outcome settled={settled} onClose={() => setSettled(null)} />}
      <MissedLookups queue={queue} />
      <DiscDbPitch queue={queue} />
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
                <span className="review__item-when">
                  Ripped {dayLabel(job.created_at).toLowerCase()} at {timeOfDay(job.created_at)}
                </span>
              </button>
            </li>
          ))}
        </ul>
        <ReviewDetail key={selected.id} job={selected} onSettled={setSettled} />
      </div>
    </Page>
  );
}

/** What became of the rip just dealt with, so it doesn't simply vanish. */
function Outcome({ settled, onClose }: { settled: Settled; onClose: () => void }) {
  const { state } = useApp();
  const job = state.jobs.find((j) => j.id === settled.id);
  const name = job && settled.how !== "joined" ? jobName(job) : settled.name;
  let text: string;
  let tone: "ok" | "info" | "err" = "ok";
  if (settled.how === "discarded") {
    text = `The rip of ${name} was discarded.`;
    tone = "info";
  } else if (settled.how === "joined") {
    text = `Joined onto the end of ${name}.`;
  } else if (settled.how === "held") {
    text = `${name} is kept here until its next disc goes in. It's listed on the Rip screen, where it can be filed as it is.`;
    tone = "info";
  } else if (job?.state === "needs_review") {
    // Back in the queue, with its own explanation: nothing to add.
    return null;
  } else if (job?.state === "failed") {
    text = `${name} could not be filed${job.error ? `: ${job.error}` : "."}`;
    tone = "err";
  } else if (job?.state === "waiting_for_library") {
    text = `${name} is named, and will be copied as soon as the library folder is back.`;
    tone = "info";
  } else if (job?.state === "done") {
    text = settled.found ? `${name}, ${settled.found}, is in your library.` : `${name} is in your library.`;
  } else {
    text = settled.found
      ? `The subtitles say this is ${name}, ${settled.found}. It is being copied into your library.`
      : `${name} is being copied into your library.`;
    tone = "info";
  }
  return (
    <div className="review__outcome">
      <Banner
        tone={tone}
        action={
          <>
            {job?.state === "done" && job.target && settled.how === "filed" && (
              <RevealButton path={job.target} label="Show in library" />
            )}
            <button type="button" className="btn btn--quiet btn--sm" onClick={onClose}>
              Dismiss
            </button>
          </>
        }
      >
        {text}
      </Banner>
    </div>
  );
}

/**
 * Rips waiting only because TMDB couldn't be asked: offer to look them all
 * up again at once. With the key refused, say so first: they're looked up
 * again by themselves once TMDB accepts a new key.
 */
function MissedLookups({ queue }: { queue: Job[] }) {
  const { state, backend, go } = useApp();
  const action = useAction();
  const [result, setResult] = useState<string | null>(null);
  const missed = queue.filter((job) => job.review === "lookup_failed" || job.review === "tmdb_refused");
  const refused = !!state.status.tmdb_key_refused;
  const unchecked = !refused && !!state.status.tmdb_key_unchecked;
  if (result) {
    return (
      <div className="review__outcome">
        <Banner
          tone="info"
          action={
            <button type="button" className="btn btn--quiet btn--sm" onClick={() => setResult(null)}>
              Dismiss
            </button>
          }
        >
          {result}
        </Banner>
      </div>
    );
  }
  if (missed.length === 0) return null;
  const lookUp = () =>
    void action.run(async () => {
      const done = await backend.identifyAllAgain();
      const looked = done.filed + done.waiting;
      // Only rips TMDB couldn't be reached for: say so plainly.
      const onlyMissed = looked + done.left + done.unfinished === 0;
      const said = [
        done.filed > 0 ? `${plural(done.filed, "rip")} named and filed.` : "",
        done.waiting > 0
          ? `${plural(done.waiting, "rip")} looked up, but ${done.waiting === 1 ? "it still needs" : "they still need"} you to say what ${done.waiting === 1 ? "it is" : "they are"}.`
          : "",
        done.missed > 0
          ? onlyMissed
            ? "TMDB still couldn't be reached. Try again once this computer is online."
            : looked > 0
              ? `TMDB couldn't be reached for ${plural(done.missed, "other")}.`
              : `TMDB still couldn't be reached for ${plural(done.missed, "rip")}. Try again once this computer is online.`
          : "",
        done.left > 0
          ? `${plural(done.left, "rip")} can't be looked up until you say what ${done.left === 1 ? "it is" : "they are"}.`
          : "",
        done.unfinished > 0
          ? `${plural(done.unfinished, "rip")} couldn't be finished${done.first_error ? `: ${done.first_error.replace(/\.$/, "")}` : ""}.`
          : "",
      ].filter(Boolean);
      setResult(
        said.length === 0
          ? // Looked up already, by itself, while this was asked.
            "Nothing is waiting for a lookup now."
          : said.join(" "),
      );
    });
  const these = missed.length === 1 ? "This rip" : `${missed.length} of these rips`;
  return (
    <section className="review__pitch">
      <div>
        <h2>
          {refused
            ? TMDB_REFUSED
            : unchecked
              ? TMDB_UNCHECKED
              : `${missed.length === 1 ? "One rip" : `${missed.length} rips`} couldn't be looked up`}
        </h2>
        <p className="muted">
          {refused
            ? `${these} couldn't be looked up. Enter a new key in Settings: once TMDB accepts it, ${missed.length === 1 ? "it's" : "they're"} looked up again by ${missed.length === 1 ? "itself" : "themselves"}.`
            : unchecked
              ? `${these} couldn't be looked up with your old key. Once this computer is online, look ${missed.length === 1 ? "it" : "them"} up again to try the new one.`
              : `TMDB couldn't be reached when ${missed.length === 1 ? "it was" : "they were"} ripped. Once this computer is online, look ${missed.length === 1 ? "it" : "them"} up again.`}
        </p>
        {action.error && <p className="review__error">{action.error}</p>}
      </div>
      <div className="review__actions">
        {refused && (
          <button type="button" className="btn btn--sm btn--primary" onClick={() => go("settings")}>
            Enter a new key…
          </button>
        )}
        <button type="button" className="btn btn--sm" disabled={action.busy} onClick={lookUp}>
          {action.busy ? "Looking them up…" : missed.length === 1 ? "Look it up again" : "Look them all up again"}
        </button>
      </div>
    </section>
  );
}

/**
 * With TheDiscDB lookup off, say once, above the queue, that it could name
 * some of these, and offer to turn it on. Rips that kept their fingerprint
 * and MakeMKV's description are looked up straight away.
 */
function DiscDbPitch({ queue }: { queue: Job[] }) {
  const { state, backend, saveSettings, go } = useApp();
  const action = useAction();
  const [hidden, setHidden] = useState(() => localStorage.getItem(PITCH_HIDDEN) === "1");
  const [result, setResult] = useState<string | null>(null);
  const unsure = queue.filter((job) => job.review !== "conflict" && job.review !== "next_part");
  if (result) {
    return (
      <div className="review__outcome">
        <Banner
          tone="info"
          action={
            <button type="button" className="btn btn--quiet btn--sm" onClick={() => setResult(null)}>
              Dismiss
            </button>
          }
        >
          {result}
        </Banner>
      </div>
    );
  }
  if (state.settings.discdb || hidden || unsure.length === 0) return null;
  const askable = unsure.filter((job) => job.disc_hash && job.scan_log);
  const hide = () => {
    localStorage.setItem(PITCH_HIDDEN, "1");
    setHidden(true);
  };
  const turnOn = () =>
    void action.run(async () => {
      await saveSettings({ discdb: true });
      let named = 0;
      for (const job of askable) {
        // One that can't be looked up shouldn't stop the others being asked about.
        if (await backend.identifyAgain(job.id).catch(() => false)) named += 1;
      }
      setResult(
        askable.length === 0
          ? "TheDiscDB is on. It's asked about each disc from the next one on."
          : named === 0
            ? `TheDiscDB is on, but it couldn't name ${askable.length === 1 ? "the rip" : `any of the ${askable.length} rips`} it was asked about.`
            : `TheDiscDB is on. It named and filed ${named} of the ${plural(askable.length, "rip")} it was asked about.`,
      );
    });
  return (
    <section className="review__pitch">
      <div>
        <h2>TheDiscDB might know {unsure.length === 1 ? "this disc" : "some of these discs"}</h2>
        <p className="muted">
          It's a community record of what each title on a disc is: which is the film, which episode is which.
          Asking it is off. Turning it on sends TheDiscDB a fingerprint of each disc, made from the sizes of
          its files.{" "}
          {askable.length > 0
            ? `${askable.length === unsure.length ? (unsure.length === 1 ? "This rip" : "These rips") : `${askable.length} of these rips`} can be looked up right away.`
            : "These rips were made before RoxTheRipper kept what it needs, so it helps from the next disc on."}
        </p>
        {action.error && <p className="review__error">{action.error}</p>}
      </div>
      <div className="review__actions">
        <button type="button" className="btn btn--sm" disabled={action.busy} onClick={turnOn}>
          {action.busy ? "Asking TheDiscDB…" : askable.length > 0 ? "Turn on and look them up" : "Turn on TheDiscDB"}
        </button>
        <button type="button" className="btn btn--sm btn--quiet" onClick={() => go("settings")}>
          Settings
        </button>
        <button type="button" className="btn btn--sm btn--quiet" disabled={action.busy} onClick={hide}>
          Not now
        </button>
      </div>
    </section>
  );
}

type Mode = "film" | "tv";

function ReviewDetail({ job, onSettled }: { job: Job; onSettled: (settled: Settled) => void }) {
  const { backend } = useApp();
  const looking = useAction();
  const [stillUnsure, setStillUnsure] = useState(false);
  const top = useRef<HTMLElement>(null);
  // A different rip starts at its top, not where the last one was scrolled to.
  useEffect(() => {
    top.current?.closest(".page__body")?.scrollTo({ top: 0 });
  }, []);

  const ripped = job.titles.filter((t) => t.file != null);
  // Counted with the titles set aside when it was named: they are in staging until it is filed.
  const staged = stagedTitles(job);
  const totalBytes = staged.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0);
  const [mode, setMode] = useState<Mode>(job.kind === "tv" || job.review === "tv" ? "tv" : "film");
  // Any disc can have been read as the wrong kind: a series' first disc with
  // two long episodes looks like a film in two cuts. Only a rip held by a
  // film already in the library is past that question. Episodes held by
  // episodes already in the library are still episodes first.
  const tvClash = job.review === "conflict" && job.kind === "tv";
  const eitherKind = job.review !== "conflict" || tvClash;
  // A series found while searching for the film, to start the episodes from.
  const [foundSeries, setFoundSeries] = useState<SeriesPick | null>(null);
  const asSeries = (series: SeriesPick) => {
    setFoundSeries(series);
    setMode("tv");
  };

  const again = () =>
    void looking.run(async () => {
      setStillUnsure(false);
      const filed = await backend.identifyAgain(job.id);
      if (filed) onSettled({ id: job.id, name: jobName(job), how: "filed" });
      setStillUnsure(!filed);
    });

  return (
    <article className="review__detail" ref={top}>
      <header className="review__head">
        <div>
          <h2>{jobName(job)}</h2>
          <p className="muted">
            Disc label {job.label || "(none)"} · ripped {dayLabel(job.created_at).toLowerCase()} at{" "}
            {timeOfDay(job.created_at)} · {plural(staged.length, "file")}, {size(totalBytes)}
          </p>
          {stillUnsure && <p className="muted">Looked it up again: still not sure, so it stays here.</p>}
          {looking.error && <p className="review__error">{looking.error}</p>}
        </div>
        <div className="review__actions">
          {job.review !== "conflict" && (
            <button
              type="button"
              className="btn btn--quiet btn--sm"
              disabled={looking.busy}
              onClick={again}
              title="Identify this rip again from what was recorded when it was ripped"
            >
              {looking.busy ? "Looking it up…" : "Look it up again"}
            </button>
          )}
          <RevealButton path={ripped[0]?.file ?? job.staging_dir} label="Show files" />
        </div>
      </header>

      <Banner
        tone={job.review === "conflict" ? "err" : "warn"}
        action={
          job.review === "conflict" && job.target ? <RevealButton path={job.target} label="Show it" /> : undefined
        }
      >
        {reviewExplanation(job)}
        {job.review === "conflict" && job.target && (
          <>
            {" "}
            The file in the way: <PathText path={job.target} />
          </>
        )}
      </Banner>

      {eitherKind && (
        <section className="review__block">
          <h3>What's on this disc?</h3>
          <div className="planrow__tabs" role="tablist" aria-label="What's on this disc">
            {(
              [
                ["film", "A film"],
                ["tv", "TV episodes"],
              ] as [Mode, string][]
            ).map(([value, label]) => (
              <button
                key={value}
                type="button"
                role="tab"
                aria-selected={mode === value}
                className={`planrow__tab${mode === value ? " planrow__tab--on" : ""}`}
                onClick={() => setMode(value)}
              >
                {label}
              </button>
            ))}
          </div>
        </section>
      )}

      {mode === "tv" && eitherKind ? (
        // Looking a disc up again can change the guess the form starts from.
        <EpisodesForm
          key={`${foundSeries?.id}:${job.tv?.season}:${job.tv?.assignments.map((a) => a.episode).join(",")}`}
          job={job}
          found={foundSeries}
          clashed={tvClash}
          onSettled={onSettled}
        />
      ) : (
        <FilmForm job={job} onSettled={onSettled} onSeries={eitherKind ? asSeries : undefined} />
      )}
    </article>
  );
}

/** One ripped title as a line to choose from, with a way to look at the file itself. */
function titleFacts(title: Job["titles"][number]): string {
  return `${runtime(title.duration_secs)} · ${size(title.size_bytes)}`;
}

function FilmForm({
  job,
  onSettled,
  onSeries,
}: {
  job: Job;
  onSettled: (settled: Settled) => void;
  /** Given where the disc may be TV after all: a series chosen from the film search. */
  onSeries?: (series: SeriesPick) => void;
}) {
  const { backend, state } = useApp();
  const filing = useAction();

  // After a clash in the library, the titles passed over when it was named can be chosen again.
  const switching = canUseAnotherTitle(job);
  const ripped = (switching ? stagedTitles(job) : job.titles.filter((t) => t.file != null)).sort(
    (a, b) => a.title_id - b.title_id,
  );
  // With several titles, only suggest one when the disc was read as a film.
  const [titleId, setTitleId] = useState<number | null>(
    ripped.length === 1 ? (ripped[0]?.title_id ?? null) : job.main_title,
  );

  // Offer the suggestion as already chosen only where the film itself was not
  // in doubt. A rip held because its film is already filed shows that film.
  const trusted = job.review === "several_features";
  const [picked, setPicked] = useState<MovieChoice | null>(
    job.review === "conflict" && job.choice
      ? job.choice
      : trusted && job.candidates[0]
        ? toChoice(job.candidates[0].movie)
        : null,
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
  // Filing the same title under the film that is already there would only be refused again.
  // Another title may be the very file the library has, or a better copy to choose what to do with.
  const inTheWay =
    job.review === "conflict" &&
    picked != null &&
    picked.tmdb_id === job.choice?.tmdb_id &&
    titleId === job.main_title;
  const canFile = picked != null && titleId != null && !filing.busy && !inTheWay;
  const settle = (how: Settled["how"], act: () => Promise<unknown>) =>
    void filing.run(act).then((ok) => {
      if (ok) onSettled({ id: job.id, name: picked ? filmName(picked) : jobName(job), how });
    });
  const file = () => {
    if (picked == null || titleId == null) return;
    settle("filed", () => backend.resolveReview(job.id, titleId, picked));
  };
  const hold = () => {
    if (picked == null || titleId == null) return;
    settle("held", () => backend.holdForNextDisc(job.id, titleId, picked));
  };
  // Not when the film's earlier disc is already waiting: then this one is joined on.
  const waiting = state.jobs.some(
    (other) => other.state === "awaiting_part" && other.choice?.tmdb_id === picked?.tmdb_id,
  );
  // A film waiting for its next disc that this rip plausibly carries on.
  const heldLikely = state.jobs.some(
    (other) => other.state === "awaiting_part" && other.id !== job.id && carriesOn(job, other, picked),
  );
  const partial = waiting ? null : looksPartial(job, titleId, picked);
  const disc = discNumber(job.label);
  // Keeping a rip for its next disc is only offered where another disc is likely.
  const mayCarryOn = !waiting && !heldLikely && !inTheWay && (partial != null || disc != null);
  const deleting = others > 0 ? (others === 1 ? "the other title" : `the other ${others} titles`) : null;

  const generic = job.review === "generic_label";
  const way = useInTheWay(job);

  return (
    <>
      {/* A rip much shorter or longer than the filed film is more likely its next disc than another copy. */}
      {way && likelyAnotherPart(way) && <JoinOntoFilm job={job} onSettled={onSettled} />}
      {way && <WhichCopy way={way} job={job} onFiled={() => onSettled({ id: job.id, name: jobName(job), how: "filed" })} />}
      {!(way && likelyAnotherPart(way)) && <JoinOntoFilm job={job} onSettled={onSettled} />}
      {heldLikely && <JoinOntoHeld job={job} titleId={titleId} picked={picked} onSettled={onSettled} />}

      {ripped.length > 1 && (
        <section className="review__block">
          <h3>{switching ? "Use a different title" : "Which title is the film?"}</h3>
          {switching && (
            <p className="muted">
              The title you chose clashed with the library's file. If it was the wrong one, choose another.
            </p>
          )}
          <ul className="choices">
            {ripped.map((title, index) => (
              <li key={title.title_id} className="choice-row">
                <label className={`choice${titleId === title.title_id ? " choice--on" : ""}`}>
                  <input
                    type="radio"
                    name={`title-${job.id}`}
                    checked={titleId === title.title_id}
                    onChange={() => setTitleId(title.title_id)}
                  />
                  <span className="choice__name">Title {index + 1}</span>
                  <span className="choice__facts">{titleFacts(title)}</span>
                </label>
                {title.file && <RevealButton path={title.file} label="Show" />}
              </li>
            ))}
          </ul>
          <p className="muted">
            “Show” finds a title's file so you can play it and see which it is. The ones you don't choose are
            kept until the film is filed, then deleted.
          </p>
        </section>
      )}

      <section className="review__block">
        <h3>Which film is it?</h3>
        <FilmPicker
          candidates={job.candidates}
          initialQuery={generic ? "" : (job.disc_name ?? "")}
          picked={picked}
          onPick={setPicked}
          autoFocus={generic}
          onSeries={onSeries}
          emptyHint={
            job.review === "no_match" && job.disc_name
              ? `TMDB had nothing under “${job.disc_name}”. Try the title on the box, or a shorter spelling.`
              : generic
                ? "Type the title on the box and search."
                : undefined
          }
        />
      </section>

      {/* A waiting film this rip shows no sign of belonging to is offered last, and quietly. */}
      {!heldLikely && <JoinOntoHeld job={job} titleId={titleId} picked={picked} onSettled={onSettled} />}

      <DiscDbNote job={job} />

      <footer className="review__foot">
        <div className="review__target">
          {inTheWay ? (
            <span className="muted">
              This film is already in your library. Choose which copy to keep above, or join this one on if
              it's the film's next disc.{switching ? " Or use a different title." : ""} Otherwise change the
              film, or discard this rip.
            </span>
          ) : picked ? (
            <>
              <span className="review__target-label">Will be filed as</span>
              {target ? <PathText path={target.replace(state.settings.movies_dir, "Films folder")} /> : <span className="muted">{filmName(picked)}</span>}
              {titleId == null && <span className="muted">Choose which title is the film.</span>}
              {deleting && (
                <span className="review__warning">
                  {others === 1
                    ? "The other ripped title will be deleted once this one is filed."
                    : `The other ${others} ripped titles will be deleted once this one is filed.`}
                </span>
              )}
            </>
          ) : (
            <span className="muted">Choose a film to file this rip.</span>
          )}
          {partial && <span className="review__warning">{partial}</span>}
          {!partial && mayCarryOn && (
            <span className="muted">
              The label says disc {disc}. If the film carries on onto another disc, keep this one for the next
              disc: they're joined here, then copied to the library once.
            </span>
          )}
          {filing.error && <span className="review__error">{filing.error}</span>}
        </div>
        <div className="review__buttons">
          <ConfirmButton
            label="Discard rip"
            icon="trash"
            confirmLabel={`Delete ${plural(stagedTitles(job).length, "file")}`}
            disabled={filing.busy}
            onConfirm={() => settle("discarded", () => backend.discardJob(job.id))}
          />
          {mayCarryOn &&
            (deleting ? (
              <ConfirmButton
                label="Keep for the next disc"
                confirmLabel={`Keep it, delete ${deleting} once filed`}
                cancelLabel="Not yet"
                outlined={!partial}
                danger={!partial}
                primary={partial != null}
                disabled={!canFile}
                onConfirm={hold}
              />
            ) : (
              <button type="button" className={`btn${partial ? " btn--primary" : ""}`} disabled={!canFile} onClick={hold}>
                Keep for the next disc
              </button>
            ))}
          {deleting ? (
            <ConfirmButton
              label={filing.busy ? "Working…" : "File it…"}
              confirmLabel={`File it, then delete ${deleting}`}
              cancelLabel="Not yet"
              primary={!partial}
              outlined
              disabled={!canFile}
              onConfirm={file}
            />
          ) : (
            <button type="button" className={`btn${partial ? "" : " btn--primary"}`} disabled={!canFile} onClick={file}>
              {filing.busy ? "Working…" : "File it"}
            </button>
          )}
        </div>
      </footer>
    </>
  );
}

/** `3` or `3-4`: the episode, or run of episodes, one title holds. */
function episodeRange(text: string): { episode: number; last_episode: number | null } | null {
  const found = /^(\d{1,3})(?:\s*[-–]\s*(\d{1,3}))?$/.exec(text.trim());
  if (!found?.[1]) return null;
  const episode = Number(found[1]);
  const last = found[2] != null ? Number(found[2]) : null;
  if (episode < 1 || (last != null && last <= episode)) return null;
  return { episode, last_episode: last };
}

/**
 * A disc of TV episodes: the series, the season, and which episode each
 * ripped title is, starting from RoxTheRipper's own best guess.
 */
function EpisodesForm({
  job,
  found,
  clashed = false,
  onSettled,
}: {
  job: Job;
  /** The series the person chose while searching for a film, ahead of the guess. */
  found?: SeriesPick | null;
  /**
   * Held because some of its episodes clashed with the library's. Its numbers
   * were known, so placing it by disc number or subtitles is not offered.
   */
  clashed?: boolean;
  onSettled: (settled: Settled) => void;
}) {
  const { backend, state } = useApp();
  const filing = useAction();
  // Working the episodes out from the subtitles: its steps come from the app, so they survive leaving this page.
  const search = state.subtitles[job.id] ?? null;
  const [starting, setStarting] = useState(false);
  const searching = starting || (search != null && search.kind !== "failed");
  const busy = filing.busy || searching;
  const ripped = job.titles.filter((t) => t.file != null).sort((a, b) => a.title_id - b.title_id);
  const guess = job.tv ?? null;

  const [series, setSeries] = useState<SeriesPick | null>(found ?? guess?.candidates[0]?.series ?? null);
  // Chosen here rather than taken from the guess: "more than one series" no longer applies.
  const [seriesChosen, setSeriesChosen] = useState(found != null);
  const [season, setSeason] = useState(String(guess?.season ?? job.on_the_box?.season ?? 1));
  const [numbers, setNumbers] = useState<Record<number, string>>(() => {
    const filled: Record<number, string> = {};
    ripped.forEach((title, index) => {
      const known = guess?.assignments.find((a) => a.title_id === title.title_id);
      filled[title.title_id] = known
        ? `${known.episode}${known.last_episode ? `-${known.last_episode}` : ""}`
        : guess?.assignments.length
          ? ""
          : String(index + 1);
    });
    return filled;
  });

  /** Number every title in the disc's order, from `first`. */
  const renumber = (first: number) =>
    setNumbers(Object.fromEntries(ripped.map((title, index) => [title.title_id, String(first + index)])));

  const seasonNo = /^\d{1,3}$/.test(season.trim()) ? Number(season.trim()) : null;
  const rows = ripped.map((title) => {
    const text = numbers[title.title_id] ?? "";
    return { title, text, range: text.trim() ? episodeRange(text) : null };
  });
  const episodes = rows.flatMap((row) => (row.range ? [{ title_id: row.title.title_id, ...row.range }] : []));
  const bad = rows.filter((row) => row.text.trim() && !row.range).length;
  const skipped = rows.filter((row) => !row.text.trim()).length;
  const taken = new Set<number>();
  let clash = false;
  for (const e of episodes) {
    for (let n = e.episode; n <= (e.last_episode ?? e.episode); n += 1) {
      if (taken.has(n)) clash = true;
      taken.add(n);
    }
  }
  const problem =
    series == null
      ? "Choose the series."
      : seasonNo == null
        ? "Give the season as a number."
        : bad > 0
          ? "An episode is a number, or a run like 3-4 for a title that holds two."
          : clash
            ? "Two titles have the same episode number."
            : episodes.length === 0
              ? "Give at least one title its episode number."
              : null;
  const canFile = problem == null && !busy;

  const name = series ? `${series.name}${series.year ? ` (${series.year})` : ""}` : null;
  const numbersUsed = [...taken].sort((a, b) => a - b);

  // What TMDB lists for the episodes as numbered now: names, and whether each title's length fits.
  // Asked again a moment after each change of series, season or number; a season is fetched once.
  const numbered = episodes.map((e) => ({
    ...e,
    // Unknown, it is named but not checked.
    duration_secs: ripped.find((t) => t.title_id === e.title_id)?.duration_secs ?? null,
  }));
  const checking = series && seasonNo != null && numbered.length > 0 ? JSON.stringify([series.id, seasonNo, numbered]) : null;
  const [listing, setListing] = useState<{ asked: string; fits: ListedFit[] } | null>(null);
  useEffect(() => {
    if (checking == null || series == null || seasonNo == null) return;
    let current = true;
    const timer = setTimeout(() => {
      backend.seasonEpisodes(series.id, seasonNo, numbered).then(
        (fits) => current && setListing({ asked: checking, fits }),
        // Without a listing the rows only lack names; filing still works.
        () => current && setListing(null),
      );
    }, 300);
    return () => {
      current = false;
      clearTimeout(timer);
    };
  }, [backend, checking]);
  /** The listing for a title, only while it still answers the series, season and number on screen. */
  const listedFor = (titleId: number, range: { episode: number; last_episode: number | null } | null) => {
    if (!listing || !range || !series || seasonNo == null) return null;
    const [id, inSeason, asked] = JSON.parse(listing.asked) as [number, number, typeof numbered];
    const then = asked.find((e) => e.title_id === titleId);
    if (id !== series.id || inSeason !== seasonNo || then?.episode !== range.episode || then.last_episode !== range.last_episode)
      return null;
    return listing.fits.find((f) => f.title_id === titleId) ?? null;
  };
  // Once the series, season or numbers differ from the guess, its doubts about lengths
  // and the season's end no longer speak for the form: each row says so for itself.
  const asGuessed =
    series?.id === guess?.candidates[0]?.series.id &&
    seasonNo === guess?.season &&
    rows.every((row) => {
      const known = guess?.assignments.find((a) => a.title_id === row.title.title_id);
      return known ? row.range?.episode === known.episode && row.range.last_episode === known.last_episode : !row.range;
    });
  const settle = (how: Settled["how"], act: () => Promise<unknown>) =>
    void filing.run(act).then((ok) => {
      if (ok) onSettled({ id: job.id, name: name ?? jobName(job), how });
    });
  // Episodes of these the library has already, found on the way to filing:
  // a person then says whether its files or this rip's are kept.
  const [there, setThere] = useState<FiledEpisode[] | null>(null);
  const asked = `${series?.id}:${season}:${JSON.stringify(numbers)}`;
  useEffect(() => setThere(null), [asked]);
  const file = (ifFiled?: IfFiled) => {
    if (series == null || seasonNo == null || problem != null) return;
    let found: FiledEpisode[] = [];
    void filing
      .run(async () => {
        if (!ifFiled) found = await backend.episodesAlreadyFiled(series.id, seasonNo, episodes);
        if (found.length === 0) await backend.resolveReviewTv(job.id, series.id, seasonNo, episodes, ifFiled);
      })
      .then((ok) => {
        if (!ok) return;
        if (found.length > 0) setThere(found);
        else onSettled({ id: job.id, name: name ?? jobName(job), how: "filed" });
      });
  };
  const thereNumbers = (there ?? []).map((e) => e.episode).sort((a, b) => a - b);
  // What would still be filed with the library's own files kept.
  const fresh = there ? episodes.filter((e) => !there.some((t) => t.title_id === e.title_id)) : episodes;
  const freshNumbers = fresh.flatMap((e) =>
    Array.from({ length: (e.last_episode ?? e.episode) - e.episode + 1 }, (_, i) => e.episode + i),
  );
  const one = thereNumbers.length === 1;

  // The disc number off the box places the disc without numbering each title.
  const [disc, setDisc] = useState(job.on_the_box?.disc ? String(job.on_the_box.disc) : "");
  const discNo = /^\d{1,3}$/.test(disc.trim()) && Number(disc) > 0 ? Number(disc) : null;
  const placeByDisc = () => {
    if (series == null || seasonNo == null || discNo == null) return;
    let filed = false;
    void filing
      .run(async () => {
        filed = await backend.sayWhatTheBoxSays(job.id, { series_id: series.id, season: seasonNo, disc: discNo });
      })
      .then(() => {
        if (filed) onSettled({ id: job.id, name: name ?? jobName(job), how: "filed" });
      });
  };
  // Only on offer once there is a key for the subtitle service, and only run when pressed.
  const canReadSubtitles = Boolean(state.settings.opensubtitles_api_key) && !clashed;
  // What is left of the day's downloads, asked for again after each try.
  const [allowance, setAllowance] = useState<SubtitleAllowance | null>(null);
  const [tries, setTries] = useState(0);
  useEffect(() => {
    if (!canReadSubtitles) return;
    let current = true;
    void backend.subtitleAllowance().then(
      (left) => current && setAllowance(left),
      () => undefined,
    );
    return () => {
      current = false;
    };
  }, [backend, canReadSubtitles, tries]);
  const spent = allowance != null && allowance.remaining === 0;
  const moreAt = allowance?.resets_at != null ? timeAhead(allowance.resets_at) : null;
  const searchPanel = useRef<HTMLDivElement>(null);
  const [searchError, setSearchError] = useState<string | null>(null);
  const placeBySubtitles = () => {
    if (series == null || searching) return;
    setStarting(true);
    setSearchError(null);
    requestAnimationFrame(() => searchPanel.current?.scrollIntoView({ block: "center", behavior: "smooth" }));
    backend
      .placeBySubtitles(job.id, series.id, seasonNo)
      .then(
        ([inSeason, first, last]) =>
          onSettled({
            id: job.id,
            name: name ?? jobName(job),
            how: "filed",
            found: `season ${inSeason}, ${first === last ? `episode ${first}` : `episodes ${first}–${last}`}`,
          }),
        (error) => setSearchError(String(error)),
      )
      .finally(() => {
        setStarting(false);
        setTries((n) => n + 1);
      });
  };
  const searchFailed = searching ? null : search?.kind === "failed" ? search.message : searchError;
  // Given, and the disc is still here: it wasn't enough on its own.
  const saidDisc = job.on_the_box?.disc != null ? job.on_the_box : null;

  const guessed = tvGuess(job);
  // Episodes filed before a clash held the rest: not in the form below.
  const filedAlready = filedAlreadyCopy(
    (guess?.assignments ?? [])
      .filter((a) => job.titles.some((t) => t.title_id === a.title_id && t.file == null && t.target != null))
      .flatMap((a) => range(a.episode, a.last_episode ?? a.episode)),
  );
  const doubts = (guess?.doubts ?? []).filter(
    (doubt) =>
      !(doubt === "series_unclear" && seriesChosen) &&
      !(
        !asGuessed &&
        (doubt === "runtime_mismatch" || doubt === "past_end_of_season" || doubt === "runtimes_unknown")
      ),
  );
  // Other discs of the same series waiting here: they are placed together.
  const guessedSeries = guess?.candidates[0]?.series;
  const sameSeries = state.jobs.filter(
    (other) =>
      other.id !== job.id &&
      other.state === "needs_review" &&
      other.review === "tv" &&
      // One said to be the wrong episodes while it copied isn't placed with the others.
      !other.doubted &&
      guessedSeries != null &&
      other.tv?.candidates[0]?.series.id === guessedSeries.id,
  ).length;
  const firstNumber = episodes.length > 0 ? Math.min(...episodes.map((e) => e.episode)) : 1;

  return (
    <>
      {(guessed || doubts.length > 0 || filedAlready) && (
        <section className="review__block">
          {guessed && (
            <p>
              <span className="muted">Best guess:</span> {guessed}
            </p>
          )}
          {filedAlready && <p>{filedAlready}</p>}
          {doubts.length > 0 && (
            <ul className="review__doubts">
              {doubts.map((doubt) => (
                <li key={doubt}>{tvDoubtCopy(doubt)}</li>
              ))}
            </ul>
          )}
          {/* Not for a disc you said was the wrong episodes: it isn't placed with the others. */}
          {sameSeries > 0 && guessedSeries && !job.doubted && (
            <p>
              {plural(sameSeries, "other disc")} of {guessedSeries.name} {sameSeries === 1 ? "is" : "are"} waiting here
              too. The guess treats them as one set, and filing this disc also files the others if it settles
              where they go.
            </p>
          )}
          <p className="muted">Check it against the box, put right anything that's wrong, then file.</p>
        </section>
      )}

      <section className="review__block">
        <h3>Which series is it?</h3>
        <SeriesPicker
          picked={series}
          onPick={(picked) => {
            setSeries(picked);
            setSeriesChosen(true);
          }}
          initialQuery={job.disc_name ?? ""}
          candidates={found ? [] : seriesContenders(guess)}
          disabled={busy}
        />
      </section>

      <section className="review__block">
        <h3>Which episodes are these?</h3>
        <div className="review__season">
          <label>
            Season
            <input
              className="input"
              inputMode="numeric"
              value={season}
              onChange={(e) => setSeason(e.target.value)}
              aria-label="Season"
            />
          </label>
          <button
            type="button"
            className="btn btn--sm btn--quiet"
            onClick={() => renumber(firstNumber)}
            title="Number every title in the disc's order, starting from the first one's number"
          >
            Number them in order from {firstNumber}
          </button>
        </div>
        {!clashed && (
          <div className="review__season">
            <label>
              Disc
              <input
                className="input"
                inputMode="numeric"
                value={disc}
                placeholder="none"
                onChange={(e) => setDisc(e.target.value)}
                aria-label="Disc number"
              />
            </label>
            <button
              type="button"
              className="btn btn--sm"
              disabled={series == null || seasonNo == null || discNo == null || busy}
              onClick={placeByDisc}
              title="Disc 1 starts the season; a later disc follows the one before it"
            >
              File it by its disc number
            </button>
            <span className="muted">The season and disc number printed on the disc are enough, if you have them.</span>
          </div>
        )}
        {saidDisc && !busy && !clashed && (
          <p className="muted">
            Season {saidDisc.season}, disc {saidDisc.disc} wasn't enough to place it yet: the disc before it isn't in
            the library or waiting here. Once that one is ripped and given its disc number, both are filed. Or number
            the titles below.
          </p>
        )}
        {canReadSubtitles && (
          <div className={`subsearch${searching ? " subsearch--working" : ""}`} ref={searchPanel}>
            {searching ? (
              <SubtitleSearchProgress step={search?.kind === "failed" ? null : search} titles={ripped.length} />
            ) : (
              <>
                {searchFailed && (
                  <Banner tone="err">
                    <strong>The subtitles didn't settle it.</strong> {sentence(searchFailed)} Nothing was filed.
                  </Banner>
                )}
                <div className="review__season">
                  <button
                    type="button"
                    className="btn btn--sm"
                    disabled={series == null || busy}
                    onClick={placeBySubtitles}
                    title="Reads the subtitles off the disc's first and last titles and finds the episodes that say the same"
                  >
                    {searchFailed ? "Try the subtitles again" : "Work it out from the subtitles"}
                  </button>
                  {spent ? (
                    <span className="review__error">
                      Today's OpenSubtitles downloads are used up{moreAt ? `; more at ${moreAt}` : ""}. Until then this
                      only works for episodes already fetched, so use the disc number or number the titles instead.
                    </span>
                  ) : (
                    <span className="muted">
                      Compares what's said on the disc with published subtitles. Takes about a minute and uses a few
                      of the day's OpenSubtitles downloads{allowance ? ` (${allowance.remaining} left today)` : ""}.
                    </span>
                  )}
                </div>
              </>
            )}
          </div>
        )}
        <ul className="review__episodes">
          {rows.map((row, index) => (
            <li key={row.title.title_id} className={row.text.trim() ? undefined : "review__episode--skipped"}>
              <span className="choice__name">Title {index + 1}</span>
              <span className="choice__facts">
                {titleFacts(row.title)}
                <ListedLine fit={listedFor(row.title.title_id, row.range)} season={seasonNo} range={row.range} />
              </span>
              {row.title.file && <RevealButton path={row.title.file} label="Show" />}
              <label>
                Episode
                <input
                  className={`input${row.text.trim() && !row.range ? " input--bad" : ""}`}
                  inputMode="numeric"
                  value={row.text}
                  placeholder="none"
                  onChange={(e) => setNumbers((now) => ({ ...now, [row.title.title_id]: e.target.value }))}
                  aria-label={`Episode number of title ${index + 1}`}
                />
              </label>
            </li>
          ))}
        </ul>
        <p className="muted">
          “Show” finds a title's file so you can play it. Leave the number empty for a title that isn't an
          episode: it is kept until the episodes are filed, then deleted.
        </p>
      </section>

      <DiscDbNote job={job} />

      <footer className="review__foot">
        <div className="review__target">
          {problem ? (
            <span className="muted">{problem}</span>
          ) : there && there.length > 0 ? (
            <>
              <span className="review__warning">
                {thereNumbers.length === 1 ? "Episode" : "Episodes"} {spans(thereNumbers)}{" "}
                {thereNumbers.length === 1 ? "is" : "are"} already in your library.
              </span>
              {there[0] && <PathText path={there[0].path.replace(state.settings.shows_dir, "TV folder")} />}
              <span className="muted">
                {fresh.length > 0
                  ? `Keep the library's: this rip's ${one ? "copy of it is" : "copies of them are"} deleted, and only ${fresh.length === 1 ? "episode" : "episodes"} ${spans(freshNumbers)} ${fresh.length === 1 ? "is" : "are"} filed.`
                  : "Nothing on this rip is new. To keep what the library has, discard the rip."}{" "}
                Or replace {one ? "it" : "them"}: the library's {one ? "file is" : "files are"} deleted once this
                rip's {one ? "is" : "are"} filed in {one ? "its" : "their"} place.
              </span>
            </>
          ) : (
            <>
              <span className="review__target-label">Will be filed as</span>
              <span>
                {name}, season {seasonNo}, episode{numbersUsed.length === 1 ? "" : "s"} {spans(numbersUsed)}
              </span>
              {skipped > 0 && (
                <span className="review__warning">
                  {skipped === 1
                    ? "The title without a number will be deleted once the episodes are filed."
                    : `The ${skipped} titles without a number will be deleted once the episodes are filed.`}
                </span>
              )}
            </>
          )}
          {filing.error && <span className="review__error">{filing.error}</span>}
        </div>
        <div className="review__buttons">
          <ConfirmButton
            label="Discard rip"
            icon="trash"
            confirmLabel={`Delete ${plural(stagedTitles(job).length, "file")}`}
            disabled={busy}
            onConfirm={() => settle("discarded", () => backend.discardJob(job.id))}
          />
          {there && there.length > 0 ? (
            <>
              <button type="button" className="btn btn--quiet" disabled={busy} onClick={() => setThere(null)}>
                Not yet
              </button>
              {fresh.length > 0 && (
                <button type="button" className="btn" disabled={!canFile} onClick={() => file("keep")}>
                  Keep the library's
                </button>
              )}
              <ConfirmButton
                label={busy ? "Working…" : "Replace…"}
                confirmLabel={`Replace ${plural(thereNumbers.length, "library file")}`}
                cancelLabel="Not yet"
                primary
                disabled={!canFile}
                onConfirm={() => file("replace")}
              />
            </>
          ) : skipped > 0 ? (
            <ConfirmButton
              label={busy ? "Working…" : `File ${plural(episodes.length, "episode")}…`}
              confirmLabel={`File them, then delete ${plural(skipped, "title")}`}
              cancelLabel="Not yet"
              primary
              disabled={!canFile}
              onConfirm={() => file()}
            />
          ) : (
            <button type="button" className="btn btn--primary" disabled={!canFile} onClick={() => file()}>
              {busy ? "Working…" : `File ${plural(episodes.length, "episode")}`}
            </button>
          )}
        </div>
      </footer>
    </>
  );
}

/**
 * Under a title in the episodes form: the name TMDB lists for the episode it's numbered as, and a
 * warning when its length doesn't fit that episode or the season has no such episode.
 */
function ListedLine({
  fit,
  season,
  range,
}: {
  fit: ListedFit | null;
  season: number | null;
  range: { episode: number; last_episode: number | null } | null;
}) {
  if (!fit || !range || season == null) return null;
  const numbers = `${range.last_episode ? "episodes" : "episode"} ${range.episode}${range.last_episode ? `–${range.last_episode}` : ""}`;
  const names = fit.names.map((name) => `“${name}”`).join(" and ");
  return (
    <span className="review__listed">
      {names && <span>{names}</span>}
      {fit.past_end ? (
        <span className="review__warning">
          {names ? " · " : ""}
          TMDB doesn't list {numbers} in season {season}.
        </span>
      ) : fit.fits === false && fit.listed_mins != null ? (
        <span className="review__warning">
          {names ? " · " : ""}
          Its length doesn't fit: TMDB lists {fit.listed_mins} minutes for {numbers}.
        </span>
      ) : null}
    </span>
  );
}

/**
 * The series to offer side by side when the guess couldn't tell which one a TV disc is: the ones it
 * weighed, as identify_tv does (up to 4 whose names match within 0.15 of the best). A disc whose
 * series was clear offers none, and its series shows as picked with Change.
 */
function seriesContenders(guess: TvIdentification | null): SeriesPick[] {
  if (!guess?.doubts.includes("series_unclear")) return [];
  const best = Math.max(...guess.candidates.map((c) => c.title_score));
  return guess.candidates
    .filter((c) => best - c.title_score < 0.15)
    .slice(0, 4)
    .map((c) => c.series);
}

/** Numbers as runs: `1–6`, `1–3, 5`. */
/** `Like this.`: a message from the app as a sentence. */
function sentence(text: string): string {
  const trimmed = text.trim().replace(/\.$/, "");
  return `${trimmed.charAt(0).toUpperCase()}${trimmed.slice(1)}.`;
}

const SEARCH_STEPS = ["Read the first title", "Find its episode", "Check the last title", "File"];

/** What working out a disc's episodes from its subtitles is doing now, and what is still to come. */
function SubtitleSearchProgress({ step, titles }: { step: SubtitleStep | null; titles: number }) {
  // Before the first word from the app, it is about to read the first title.
  const now = step ?? { kind: "reading", title: 1 };
  let at = 0;
  let doing: string;
  switch (now.kind) {
    case "reading":
      at = now.title > 1 ? 2 : 0;
      doing = `Reading the subtitles on title ${now.title}${titles > 1 ? ` of ${titles}` : ""}. This takes a few seconds.`;
      break;
    case "comparing":
      at = 1;
      doing = `Comparing with season ${now.season}, episode ${now.episode}. ${
        now.checked > 1 ? `${plural(now.checked - 1, "episode")} ruled out so far.` : ""
      }`;
      break;
    case "checking":
      at = 2;
      doing = `Making sure the last title is season ${now.season}, episode ${now.episode}.`;
      break;
    case "filing":
      at = 3;
      doing = `Found it: season ${now.season}, ${
        now.first_episode === now.last_episode
          ? `episode ${now.first_episode}`
          : `episodes ${now.first_episode}–${now.last_episode}`
      }. Filing.`;
      break;
    default:
      doing = "";
  }
  return (
    <>
      <div className="subsearch__head">
        <span className="spinner subsearch__spinner" aria-hidden="true" />
        <strong>Working it out from the subtitles</strong>
      </div>
      <ol className="subsearch__steps">
        {SEARCH_STEPS.map((label, index) => (
          <li
            key={label}
            className={index < at ? "subsearch__step--done" : index === at ? "subsearch__step--now" : undefined}
            aria-current={index === at ? "step" : undefined}
          >
            {index < at && <Icon name="check" size={12} />}
            {label}
          </li>
        ))}
      </ol>
      <p className="subsearch__doing" aria-live="polite">
        {doing}
      </p>
      <ProgressBar fraction={null} />
    </>
  );
}

function spans(numbers: number[]): string {
  const runs: string[] = [];
  let start: number | null = null;
  let prev: number | null = null;
  for (const n of [...numbers, Number.NaN]) {
    if (start != null && prev != null && n === prev + 1) {
      prev = n;
      continue;
    }
    if (start != null && prev != null) runs.push(start === prev ? `${start}` : `${start}–${prev}`);
    start = n;
    prev = n;
  }
  return runs.join(", ");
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

/** A name with case, punctuation and disc numbers taken out, for comparing. */
function plainName(name: string): string {
  return name
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, " ")
    .replace(/\b(disc|disk|cd|d)\s*\d\b/g, " ")
    .replace(/\s+/g, " ")
    .trim();
}

/** Whether a rip plausibly carries on the film `held` is waiting with. */
function carriesOn(job: Job, held: Job, picked: MovieChoice | null): boolean {
  const id = held.choice?.tmdb_id;
  if (id == null) return false;
  if (picked?.tmdb_id === id || job.choice?.tmdb_id === id) return true;
  // Once a film is picked, only that film's earlier disc is the likely one.
  if (picked != null) return false;
  if (job.candidates.some((c) => c.movie.id === id)) return true;
  const mine = plainName(job.disc_name ?? job.label);
  const theirs = plainName(held.choice?.title ?? "");
  return mine.length > 2 && theirs.length > 2 && (mine.includes(theirs) || theirs.includes(mine));
}

/**
 * A film waiting in staging for its next disc: offer to join this rip onto
 * the end of it. Both files are on this computer, so it is quick, and the
 * finished film is copied to the library once. Only a film this rip could
 * plausibly belong to is offered outright; any other is one step away.
 */
function JoinOntoHeld({
  job,
  titleId,
  picked,
  onSettled,
}: {
  job: Job;
  titleId: number | null;
  picked: MovieChoice | null;
  onSettled: (settled: Settled) => void;
}) {
  const { backend, state } = useApp();
  const action = useAction();
  const [tool, setTool] = useState<boolean | null>(null);
  const [asked, setAsked] = useState(0);
  const [showOthers, setShowOthers] = useState(false);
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
  if (!any || tool == null) return null;

  const likely = held.filter((film) => carriesOn(job, film, picked));
  const others = held.filter((film) => !likely.includes(film));
  const shown = showOthers ? held : likely;
  if (shown.length === 0) {
    return (
      <button type="button" className="link review__more" onClick={() => setShowOthers(true)}>
        Join this rip onto a film that's waiting for its next disc…
      </button>
    );
  }

  const part = job.titles.find((t) => t.title_id === titleId)?.duration_secs ?? null;
  const join = (film: Job, fileNow: boolean) => {
    if (titleId == null) return;
    void action.run(() => backend.joinHeld(job.id, titleId, film.id, fileNow)).then((ok) => {
      if (ok) onSettled({ id: job.id, name: jobName(film), how: "joined" });
    });
  };
  return (
    <section className="review__block review__offer">
      <h3>
        {likely.length > 0
          ? "Is this the next disc of a film that's waiting?"
          : "Join onto a film that's waiting for its next disc"}
      </h3>
      {shown.map((film) => {
        const sofar = film.titles.find((t) => t.file != null)?.duration_secs ?? null;
        return (
          <div key={film.id} className="review__block">
            <p className="muted">
              {jobName(film)} is waiting for its next disc
              {sofar != null ? ` (${runtime(sofar)} so far)` : ""}. Joining puts this rip
              {part != null ? ` (${runtime(part)})` : ""} on the end of it
              {sofar != null && part != null ? `, making ${runtime(sofar + part)}` : ""}. The picture and sound
              are copied as they are, not re-encoded. It can't be taken apart again afterwards.
            </p>
            {tool && (
              <div className="review__actions">
                <ConfirmButton
                  label={action.busy ? "Joining…" : "Join and file"}
                  confirmLabel={`Join onto ${film.choice?.title ?? "it"} and file`}
                  cancelLabel="Not now"
                  outlined
                  danger={false}
                  disabled={action.busy || titleId == null}
                  onConfirm={() => join(film, true)}
                />
                <ConfirmButton
                  label="Join, another disc to come"
                  confirmLabel={`Join onto ${film.choice?.title ?? "it"} and keep waiting`}
                  cancelLabel="Not now"
                  danger={false}
                  disabled={action.busy || titleId == null}
                  onConfirm={() => join(film, false)}
                />
              </div>
            )}
          </div>
        );
      })}
      {!tool && (
        <div className="review__actions">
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
      {!showOthers && others.length > 0 && (
        <button type="button" className="link review__more" onClick={() => setShowOthers(true)}>
          {others.length === 1 ? "Another film is waiting too…" : `${others.length} other films are waiting too…`}
        </button>
      )}
    </section>
  );
}

/**
 * A film that came on several discs: when a rip is held because its film is
 * already in the library, offer to join it onto the end of that file.
 */
function JoinOntoFilm({ job, onSettled }: { job: Job; onSettled: (settled: Settled) => void }) {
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
        <div className="review__actions">
          <ConfirmButton
            label={action.busy ? "Joining…" : "Join onto the end"}
            icon="check"
            outlined
            danger={false}
            cancelLabel="Not now"
            confirmLabel="Join them into one file"
            disabled={action.busy}
            onConfirm={() =>
              void action.run(() => backend.joinPart(job.id)).then((ok) => {
                if (ok) onSettled({ id: job.id, name: jobName(job), how: "joined" });
              })
            }
          />
          {action.busy && <span className="muted">This takes a few minutes. You can carry on ripping.</span>}
          {action.error && <span className="review__error">{action.error}</span>}
        </div>
      ) : (
        <div className="review__actions">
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
  if (!found || !job.scan_log || found.used || found.skipped?.reason === "lookup_failed" || found.skipped?.reason === "tmdb_refused")
    return null;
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
      <div className="review__actions">
        <RevealButton path={job.scan_log} label="Show MakeMKV's description" />
        <button type="button" className="btn btn--quiet btn--sm" onClick={() => void backend.openUrl(DISCDB_CONTRIBUTE)}>
          Open TheDiscDB
        </button>
      </div>
    </section>
  );
}

/**
 * The best guess for a TV disc, in words: "Blackadder (1983), season 2, episodes 1–6".
 * Only the titles still waiting to be filed count, not any filed before a clash.
 */
function tvGuess(job: Job): string | null {
  const tv = job.tv;
  const series = tv?.candidates[0]?.series;
  if (!tv || !series) return null;
  const name = series.year ? `${series.name} (${series.year})` : series.name;
  if (tv.season == null) return name;
  const waiting = new Set(job.titles.filter((t) => t.file != null).map((t) => t.title_id));
  const numbers = tv.assignments
    .filter((a) => waiting.has(a.title_id))
    .flatMap((a) => [a.episode, a.last_episode ?? a.episode]);
  if (numbers.length === 0) return `${name}, season ${tv.season}`;
  const first = Math.min(...numbers);
  const last = Math.max(...numbers);
  return `${name}, season ${tv.season}, episode${first === last ? ` ${first}` : `s ${first}–${last}`}`;
}

/** The whole numbers from `first` to `last`, both included. */
function range(first: number, last: number): number[] {
  return Array.from({ length: Math.max(0, last - first + 1) }, (_, i) => first + i);
}
