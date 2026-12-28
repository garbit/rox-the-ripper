import { useCallback, useEffect, useRef, useState, type FormEvent } from "react";
import { FilmPicker } from "../components/FilmPicker";
import { Icon } from "../components/Icon";
import {
  Banner,
  Chip,
  ConfirmButton,
  Page,
  PathText,
  Poster,
  ProgressBar,
  RevealButton,
  useAction,
  type Tone,
} from "../components/ui";
import { errorText } from "../lib/backend";
import { baseName, dayLabel, plural, relativeTo, runtime, size, timeOfDay } from "../lib/format";
import { useApp, type LibraryRun } from "../lib/store";
import type {
  ApplyReport,
  Correction,
  LastOrganise,
  MovieChoice,
  OrganisePlan,
  OrganiseStep,
  Proposal,
  ProposalStatus,
  SeriesSummary,
  UndoReport,
} from "../lib/types";

interface Group {
  status: ProposalStatus;
  title: string;
  about: string;
  tone: Tone;
  /** Shown as a count only; the files themselves are not interesting. */
  collapsed?: boolean;
}

const GROUPS: Group[] = [
  {
    status: "ready",
    title: "Ready to file",
    about: "Matched on name and running time, or approved by you.",
    tone: "ok",
  },
  {
    status: "needs_choice",
    title: "Needs a choice",
    about: "A likely match was found, but not surely enough to move the file unasked.",
    tone: "warn",
  },
  {
    status: "conflict",
    title: "Already in the library",
    about: "A file is already where this one would go. Nothing is ever replaced, so these stay here.",
    tone: "warn",
  },
  {
    status: "unmatched",
    title: "Not identified",
    about: "Nothing usable to go on. Look at the file, then say what it is.",
    tone: "muted",
  },
  {
    status: "unreadable",
    title: "Unreadable",
    about: "Usually a rip that was cut short. These are never moved.",
    tone: "err",
  },
  {
    status: "skipped",
    title: "Left in place",
    about: "Bonus material, duplicates and play-all titles.",
    tone: "muted",
    collapsed: true,
  },
  {
    status: "organised",
    title: "Already organised",
    about: "Already laid out the way your media server expects. Left alone.",
    tone: "muted",
    collapsed: true,
  },
];

type Stage =
  /** `failed` says why the last move went wrong, kept for a screen opened after it ended. */
  | { at: "start"; failed?: string }
  | { at: "reading"; dir: string }
  /** `filed` is what the last move from this folder did; `answered` counts rows given an answer by hand. */
  | { at: "preview"; plan: OrganisePlan; filed: ApplyReport | null; answered: number }
  | { at: "undone"; report: UndoReport | null };

// Kept between visits to this screen: a big folder takes a while to read. A
// move into the library carries on when the screen is left, and what it did
// is put here when it ends, for the screen to show when it is next opened.
let remembered: Stage = { at: "start" };
/** The Organise screens open now: a move ending reaches the one open then, not only the one that started it. */
const showing = new Set<(stage: Stage) => void>();
/** What a move or undo did, kept for later and shown on any Organise screen open now. */
function share(next: Stage) {
  remembered = next;
  for (const show of showing) show(next);
}

