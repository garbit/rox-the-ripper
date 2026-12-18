import { useEffect, useRef, useState } from "react";
import { runtime, size } from "../lib/format";
import { useApp } from "../lib/store";
import type { CopyFacts, IfFilmFiled, InTheWay, Job } from "../lib/types";
import { ConfirmButton, RevealButton, useAction } from "./ui";

/** A picture's height as people say it: `DVD quality (576p)`, `Full HD (1080p)`. */
export function pictureName(height: number | null): string | null {
  if (height == null) return null;
  const kind = height >= 2000 ? "4K" : height >= 1000 ? "Full HD" : height >= 700 ? "HD" : "DVD quality";
  return `${kind} (${height}p)`;
}

function facts(copy: CopyFacts): string {
  const parts = [
    pictureName(copy.height),
    copy.size_bytes != null ? size(copy.size_bytes) : null,
    copy.duration_secs != null ? runtime(copy.duration_secs) : null,
  ].filter(Boolean);
  return parts.length > 0 ? parts.join(" · ") : "Nothing could be read from it";
}

/** Which copy has the larger picture, in a sentence; nothing when that isn't known. */
export function sharper(way: InTheWay): "rip" | "filed" | "same" | null {
  const { height: mine } = way.rip;
  const { height: theirs } = way.filed;
  if (mine == null || theirs == null) return null;
  return mine > theirs ? "rip" : mine < theirs ? "filed" : "same";
}

function verdict(way: InTheWay, rip: string): string {
  switch (sharper(way)) {
    case "rip":
      return `${rip} has the sharper picture.`;
    case "filed":
      return "The copy in your library has the sharper picture.";
    case "same":
      return "Both have the same size of picture.";
    default:
      return "";
  }
}

/**
 * True when the rip runs so much shorter or longer than the filed copy that it is more
 * likely another disc of the film than the same film again. A PAL DVD runs about 4%
 * shorter than the Blu-ray of the same film, which is not that.
 */
export function likelyAnotherPart(way: InTheWay): boolean {
  const mine = way.rip.duration_secs;
  const theirs = way.filed.duration_secs;
  if (mine == null || theirs == null) return false;
  return Math.abs(mine - theirs) > Math.max(mine, theirs) * 0.08;
}

/** The two copies side by side. */
function Copies({ way, rip }: { way: InTheWay; rip: string }) {
  return (
    <dl className="copies">
      <div>
        <dt>In your library</dt>
        <dd>{facts(way.filed)}</dd>
        <dd>
          <RevealButton path={way.path} label="Show" />
        </dd>
      </div>
      <div>
        <dt>{rip}</dt>
        <dd>{facts(way.rip)}</dd>
      </div>
    </dl>
  );
}

/** The copy in the way of a rip in review, read from both files. */
export function useInTheWay(job: Job): InTheWay | null {
  const { backend } = useApp();
  const [way, setWay] = useState<InTheWay | null>(null);
  const eligible = job.review === "conflict" && job.kind === "movie";
  useEffect(() => {
    setWay(null);
    if (!eligible) return;
    let live = true;
    backend.inTheWay(job.id).then(
      (found) => live && setWay(found),
      () => undefined,
    );
    return () => {
      live = false;
    };
  }, [backend, job.id, eligible]);
  return way;
}

/**
 * A rip in review because its film is already in the library as another copy: the two
 * side by side, and the choice between putting this one in its place and keeping both.
 */
export function WhichCopy({ way, job, onFiled }: { way: InTheWay; job: Job; onFiled: () => void }) {
  const { backend } = useApp();
  const action = useAction();
  const settle = (how: IfFilmFiled) =>
    void action.run(() => backend.setIfFiled(job.id, how)).then((ok) => {
      if (ok) onFiled();
    });
  const better = sharper(way) === "rip";
  return (
    <section className="review__block review__offer">
      <h3>Is this another copy of the same film?</h3>
      <p className="muted">
        Your library already has this film. {verdict(way, "This rip")} Keep whichever you'd rather watch, or both: nothing in
        your library changes until you say.
      </p>
      <Copies way={way} rip="This rip" />
      <div className="review__actions">
        <ConfirmButton
          label="Replace the library's copy"
          icon="check"
          outlined={!better}
          primary={better}
          cancelLabel="Not now"
          confirmLabel="Replace it with this rip"
          disabled={action.busy}
          onConfirm={() => settle("replace")}
        />
        <button type="button" className="btn" disabled={action.busy} onClick={() => settle("keep_both")}>
          Keep both
        </button>
        {action.error && <span className="review__error">{action.error}</span>}
      </div>
      <p className="muted">
        Replacing deletes the library's copy once this one is safely in its place. Keeping both files this one
        beside it as a second version of the film.
      </p>
    </section>
  );
}

/**
 * A film being copied that the library already has as another copy: says so, and takes
 * the answer now so the rip files itself when it is done.
 */
export function CopyWhileRipping({ job, bring = false }: { job: Job; bring?: boolean }) {
  const { backend } = useApp();
  const action = useAction();
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    if (bring) box.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [bring]);
  const way = job.in_the_way;
  if (!way) return null;

  const said = job.if_filed ?? null;
  const say = (how: IfFilmFiled | null) => void action.run(() => backend.setIfFiled(job.id, how));
  const options: [IfFilmFiled | null, string, string][] = [
    [null, "Ask me when it's done", "It waits in Needs review, and your library stays as it is"],
    ["replace", "Replace the library's copy", "The copy in your library is deleted once this one is in its place"],
    ["keep_both", "Keep both", "This one is filed beside it as a second version of the film"],
  ];
  return (
    <section className="namenow" ref={box} aria-label="This film is already in your library">
      <div className="namenow__head">
        <h2>Your library already has this film</h2>
        <p className="muted">
          {verdict(way, "This disc")} The disc is being copied all the same, so you can choose which copy to keep.
        </p>
      </div>
      <Copies way={way} rip="This disc" />
      <div className="namenow__then">
        <h3>When the copy finishes</h3>
        <ul className="choices">
          {options.map(([how, name, what]) => (
            <li key={how ?? "ask"}>
              <label className={`choice${said === how ? " choice--on" : ""}`}>
                <input
                  type="radio"
                  name={`copy-${job.id}`}
                  checked={said === how}
                  disabled={action.busy}
                  onChange={() => say(how)}
                />
                <span className="choice__name">{name}</span>
                <span className="choice__facts">{what}</span>
              </label>
            </li>
          ))}
        </ul>
        {action.error && <p className="review__error">{action.error}</p>}
      </div>
    </section>
  );
}

/** True for a film's disc that was not ripped because the library already has the film. */
export function passedOver(job: Job): boolean {
  return (
    job.state === "done" &&
    job.kind === "movie" &&
    job.rip_started_at == null &&
    (job.note ?? "").startsWith("Already in the library")
  );
}
