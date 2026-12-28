import { useEffect, useId, useRef, useState } from "react";
import { demo } from "../lib/backend";
import { alsoOnDiscWords } from "../lib/copy";
import { runtime, size, timeLeftShort } from "../lib/format";
import { useApp } from "../lib/store";
import type { DiscItem, Job, Progress } from "../lib/types";
import { Chip, useAction } from "./ui";

/**
 * A film still copying whose disc holds other cuts or bonus features that can be asked for. Not
 * once you have said it is the wrong film: it then waits in review, where whatever is not the
 * film is deleted, so the app takes no more ticks.
 */
export function offersMore(job: Job): boolean {
  return job.state === "ripping" && !job.doubted && (job.also_on_disc?.length ?? 0) > 0;
}

/**
 * Whether this rip copies the film itself. Not when the film was filed before and the disc is
 * back in for what was asked for with it since (a bonus feature, another cut): then the film is
 * listed only as where it is filed, with no file of its own here.
 */
export function filmInRip(job: Job): boolean {
  const film = job.titles.find((t) => t.title_id === job.main_title);
  if (!film) return false;
  // A film this rip copies comes first, and has a file once copied. One filed before is added
  // after what the first pass copied and never has a file here, between passes too, so whether
  // anything is copying just then cannot tell the two apart.
  return film.file != null || job.titles[0] === film;
}

/** What is being copied after the film. Empty while the film itself copies; otherwise the film is safe. */
export function copyingAfterFilm(job: Job | undefined): DiscItem[] {
  return (job?.also_on_disc ?? []).filter((item) => item.state === "copying");
}

// Development and the demo: `&also=open` shows the list open from the start, for looking at it.
const STARTS_OPEN =
  (import.meta.env.DEV || demo) &&
  (new URLSearchParams(window.location.search).get("also") ?? "").split(",").includes("open");

/** The ids ticked as the app has them. */
function wantedIds(items: DiscItem[]): number[] {
  return items.filter((item) => item.state === "wanted").map((item) => item.title_id);
}

/**
 * While a film copies: what else its disc holds, to tick for copying after the film. It is an
 * offer, not a question, so it is one quiet line until it is opened or something is ticked, and
 * it never marks the drive as needing anyone.
 */
export function AlsoOnDisc({ job, progress }: { job: Job; progress: Progress | undefined }) {
  const { backend } = useApp();
  const action = useAction();
  const listId = useId();
  const items = job.also_on_disc ?? [];
  const cuts = items.filter((item) => item.kind === "cut");
  const extras = items.filter((item) => item.kind === "extra");

  const [open, setOpen] = useState(() => STARTS_OPEN || items.some((item) => item.state !== "offered"));

  // Shown at once; the app catches up a moment later. Each change sends the whole set, so ticks
  // made in quick succession need no waiting between them, and the boxes are never disabled
  // under a keyboard's focus.
  const saved = wantedIds(items);
  const savedKey = items.map((item) => `${item.title_id}:${item.state}`).join(",");
  const [ticked, setTicked] = useState<ReadonlySet<number>>(() => new Set(saved));
  const latest = useRef(saved);
  latest.current = saved;
  const flights = useRef(0);
  const missed = useRef(false);
  useEffect(() => {
    // News from the app while a change is on its way would undo the tick just made: it is
    // caught up with when the last change has been answered.
    if (flights.current > 0) missed.current = true;
    else setTicked(new Set(latest.current));
  }, [savedKey]);

  const send = (next: ReadonlySet<number>) => {
    setTicked(next);
    flights.current += 1;
    void action.run(() => backend.alsoCopy(job.id, [...next])).then((ok) => {
      flights.current -= 1;
      if (flights.current > 0) return;
      // Refused: back to what the app has.
      if (!ok || missed.current) setTicked(new Set(latest.current));
      missed.current = false;
    });
  };
  const toggle = (item: DiscItem) => {
    const next = new Set(ticked);
    if (!next.delete(item.title_id)) next.add(item.title_id);
    // Only what can still be changed is sent; the rest keeps its state whatever is said.
    send(new Set(items.filter((i) => changeable(i) && next.has(i.title_id)).map((i) => i.title_id)));
  };

  const copying = items.filter((item) => item.state === "copying");
  const waiting = items.filter((item) => changeable(item) && ticked.has(item.title_id));
  const copied = items.filter((item) => item.state === "copied").length;
  const failed = items.filter((item) => item.state === "failed").length;
  const later = copying.length > 0;
  const film = filmInRip(job);

  // How the ticks stand, in a few words, for the line when the list is shut.
  const standing = [
    later ? `copying ${copying.length} now` : null,
    waiting.length > 0
      ? later || !film
        ? `${waiting.length} more to copy`
        : `${waiting.length} to copy after the film`
      : null,
    copied > 0 ? `${copied} copied` : null,
    failed > 0 ? `${failed} could not be copied` : null,
  ].filter(Boolean);

  const list = (legend: string, group: DiscItem[]) =>
    group.length > 0 && (
      <fieldset className="ticks">
        <legend>{legend}</legend>
        <ul className="choices">
          {group.map((item) => (
            <li key={item.title_id}>
              <Tick item={item} ticked={ticked.has(item.title_id)} onToggle={() => toggle(item)} />
            </li>
          ))}
        </ul>
      </fieldset>
    );

  return (
    <section className={`namenow alsoon${open ? " alsoon--open" : ""}`} aria-label="Also on this disc">
      <div className="alsoon__head">
        {open ? (
          <div className="namenow__head">
            <h2>Also on this disc</h2>
            <p className="muted">{film ? "Tick what you want copied as well as the film." : "Tick what you want copied as well."}</p>
          </div>
        ) : (
          <p className="alsoon__line">
            <strong>Also on this disc:</strong> {alsoOnDiscWords(items)}
            {standing.length > 0 && <span className="muted"> · {standing.join(", ")}</span>}
          </p>
        )}
        <button
          type="button"
          className="btn btn--sm"
          aria-expanded={open}
          aria-controls={listId}
          onClick={() => setOpen(!open)}
        >
          {open ? "Close" : standing.length > 0 ? "Change…" : "Choose…"}
        </button>
      </div>
      {open && (
        <div className="alsoon__body" id={listId}>
          {list("Other cuts", cuts)}
          {list("Bonus features", extras)}
          {action.error && (
            <p className="review__error" role="alert">
              {action.error}
            </p>
          )}
          <p className="namenow__note">
            <Tally
              waiting={waiting}
              later={later}
              film={film}
              rate={progress?.bytes_per_sec ?? null}
              setup={progress?.setup_secs ?? null}
            />
          </p>
          {/* Said aloud without the time it adds: that follows the speed the disc is read at, so it
              changes at every tick of the copy. */}
          <p className="sr-only" aria-live="polite">
            <Tally waiting={waiting} later={later} film={film} rate={null} setup={null} />
          </p>
        </div>
      )}
    </section>
  );
}