export function Organise() {
  const { backend, state, go, moving, organiseApply, organiseUndo } = useApp();
  const action = useAction();
  const [stage, setStageHere] = useState<Stage>(remembered);
  useEffect(() => {
    showing.add(setStageHere);
    return () => void showing.delete(setStageHere);
  }, []);
  // Only a finished stage is worth coming back to.
  const setStage = (next: Stage) => {
    remembered = next.at === "reading" ? { at: "start" } : next;
    setStageHere(next);
  };
  // Moving files now, from this screen or (after a reload) from before it;
  // changing a film or show belongs to the Library screen.
  const run = moving && moving.kind !== "refile" ? moving : null;
  // A film or show being renamed from the Library: no move or undo here until it is done.
  const refiling = moving?.kind === "refile";
  const [step, setStep] = useState<OrganiseStep | null>(null);
  const [stopping, setStopping] = useState(false);

  // What "undo" would undo, so the button can say so, and hide when there is nothing.
  const [last, setLast] = useState<LastOrganise | null>(null);
  const refreshLast = useCallback(() => {
    backend.organiseLast().then(setLast, () => undefined);
  }, [backend]);
  // Asked again when a move ends, wherever it was started.
  useEffect(refreshLast, [refreshLast, run == null]);

  const read = async (dir: string) => {
    const before = stage;
    setStep(null);
    setStopping(false);
    setStage({ at: "reading", dir });
    let plan: OrganisePlan | null = null;
    const ok = await action.run(async () => {
      plan = await backend.organisePreview(dir, setStep);
    });
    // Stopped, or failed: back to whatever was on screen before.
    setStage(ok && plan ? { at: "preview", plan, filed: null, answered: 0 } : before);
  };

  const choose = async () => {
    const dir = await backend.pickFolder("Choose a folder of earlier rips");
    if (dir) await read(dir);
  };

  const stop = () => {
    setStopping(true);
    void backend.organiseCancel();
  };

  // Not through `action`: the screen may have been left by the time the
  // move ends, so what it did is kept in `remembered` for when it is back.
  const apply = async (plan: OrganisePlan, count: number) => {
    action.clear();
    try {
      const report = await organiseApply(count);
      share({ at: "preview", plan: { ...plan, proposals: report.remaining }, filed: report, answered: 0 });
    } catch (error) {
      // The preview is spent if it failed: some files may have moved first.
      share({ at: "start", failed: errorText(error) });
    }
  };

  // One file given a person's own answer: its row is swapped in, and may move
  // to another group. Several can arrive in a row, so each builds on the last.
  const changed = (row: Proposal) =>
    setStageHere((now) => {
      const next: Stage =
        now.at !== "preview"
          ? now
          : {
              ...now,
              answered: now.answered + 1,
              plan: { ...now.plan, proposals: now.plan.proposals.map((p) => (p.source === row.source ? row : p)) },
            };
      remembered = next;
      return next;
    });

  const undo = async () => {
    action.clear();
    try {
      share({ at: "undone", report: await organiseUndo() });
    } catch (error) {
      share({ at: "start", failed: errorText(error) });
    }
  };

  const hasKey = Boolean(state.settings.tmdb_credential);
  const busy = stage.at === "reading" || run != null || refiling || action.busy;
  const unsaved = stage.at === "preview" ? stage.answered : 0;

  return (
    <Page
      title="Organise a folder"
      actions={
        !busy && (
          <>
            {last && (
              <ConfirmButton
                label={`Undo: ${plural(last.files, "file")}, ${dayLabel(last.created_unix).toLowerCase()} ${timeOfDay(last.created_unix)}`}
                confirmLabel={`Put ${last.files === 1 ? "it" : `all ${last.files}`} back`}
                cancelLabel="Leave them"
                danger={false}
                onConfirm={() => void undo()}
              />
            )}
            {stage.at !== "start" &&
              (unsaved > 0 ? (
                <ConfirmButton
                  label="Choose another folder…"
                  confirmLabel={`Drop my ${plural(unsaved, "answer")}`}
                  cancelLabel="Stay"
                  outlined
                  danger={false}
                  onConfirm={() => void choose()}
                />
              ) : (
                <button type="button" className="btn" onClick={() => void choose()}>
                  Choose another folder…
                </button>
              ))}
          </>
        )
      }
    >
      {action.error && <Banner tone="err">{action.error}</Banner>}
      {!run && stage.at === "start" && stage.failed && <Banner tone="err">{stage.failed}</Banner>}
      {refiling && (
        <Banner tone="info">A film or show is being changed in the Library. You can move files here once that is done.</Banner>
      )}

      {run && <Moving run={run} />}

      {!run && stage.at === "start" && (
        <div className="intro">
          <div className="intro__icon">
            <Icon name="folder" size={28} />
          </div>
          <h2>File rips you made before</h2>
          <p>
            Point RoxTheRipper at a folder of MakeMKV output or loose video files. It works out which films and
            episodes they are, and shows where each would go in your library.
          </p>
          <p className="muted">You see the whole plan first. Nothing moves until you say so, and it can be undone.</p>
          {!hasKey && (
            <Banner
              tone="warn"
              action={
                <button type="button" className="btn btn--sm" onClick={() => go("setup")}>
                  Open Setup
                </button>
              }
            >
              A TMDB key is needed to look things up.
            </Banner>
          )}
          <button type="button" className="btn btn--primary" disabled={!hasKey} onClick={() => void choose()}>
            Choose a folder…
          </button>
        </div>
      )}

      {!run && stage.at === "reading" && (
        <div className="reading">
          <h2>Reading the folder</h2>
          <p className="muted">
            <PathText path={stage.dir} />
          </p>
          <ProgressBar fraction={step && step.total > 0 ? stepFraction(step) : null} />
          <p className="reading__step">
            {step == null || step.total === 0
              ? "Finding the video files…"
              : step.stage === "reading"
                ? `Opening file ${step.done + 1} of ${step.total}`
                : `Looking up ${step.done + 1} of ${step.total} on TMDB`}
          </p>
          {step && (
            <p className="muted reading__name">
              <PathText path={relativeTo(step.name, stage.dir)} />
            </p>
          )}
          <p className="muted">
            Each file is opened, then looked up on TMDB, so a big folder can take a few minutes. Nothing is
            being changed.
          </p>
          <button type="button" className="btn" disabled={stopping} onClick={stop}>
            {stopping ? "Stopping…" : "Stop"}
          </button>
        </div>
      )}

      {!run && stage.at === "preview" && (
        <Preview
          plan={stage.plan}
          filed={stage.filed}
          onApply={(plan, count) => void apply(plan, count)}
          onChanged={changed}
          onUndo={() => void undo()}
          onReadAgain={() => void read(stage.plan.root)}
          canUndo={last != null}
          held={refiling}
        />
      )}

      {!run && stage.at === "undone" && (
        <div className="outcome">
          {stage.report == null ? (
            <Banner tone="info">There's no organise left to undo.</Banner>
          ) : (
            <>
              <h2>
                {plural(stage.report.restored, "file")} put back where{" "}
                {stage.report.restored === 1 ? "it" : "they"} came from
              </h2>
              {stage.report.left.length > 0 && (
                <>
                  <Banner tone="warn">
                    {plural(stage.report.left.length, "file")} could not be put back and{" "}
                    {stage.report.left.length === 1 ? "was" : "were"} left in the library.
                  </Banner>
                  <ul className="list plan__rows">
                    {stage.report.left.map(([path, why]) => (
                      <li className="planrow" key={path}>
                        <div className="planrow__from">
                          <PathText path={path} />
                        </div>
                        <div className="planrow__note">{sentence(why)}</div>
                      </li>
                    ))}
                  </ul>
                </>
              )}
              <div className="outcome__actions">
                <button type="button" className="btn" onClick={() => void choose()}>
                  Choose a folder…
                </button>
              </div>
            </>
          )}
        </div>
      )}
    </Page>
  );
}

/** Files going into the library, or being put back, with how far it has got when this window knows. */
function Moving({ run }: { run: LibraryRun }) {
  const step = run.step?.stage === "moving" ? run.step : null;
  if (run.kind === "undo") {
    return (
      <div className="reading">
        <h2>Putting the files back where they came from</h2>
        <ProgressBar fraction={null} />
        <p className="muted">You can leave this screen: it carries on, and the sidebar shows it until it is done.</p>
      </div>
    );
  }
  return (
    <div className="reading">
      <h2>{run.count != null ? `Moving ${plural(run.count, "file")} into your library` : "Moving files into your library"}</h2>
      <ProgressBar fraction={step && step.total > 0 ? stepFraction(step) : null} />
      {step && (
        <>
          <p className="reading__step">
            File {Math.min(step.done + 1, step.total)} of {step.total}
          </p>
          <p className="muted reading__name">
            <PathText path={baseName(step.name)} />
          </p>
        </>
      )}
      <p className="muted">
        A file going to another disk is copied and checked before the original is removed, so this can take a
        while. It can be undone afterwards.
      </p>
      <p className="muted">
        You can leave this screen: the move carries on, and the sidebar shows it until it is done.
      </p>
    </div>
  );
}

/** How far along a step is, counting the part-done file when its size is known. */
function stepFraction(step: OrganiseStep): number {
  const part = step.stage === "moving" && step.bytes_total > 0 ? step.bytes_done / step.bytes_total : 0;
  return Math.min(1, (step.done + part) / step.total);
}

/** The folder a file sits in. */
function folderOf(path: string): string {
  return path.replace(/[\\/][^\\/]*$/, "");
}

/** Files in the same folder as one just named an episode, to number on from it. */
interface Run {
  folder: string;
  seriesId: number;
  seriesName: string;
  season: number;
  /** The episode number the first of `sources` would get. */
  from: number;
  sources: string[];
}

/** What a row is called once it has an answer. */
function rowName(row: Proposal): string | null {
  const series = row.tv?.series;
  if (series) {
    const code = episodeCode(row);
    return `${series.name}${code ? ` ${code}` : ""}`;
  }
  const film = row.candidates[0]?.movie;
  return film ? `${film.title}${film.year ? ` (${film.year})` : ""}` : null;
}

function episodeCode(row: Proposal): string | null {
  const pad = (n: number) => String(n).padStart(2, "0");
  const tv = row.tv;
  if (tv?.season == null || tv.episode == null) return null;
  return `S${pad(tv.season)}E${pad(tv.episode)}${tv.last_episode ? `–E${pad(tv.last_episode)}` : ""}`;
}