/** Still to be decided: an item being copied, copied or tried already can't be changed. */
function changeable(item: DiscItem): boolean {
  return item.state === "offered" || item.state === "wanted";
}

/** One thing to tick: its name, how long it runs, how big it is, and how it stands once it is under way. */
function Tick({ item, ticked, onToggle }: { item: DiscItem; ticked: boolean; onToggle: () => void }) {
  const fixed = !changeable(item);
  const on = fixed ? item.state !== "failed" : ticked;
  return (
    <label className={`choice choice--tick${on ? " choice--on" : ""}${fixed ? " choice--fixed" : ""}`}>
      <input type="checkbox" checked={on} disabled={fixed} onChange={onToggle} />
      <span className="choice__what">
        <span className="choice__name">{item.name}</span>
        {item.kind === "extra" && item.group && <span className="choice__facts">{item.group}</span>}
        {item.state === "copying" && <Chip tone="busy">Copying now</Chip>}
        {item.state === "copied" && (
          <Chip tone="ok" icon="check">
            Copied
          </Chip>
        )}
        {item.state === "failed" && <Chip tone="err">Could not be copied</Chip>}
      </span>
      <span className="choice__facts choice__figure">{item.duration_secs != null ? runtime(item.duration_secs) : ""}</span>
      <span className="choice__facts choice__figure">{size(item.size_bytes)}</span>
    </label>
  );
}

/** How long MakeMKV takes to open a disc before it copies anything, when no run has said yet. */
const SETUP_SECS = 75;

/**
 * What the ticks add up to, and the one rule: ticked items are copied after the film (or, when
 * the film was filed before, after what is copying now) and before the disc comes out, so the
 * choice has to be made while the disc is still copying.
 */
function Tally({
  waiting,
  later,
  film,
  rate,
  setup,
}: {
  waiting: DiscItem[];
  later: boolean;
  film: boolean;
  rate: number | null;
  setup: number | null;
}) {
  // A size the disc didn't give would make the sum a lie, so then only the count is said.
  const known = waiting.every((item) => item.size_bytes != null);
  const bytes = waiting.reduce((sum, item) => sum + (item.size_bytes ?? 0), 0);
  // At the speed the disc is being read now, and MakeMKV opens the disc afresh for each title
  // before copying it, which on some discs takes minutes.
  const opening = waiting.length * Math.max(setup ?? SETUP_SECS, SETUP_SECS);
  const secs = known && bytes > 0 && rate ? bytes / rate + opening : null;
  const longer = secs == null ? "" : `, about ${timeLeftShort(secs)} longer`;
  const more = known && bytes > 0 ? `${size(bytes)} more to copy${longer}` : null;
  const count = waiting.length;
  const after = film ? "after the film" : "after what is copying now";
  const until = film ? "so choose before the film finishes" : "so choose before that finishes";

  if (later) {
    return (
      <>
        {film ? "The film is copied, and what you ticked is being copied now." : "What you ticked is being copied now."}{" "}
        {count > 0 && (
          <>
            <strong>{count} more ticked</strong>
            {more ? `: ${more}. ` : ". "}
          </>
        )}
        Anything you tick before this finishes is copied too, before the disc comes out.
      </>
    );
  }
  if (count === 0) {
    return (
      <>
        Anything you tick is copied {after}, before the disc comes out, {until}.
      </>
    );
  }
  return (
    <>
      <strong>{count} ticked</strong>
      {more ? `: ${more}. ` : ". "}
      {count === 1 ? "It is" : "They are"} copied {after}, before the disc comes out, {until}.
    </>
  );
}