function Preview({
  plan,
  filed,
  onApply,
  onChanged,
  onUndo,
  onReadAgain,
  canUndo,
  held,
}: {
  plan: OrganisePlan;
  filed: ApplyReport | null;
  onApply: (plan: OrganisePlan, count: number) => void;
  onChanged: (row: Proposal) => void;
  onUndo: () => void;
  onReadAgain: () => void;
  canUndo: boolean;
  /** Something else is moving files in the library, so nothing can be moved from here yet. */
  held: boolean;
}) {
  const { backend } = useApp();
  const numbering = useAction();
  const [asking, setAsking] = useState(false);
  /** The file whose answer is being changed, and which part of it; one at a time. */
  const [editing, setEditing] = useState<{ source: string; part: Part } | null>(null);
  /** Groups shown only as a count, opened to see their files. */
  const [opened, setOpened] = useState<Set<ProposalStatus>>(new Set());
  /** What the last answer did, said where it can be seen: the row itself has moved. */
  const [notice, setNotice] = useState<string | null>(null);
  const [flash, setFlash] = useState<string | null>(null);
  const [run, setRun] = useState<Run | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => void (timer.current && clearTimeout(timer.current)), []);

  const ready = plan.proposals.filter((p) => p.status === "ready").length;
  const undecided = plan.proposals.filter((p) => p.status === "needs_choice" || p.status === "unmatched").length;
  const films = plan.proposals.filter((p) => !p.tv && p.candidates.length > 0 && p.status !== "skipped").length;
  const episodes = plan.proposals.filter((p) => p.tv?.series).length;
  const totalBytes = plan.proposals.reduce((sum, p) => sum + (p.size_bytes ?? 0), 0);

  const say = (text: string | null, source: string) => {
    setNotice(text);
    setFlash(source);
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => {
      setNotice(null);
      setFlash(null);
    }, 6000);
  };

  const answered = (next: Proposal, correction: Correction) => {
    setEditing(null);
    onChanged(next);
    const name = rowName(next) ?? baseName(next.source);
    say(
      next.status === "ready"
        ? `${name} is now under “Ready to file”.`
        : next.status === "skipped"
          ? `${baseName(next.source)} will be left where it is.`
          : next.status === "conflict"
            ? next.note === CLASH_HERE
              ? `Another file in this folder is already going where ${name} would go.`
              : `${name} is already in the library, so it stays here.`
            : null,
      next.source,
    );
    // An episode named by hand: offer to number the rest of its folder on from it.
    setRun(null);
    const tv = next.tv;
    if (correction.kind !== "episode" || next.status !== "ready" || !tv?.series || tv.season == null || tv.episode == null) return;
    const folder = folderOf(next.source);
    const after = plan.proposals
      .filter(
        (p) =>
          folderOf(p.source) === folder &&
          p.source > next.source &&
          (p.status === "unmatched" || p.status === "needs_choice"),
      )
      .map((p) => p.source);
    if (after.length > 0) {
      setRun({
        folder,
        seriesId: tv.series.id,
        seriesName: tv.series.name,
        season: tv.season,
        from: (tv.last_episode ?? tv.episode) + 1,
        sources: after,
      });
    }
  };

  const numberOn = (wanted: Run) =>
    void numbering.run(async () => {
      let episode = wanted.from;
      for (const source of wanted.sources) {
        const row = await backend.organiseCorrect(source, {
          kind: "episode",
          series_id: wanted.seriesId,
          season: wanted.season,
          episode,
        });
        onChanged(row);
        episode += 1;
      }
      setRun(null);
      say(`${plural(wanted.sources.length, "more episode")} of ${wanted.seriesName} are now under “Ready to file”.`, "");
    });

  const pad = (n: number) => String(n).padStart(2, "0");

  return (
    <div className="plan">
      <div className="plan__summary">
        <h2>
          {plural(plan.proposals.length, "video file")} {filed ? "still " : ""}in <PathText path={plan.root} />
        </h2>
        <p className="muted">
          {[
            films > 0 ? plural(films, "film") : null,
            episodes > 0 ? plural(episodes, "TV episode") : null,
            totalBytes > 0 ? `${size(totalBytes)} in all` : null,
          ]
            .filter(Boolean)
            .join(" · ")}
          {films + episodes > 0 && ". "}
          {filed ? "Nothing else has been moved." : "This is the plan. Nothing has been moved."}
        </p>
      </div>

      {filed && <Filed report={filed} onUndo={onUndo} onReadAgain={onReadAgain} canUndo={canUndo && !held} />}

      {/* Stays in view while the list scrolls: answers given far down the page land here. */}
      <div className="plan__top">
        <div className={`plan__apply${ready === 0 ? " plan__apply--idle" : ""}`}>
          {ready === 0 ? (
            <span className="plan__apply-text">
              <strong>Nothing is ready to file{filed ? " now" : " yet"}</strong>
              <span>
                {notice ??
                  (undecided > 0
                    ? `${plural(undecided, "file")} below ${undecided === 1 ? "needs" : "need"} an answer from you first.`
                    : "Nothing here can be filed.")}
              </span>
            </span>
          ) : asking ? (
            <>
              <span className="plan__apply-text">
                <strong>Move {plural(ready, "file")} out of this folder and into your library?</strong>
                <span>Only the files under “Ready to file”. Nothing is replaced, and you can undo it afterwards.</span>
              </span>
              {/* "Not now" sits where the first button was, so a double click cancels. */}
              <button type="button" className="btn btn--primary" disabled={held} onClick={() => onApply(plan, ready)}>
                Move {plural(ready, "file")}
              </button>
              <button type="button" className="btn" autoFocus onClick={() => setAsking(false)}>
                Not now
              </button>
            </>
          ) : (
            <>
              <span className="plan__apply-text">
                <strong>{plural(ready, "file")} ready to file</strong>
                <span role="status">
                  {notice ??
                    (undecided > 0
                      ? `${plural(undecided, "other")} ${undecided === 1 ? "needs" : "need"} an answer from you, and ${undecided === 1 ? "stays" : "stay"} here until then.`
                      : "The rest stay where they are.")}
                </span>
              </span>
              <button type="button" className="btn btn--primary" disabled={held} onClick={() => setAsking(true)}>
                Move {ready === 1 ? "it" : `these ${ready}`} into the library…
              </button>
            </>
          )}
        </div>

        {run && (
          <div className="plan__apply plan__apply--offer">
            <span className="plan__apply-text">
              <strong>
                Number the {run.sources.length === 1 ? "next file" : `next ${run.sources.length} files`} in{" "}
                {baseName(run.folder)} on from it?
              </strong>
              <span>
                {run.sources.length === 1
                  ? `It would be ${run.seriesName} S${pad(run.season)}E${pad(run.from)}.`
                  : `In file order, they would be ${run.seriesName} S${pad(run.season)}E${pad(run.from)} to E${pad(run.from + run.sources.length - 1)}.`}{" "}
                Each can still be changed afterwards.
                {numbering.error && <span className="review__error"> {sentence(numbering.error)}</span>}
              </span>
            </span>
            <button type="button" className="btn" disabled={numbering.busy} onClick={() => numberOn(run)}>
              {numbering.busy ? "Numbering…" : "Number them"}
            </button>
            <button type="button" className="btn btn--quiet" disabled={numbering.busy} onClick={() => setRun(null)}>
              No
            </button>
          </div>
        )}
      </div>

      {GROUPS.map((group) => {
        const rows = plan.proposals.filter((p) => p.status === group.status);
        if (rows.length === 0) return null;
        const shown = !group.collapsed || opened.has(group.status);
        return (
          <section className="section" key={group.status}>
            <div className="section__head">
              <h2>
                {group.title} <Chip tone={group.tone}>{rows.length}</Chip>
              </h2>
              <span className="muted">{group.about}</span>
              {group.collapsed && (
                <button
                  type="button"
                  className="link"
                  onClick={() =>
                    setOpened((now) => {
                      const next = new Set(now);
                      if (shown) next.delete(group.status);
                      else next.add(group.status);
                      return next;
                    })
                  }
                >
                  {shown ? "Hide" : rows.length === 1 ? "Show it" : "Show them"}
                </button>
              )}
            </div>
            {shown && (
              <ul className="list plan__rows">
                {rows.map((row) => (
                  <PlanRow
                    key={row.source}
                    row={row}
                    plan={plan}
                    flash={flash === row.source}
                    editing={editing?.source === row.source ? editing.part : null}
                    onEdit={(part) => setEditing(part ? { source: row.source, part } : null)}
                    onAnswered={answered}
                  />
                ))}
              </ul>
            )}
          </section>
        );
      })}
    </div>
  );
}

/** Files whose answer a person can change. Organised files are left alone and unreadable ones never move. */
const CHANGEABLE = new Set<ProposalStatus>(["ready", "needs_choice", "conflict", "unmatched", "skipped"]);

/**
 * The note `correct` in rox-core's organise.rs gives a file going where another
 * file in the same plan is already going. Kept word for word in step with it.
 */
const CLASH_HERE = "another file in this folder is already going there";

/** Which part of a row's answer is being changed: what the file is, or its file name. */
type Part = "what" | "name";

/** What a file was matched to, with what the file itself says, and a way to put it right. */
function PlanRow({
  row,
  plan,
  flash,
  editing,
  onEdit,
  onAnswered,
}: {
  row: Proposal;
  plan: OrganisePlan;
  flash: boolean;
  editing: Part | null;
  onEdit: (part: Part | null) => void;
  onAnswered: (row: Proposal, correction: Correction) => void;
}) {
  const { backend } = useApp();
  const action = useAction();
  const film = row.candidates[0];
  const series = row.tv?.series ?? null;
  const posterPath = series?.poster_path ?? film?.movie.poster_path ?? null;

  let name: string | null = null;
  let kind: string | null = null;
  if (series) {
    const code = episodeCode(row);
    name = `${series.name}${series.year ? ` (${series.year})` : ""}`;
    kind = code ? `Episode ${code}` : "Episode";
  } else if (film) {
    name = `${film.movie.title}${film.movie.year ? ` (${film.movie.year})` : ""}`;
    kind = "Film";
  }

  // In the way of another file in this folder, not of one in the library.
  const clashHere = row.note === CLASH_HERE;
  const guess = guessFor(row);
  const send = (correction: Correction) =>
    void action.run(async () => onAnswered(await backend.organiseCorrect(row.source, correction), correction));

  const facts = [
    row.duration_secs != null ? runtime(row.duration_secs) : null,
    row.size_bytes ? size(row.size_bytes) : null,
    film && !series && film.runtime_mins
      ? film.runtime_delta_mins != null && film.runtime_delta_mins < 2
        ? `fits the film's ${film.runtime_mins} min`
        : `film is listed at ${film.runtime_mins} min`
      : null,
    row.embedded_title && row.embedded_title !== name ? `titled “${row.embedded_title}” inside` : null,
  ].filter(Boolean);

  return (
    <li className={`planrow${name ? " planrow--matched" : ""}${flash ? " planrow--flash" : ""}`}>
      {name && <Poster path={posterPath} title={name} size="sm" />}
      <div className="planrow__main">
        <div className="planrow__what">
          {name && (
            <div className="planrow__name">
              <strong>{name}</strong>
              {kind && <span className="planrow__kind">{kind}</span>}
            </div>
          )}
          {facts.length > 0 && <div className="planrow__facts">{facts.join(" · ")}</div>}
        </div>
        <div className="planrow__where">
          <div className="planrow__from">
            <PathText path={relativeTo(row.source, plan.root)} />
          </div>
          {row.target && (
            <div className="planrow__to">
              <Icon name="arrow" size={14} />
              <PathText path={inLibrary(row.target, plan)} />
            </div>
          )}
          {row.note && <div className="planrow__note">{sentence(row.note)}</div>}
          {row.status === "conflict" &&
            (row.tv && !clashHere ? (
              // Renaming keeps the episode code, so a renamed episode is still in the way.
              <div className="planrow__note">
                Compare the two. If this is a different episode, change it. Otherwise leave it here: the library
                already has this episode.
              </div>
            ) : (
              // Another file in the plan going to the same place: a new name clears it, for an episode too.
              <div className="planrow__note">
                {clashHere ? "" : "Compare the two. "}If this is a different {row.tv ? "episode" : "film"}, change it. To
                keep both,{" "}
                {row.target ? (
                  <button type="button" className="link" disabled={action.busy} onClick={() => onEdit("name")}>
                    rename this one
                  </button>
                ) : (
                  "rename this one"
                )}
                .
              </div>
            ))}
        </div>
      </div>
      {!editing && (
        <div className="planrow__actions">
          {CHANGEABLE.has(row.status) && (
            <>
              {guess && (
                <button type="button" className="btn btn--sm" disabled={action.busy} onClick={() => send(guess)}>
                  {action.busy ? "Checking…" : "Yes, that's right"}
                </button>
              )}
              <button type="button" className="btn btn--sm btn--quiet" disabled={action.busy} onClick={() => onEdit("what")}>
                {name ? "Change…" : "Say what it is…"}
              </button>
              {row.target && (
                <button type="button" className="btn btn--sm btn--quiet" disabled={action.busy} onClick={() => onEdit("name")}>
                  Rename…
                </button>
              )}
              {row.status !== "skipped" && (
                <button
                  type="button"
                  className="btn btn--sm btn--quiet"
                  disabled={action.busy}
                  onClick={() => send({ kind: "leave" })}
                  title="Don't move this file. It stays where it is."
                >
                  Leave it here
                </button>
              )}
            </>
          )}
          <RevealButton path={row.source} label="Show file" />
          {row.status === "conflict" && row.target && !clashHere && (
            <RevealButton path={row.target} label="Show the one in the library" />
          )}
          {action.error && <span className="review__error">{sentence(action.error)}</span>}
        </div>
      )}
      {editing && <RowEditor row={row} part={editing} onAnswered={onAnswered} onCancel={() => onEdit(null)} />}
    </li>
  );
}

/**
 * The planner's guess for a file that needs a check, as an answer a person
 * can agree to in one click. Null when there is no whole guess to agree to.
 */
function guessFor(row: Proposal): Correction | null {
  if (row.status !== "needs_choice" || !row.target) return null;
  const series = row.tv?.series;
  if (series && row.tv?.season != null && row.tv.episode != null) {
    return {
      kind: "episode",
      series_id: series.id,
      season: row.tv.season,
      episode: row.tv.episode,
      last_episode: row.tv.last_episode,
    };
  }
  const film = row.candidates[0]?.movie;
  if (!row.tv && film) {
    return {
      kind: "film",
      choice: { tmdb_id: film.id, title: film.title, year: film.year, poster_path: film.poster_path },
    };
  }
  return null;
}

type Mode = "film" | "episode";

/** The file name of a path without its extension. */
function stem(path: string): string {
  return baseName(path).replace(/[.][^.]+$/, "");
}

/** Names that say nothing about what a file is: nothing worth searching for. */
const SAYS_NOTHING = /^(dvd[ _-]?video|video[ _-]?ts|bdmv|disc[ _-]?\d*|untitled|title[ _-]?t?\d*|\d+)$/i;

/** What to search TMDB for first: the film it was matched to, else what the file says about itself. */
function firstQuery(row: Proposal): string {
  const film = row.candidates[0]?.movie.title;
  if (film) return film;
  if (row.embedded_title && !SAYS_NOTHING.test(row.embedded_title.trim())) return row.embedded_title;
  // A MakeMKV file is named after its title number; its folder is named after the disc.
  const parts = row.source.split(/[\\/]/);
  const file = stem(row.source);
  const name = (/^title_t\d+$/i.test(file) ? (parts[parts.length - 2] ?? file) : file).replace(/[._]+/g, " ").trim();
  return SAYS_NOTHING.test(name) ? "" : name;
}

/** Give one file a film or episode from TMDB, or a file name of its own. */
function RowEditor({
  row,
  part,
  onAnswered,
  onCancel,
}: {
  row: Proposal;
  part: Part;
  onAnswered: (row: Proposal, correction: Correction) => void;
  onCancel: () => void;
}) {
  const { backend } = useApp();
  const action = useAction();
  const [mode, setMode] = useState<Mode>(row.tv ? "episode" : "film");
  const [film, setFilm] = useState<MovieChoice | null>(null);

  const send = (correction: Correction) =>
    void action.run(async () => onAnswered(await backend.organiseCorrect(row.source, correction), correction));

  const tabs: [Mode, string][] = [
    ["film", "A film"],
    ["episode", "A TV episode"],
  ];
  const query = firstQuery(row);

  return (
    <div className="planrow__editor">
      {part === "name" ? (
        <NameForm row={row} busy={action.busy} onSend={send} />
      ) : (
        <>
          <div className="planrow__tabs" role="tablist" aria-label="What this file is">
            {tabs.map(([value, label]) => (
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

          {mode === "film" && (
            <>
              <FilmPicker
                candidates={row.tv ? [] : row.candidates}
                initialQuery={query}
                picked={film}
                onPick={setFilm}
                limit={6}
                disabled={action.busy}
                autoFocus
                emptyHint={query ? undefined : "Type the film's title and search."}
              />
              <div>
                <button
                  type="button"
                  className="btn btn--sm btn--primary"
                  disabled={film == null || action.busy}
                  onClick={() => film && send({ kind: "film", choice: film })}
                >
                  Use this film
                </button>
              </div>
            </>
          )}
          {mode === "episode" && <EpisodeForm row={row} busy={action.busy} onSend={send} />}
        </>
      )}

      {action.error && <p className="review__error">{sentence(action.error)}</p>}
      <div className="planrow__editor-actions">
        <button type="button" className="btn btn--sm btn--quiet" onClick={onCancel}>
          Cancel
        </button>
        {action.busy && <span className="muted">Working it out…</span>}
      </div>
    </div>
  );
}

function EpisodeForm({
  row,
  busy,
  onSend,
}: {
  row: Proposal;
  busy: boolean;
  onSend: (correction: Correction) => void;
}) {
  const { backend } = useApp();
  const searching = useAction();
  const known = row.tv?.series ?? null;
  const [query, setQuery] = useState(known?.name ?? firstQuery(row));
  const [results, setResults] = useState<SeriesSummary[] | null>(null);
  const [series, setSeries] = useState<SeriesSummary | null>(known);
  const [season, setSeason] = useState(String(row.tv?.season ?? 1));
  const [episode, setEpisode] = useState(row.tv?.episode != null ? String(row.tv.episode) : "");
  const [last, setLast] = useState(row.tv?.last_episode != null ? String(row.tv.last_episode) : "");

  const find = (text: string) => {
    if (text.trim()) void searching.run(async () => setResults(await backend.searchSeries(text.trim())));
  };
  const search = (event: FormEvent) => {
    event.preventDefault();
    find(query);
  };
  // With no series to start from, look up what the file is called straight away.
  useEffect(() => (known ? undefined : find(query)), []);
  const number = (text: string) => (/^\d+$/.test(text.trim()) ? Number(text.trim()) : null);
  const seasonNo = number(season);
  const episodeNo = number(episode);
  const lastNo = last.trim() ? number(last) : null;
  const ready = series != null && seasonNo != null && episodeNo != null && episodeNo > 0 && (!last.trim() || lastNo != null);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!ready || series == null || seasonNo == null || episodeNo == null) return;
    onSend({ kind: "episode", series_id: series.id, season: seasonNo, episode: episodeNo, last_episode: lastNo });
  };

  const listed = [...(known && !results?.some((s) => s.id === known.id) ? [known] : []), ...(results ?? [])].slice(0, 6);

  return (
    <div className="planrow__episode">
      <form className="search" onSubmit={search} role="search">
        <Icon name="search" size={15} />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search TMDB for the series"
          aria-label="Search TMDB for the series"
          spellCheck={false}
          autoFocus={known == null}
        />
        <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
          {searching.busy ? "Searching…" : "Search"}
        </button>
      </form>
      {searching.error && <p className="review__error">{sentence(searching.error)}</p>}
      {results && results.length === 0 && <p className="muted">Nothing found. Try another spelling.</p>}
      {listed.length > 0 && (
        <ul className="choices">
          {listed.map((s) => (
            <li key={s.id}>
              <label className={`choice${series?.id === s.id ? " choice--on" : ""}`}>
                <input
                  type="radio"
                  name={`series-${row.source}`}
                  checked={series?.id === s.id}
                  onChange={() => setSeries(s)}
                />
                <span className="choice__name">{s.name}</span>
                <span className="choice__facts">{s.year ?? ""}</span>
              </label>
            </li>
          ))}
        </ul>
      )}
      <form className="planrow__numbers" onSubmit={submit}>
        <label>
          Season
          <input className="input" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} />
        </label>
        <label>
          Episode
          <input className="input" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} />
        </label>
        <label title="For a file that holds several episodes in a row">
          <span>
            To episode <span className="muted">(optional)</span>
          </span>
          <input className="input" inputMode="numeric" value={last} onChange={(e) => setLast(e.target.value)} />
        </label>
        <button type="submit" className="btn btn--sm btn--primary" disabled={!ready || busy}>
          Use this episode
        </button>
      </form>
      {!series && <p className="muted">Search for the series and pick it, then give the episode number.</p>}
    </div>
  );
}

function NameForm({
  row,
  busy,
  onSend,
}: {
  row: Proposal;
  busy: boolean;
  onSend: (correction: Correction) => void;
}) {
  const [name, setName] = useState(row.target ? stem(row.target) : "");
  const extension = row.source.match(/\.[^./\\]+$/)?.[0] ?? "";
  if (!row.target) return null;
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (name.trim()) onSend({ kind: "rename", name });
  };
  return (
    <form className="planrow__name-form" onSubmit={submit}>
      <label>
        File name in the library
        <span className="planrow__name-input">
          <input
            className="input"
            value={name}
            onChange={(e) => setName(e.target.value)}
            spellCheck={false}
            autoFocus
          />
          <span className="muted">{extension}</span>
        </span>
      </label>
      <p className="muted">
        It stays in the same folder. Media servers read the film or episode from the folder and the
        episode number, so keep an episode's S01E01 code in its name.
      </p>
      <div>
        <button type="submit" className="btn btn--sm btn--primary" disabled={busy || !name.trim() || name === stem(row.target)}>
          Rename
        </button>
      </div>
    </form>
  );
}

/** What the last move from this folder did, above the files still to deal with. */
function Filed({
  report,
  onUndo,
  onReadAgain,
  canUndo,
}: {
  report: ApplyReport;
  onUndo: () => void;
  onReadAgain: () => void;
  canUndo: boolean;
}) {
  const [listed, setListed] = useState(false);
  const moved = report.files.filter((f) => f.result.result === "moved");
  const already = report.files.filter((f) => f.result.result === "already_in_library");
  const failed = report.files.filter((f) => f.result.result === "failed");
  const left = report.remaining.filter((p) => p.status !== "organised").length;

  return (
    <div className="outcome plan__filed">
      <h2>
        <Icon name="check" size={16} />{" "}
        {moved.length === 0 ? "Nothing was moved" : `${plural(moved.length, "file")} filed into your library`}
      </h2>
      <p className="muted">
        {already.length > 0 &&
          `${plural(already.length, "file")} already had an identical copy in the library and stayed where ${already.length === 1 ? "it was" : "they were"}. `}
        {left === 0
          ? "Nothing is left in this folder to deal with."
          : `${plural(left, "file")} ${left === 1 ? "is" : "are"} still in the folder, listed below: answer ${left === 1 ? "it" : "them"} and move ${left === 1 ? "it" : "them"} in the same way.`}
      </p>

      {failed.length > 0 && (
        <Banner tone="err">
          {plural(failed.length, "file")} could not be moved and {failed.length === 1 ? "is" : "are"} still in the
          folder, under “Ready to file”, with the reason beside {failed.length === 1 ? "it" : "each"}.
        </Banner>
      )}

      {listed && moved.length > 0 && (
        <ul className="list plan__rows">
          {moved.map((file) => (
            <li className="planrow" key={file.source}>
              <div className="planrow__to">
                <Icon name="check" size={14} />
                <PathText path={file.target} />
              </div>
            </li>
          ))}
        </ul>
      )}

      <div className="outcome__actions">
        {moved.length > 0 && canUndo && (
          <ConfirmButton
            label={`Undo: put ${moved.length === 1 ? "it" : "them"} back`}
            confirmLabel={`Put ${moved.length === 1 ? "it" : `all ${moved.length}`} back`}
            cancelLabel="Leave them"
            outlined
            danger={false}
            onConfirm={onUndo}
          />
        )}
        {moved.length > 0 && (
          <button type="button" className="btn btn--quiet" onClick={() => setListed((now) => !now)}>
            {listed ? "Hide where they went" : "Show where they went"}
          </button>
        )}
        <button
          type="button"
          className="btn btn--quiet"
          onClick={onReadAgain}
          title="Look at the folder afresh: for when files in it were changed outside RoxTheRipper"
        >
          Read the folder again
        </button>
      </div>
    </div>
  );
}

/** A target as `Films/…` or `Shows/…`, whichever library it is under. */
function inLibrary(target: string, plan: OrganisePlan): string {
  for (const [name, root] of [
    ["Films", plan.movies_root],
    ["Shows", plan.shows_root],
  ] as const) {
    const inside = relativeTo(target, root);
    if (inside !== target) return `${name}/${inside}`;
  }
  return target;
}

function sentence(note: string): string {
  const text = note.charAt(0).toUpperCase() + note.slice(1);
  return /[.!?]$/.test(text) ? text : `${text}.`;
}
