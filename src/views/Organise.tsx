import { useState } from "react";
import { Icon } from "../components/Icon";
import { Banner, Chip, ConfirmButton, Page, PathText, Poster, useAction, type Tone } from "../components/ui";
import { plural, relativeTo, runtime, size } from "../lib/format";
import { libraryMoved } from "../lib/libraryVersion";
import { useApp } from "../lib/store";
import type { ApplyReport, OrganisePlan, Proposal, ProposalStatus, UndoReport } from "../lib/types";

interface Group {
  status: ProposalStatus;
  title: string;
  about: string;
  tone: Tone;
  /** Shown as a count only; the files themselves are not interesting. */
  collapsed?: boolean;
}

const GROUPS: Group[] = [
  { status: "ready", title: "Ready to file", about: "Matched on name and running time.", tone: "ok" },
  {
    status: "needs_choice",
    title: "Needs a choice",
    about: "A likely match was found, but not surely enough to move the file unasked.",
    tone: "warn",
  },
  {
    status: "conflict",
    title: "Already in the library",
    about: "A file is already where this one would go. Nothing is ever replaced.",
    tone: "warn",
  },
  { status: "unmatched", title: "Not identified", about: "Nothing usable to go on.", tone: "muted" },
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
  | { at: "start" }
  | { at: "reading"; dir: string }
  | { at: "preview"; plan: OrganisePlan }
  | { at: "moving"; count: number }
  | { at: "moved"; report: ApplyReport; root: string }
  | { at: "undone"; report: UndoReport | null };

// Kept between visits to this screen: a big folder takes a while to read.
let remembered: Stage = { at: "start" };

export function Organise() {
  const { backend, state } = useApp();
  const action = useAction();
  const [stage, setStageState] = useState<Stage>(remembered);
  const setStage = (next: Stage) => {
    // Only a finished stage is worth coming back to.
    remembered = next.at === "reading" || next.at === "moving" ? { at: "start" } : next;
    setStageState(next);
  };

  const choose = async () => {
    const dir = await backend.pickFolder("Choose a folder of earlier rips");
    if (!dir) return;
    const before = stage;
    setStage({ at: "reading", dir });
    const ok = await action.run(async () => {
      setStage({ at: "preview", plan: await backend.organisePreview(dir) });
    });
    if (!ok) setStage(before);
  };

  const apply = async (plan: OrganisePlan, count: number) => {
    setStage({ at: "moving", count });
    const ok = await action.run(async () => {
      setStage({ at: "moved", report: await backend.organiseApply(), root: plan.root });
    });
    libraryMoved();
    // The preview is spent either way: some files may have moved before the failure.
    if (!ok) setStage({ at: "start" });
  };

  const undo = () =>
    void action
      .run(async () => setStage({ at: "undone", report: await backend.organiseUndo() }))
      .finally(libraryMoved);

  const hasKey = Boolean(state.settings.tmdb_credential);
  const busy = stage.at === "reading" || stage.at === "moving" || action.busy;

  return (
    <Page
      title="Organise a folder"
      actions={
        !busy && (
          <>
            {stage.at !== "moved" && (
              <ConfirmButton
                label="Undo last organise"
                confirmLabel="Put its files back"
                cancelLabel="Leave them"
                danger={false}
                onConfirm={undo}
              />
            )}
            {stage.at !== "start" && (
              <button type="button" className="btn" onClick={() => void choose()}>
                Choose another folder…
              </button>
            )}
          </>
        )
      }
    >
      {action.error && <Banner tone="err">{action.error}</Banner>}

      {stage.at === "start" && (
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
          {!hasKey && <Banner tone="warn">A TMDB key is needed to look things up. Add one in Setup first.</Banner>}
          <button type="button" className="btn btn--primary" disabled={!hasKey} onClick={() => void choose()}>
            Choose a folder…
          </button>
        </div>
      )}

      {stage.at === "reading" && (
        <div className="reading">
          <div className="spinner" aria-hidden="true" />
          <h2>Reading the folder</h2>
          <p className="muted">
            <PathText path={stage.dir} />
          </p>
          <p className="muted">
            Everything is looked up on TMDB, so a big folder can take a few minutes. Nothing is being changed.
          </p>
        </div>
      )}

      {stage.at === "preview" && <Preview plan={stage.plan} onApply={apply} />}

      {stage.at === "moving" && (
        <div className="reading">
          <div className="spinner" aria-hidden="true" />
          <h2>Moving {plural(stage.count, "file")} into your library</h2>
          <p className="muted">
            A file going to another disk is copied and checked before the original is removed, so this can
            take a while.
          </p>
        </div>
      )}

      {stage.at === "moved" && <Moved report={stage.report} root={stage.root} onUndo={undo} busy={action.busy} />}

      {stage.at === "undone" && (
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
            </>
          )}
        </div>
      )}
    </Page>
  );
}

function Preview({
  plan,
  onApply,
}: {
  plan: OrganisePlan;
  onApply: (plan: OrganisePlan, count: number) => void;
}) {
  const [asking, setAsking] = useState(false);
  const ready = plan.proposals.filter((p) => p.status === "ready").length;
  const films = plan.proposals.filter((p) => !p.tv && p.candidates.length > 0 && p.status !== "skipped").length;
  const episodes = plan.proposals.filter((p) => p.tv?.series).length;
  const totalBytes = plan.proposals.reduce((sum, p) => sum + (p.size_bytes ?? 0), 0);

  return (
    <div className="plan">
      <div className="plan__summary">
        <h2>
          {plural(plan.proposals.length, "video file")} in <PathText path={plan.root} />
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
          {ready === 0
            ? "None can be filed without a decision, so there is nothing to move yet."
            : "This is the plan. Nothing has been moved."}
        </p>
      </div>

      {ready > 0 && (
        <div className="plan__apply">
          {asking ? (
            <>
              <span className="plan__apply-text">
                <strong>Move {plural(ready, "file")} out of this folder and into your library?</strong>
                <span>Only the files under “Ready to file”. Nothing is replaced, and you can undo it afterwards.</span>
              </span>
              {/* "Not now" sits where the first button was, so a double click cancels. */}
              <button type="button" className="btn btn--primary" onClick={() => onApply(plan, ready)}>
                Move {plural(ready, "file")}
              </button>
              <button type="button" className="btn" autoFocus onClick={() => setAsking(false)}>
                Not now
              </button>
            </>
          ) : (
            <>
              <span className="plan__apply-text">
                <strong>{plural(ready, "file")} can be filed as shown</strong>
                <span>The rest stay where they are.</span>
              </span>
              <button type="button" className="btn btn--primary" onClick={() => setAsking(true)}>
                File {ready === 1 ? "it" : `these ${ready}`}…
              </button>
            </>
          )}
        </div>
      )}

      {GROUPS.map((group) => {
        const rows = plan.proposals.filter((p) => p.status === group.status);
        if (rows.length === 0) return null;
        return (
          <section className="section" key={group.status}>
            <div className="section__head">
              <h2>
                {group.title} <Chip tone={group.tone}>{rows.length}</Chip>
              </h2>
              <span className="muted">{group.about}</span>
            </div>
            {!group.collapsed && (
              <ul className="list plan__rows">
                {rows.map((row) => (
                  <PlanRow key={row.source} row={row} plan={plan} />
                ))}
              </ul>
            )}
          </section>
        );
      })}
    </div>
  );
}

/** What a file was matched to, with what the file itself says. */
function PlanRow({ row, plan }: { row: Proposal; plan: OrganisePlan }) {
  const film = row.candidates[0];
  const series = row.tv?.series ?? null;
  const posterPath = series?.poster_path ?? film?.movie.poster_path ?? null;

  let name: string | null = null;
  let kind: string | null = null;
  if (series) {
    const ep = row.tv?.episode;
    const last = row.tv?.last_episode;
    const code =
      row.tv?.season != null && ep != null
        ? `S${String(row.tv.season).padStart(2, "0")}E${String(ep).padStart(2, "0")}${last ? `–E${String(last).padStart(2, "0")}` : ""}`
        : null;
    name = `${series.name}${series.year ? ` (${series.year})` : ""}`;
    kind = code ? `Episode ${code}` : "Episode";
  } else if (film) {
    name = `${film.movie.title}${film.movie.year ? ` (${film.movie.year})` : ""}`;
    kind = "Film";
  }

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
    <li className={`planrow${name ? " planrow--matched" : ""}`}>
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
        </div>
      </div>
    </li>
  );
}

function Moved({
  report,
  root,
  onUndo,
  busy,
}: {
  report: ApplyReport;
  root: string;
  onUndo: () => void;
  busy: boolean;
}) {
  const moved = report.files.filter((f) => f.result.result === "moved");
  const already = report.files.filter((f) => f.result.result === "already_in_library");
  const failed = report.files.filter((f) => f.result.result === "failed");

  return (
    <div className="outcome">
      <h2>
        {moved.length === 0 ? "Nothing was moved" : `${plural(moved.length, "file")} filed into your library`}
      </h2>
      <p className="muted">
        From <PathText path={root} />
        {already.length > 0 &&
          `. ${plural(already.length, "file")} already had an identical copy in the library and stayed where ${already.length === 1 ? "it was" : "they were"}`}
        .
      </p>

      {failed.length > 0 && (
        <>
          <Banner tone="err">
            {plural(failed.length, "file")} could not be moved and {failed.length === 1 ? "is" : "are"} still in the
            folder.
          </Banner>
          <ul className="list plan__rows">
            {failed.map((file) => (
              <li className="planrow" key={file.source}>
                <div className="planrow__from">
                  <PathText path={relativeTo(file.source, root)} />
                </div>
                <div className="planrow__note">
                  {file.result.result === "failed" ? sentence(file.result.reason) : null}
                </div>
              </li>
            ))}
          </ul>
        </>
      )}

      {moved.length > 0 && (
        <>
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
          <div className="outcome__actions">
            <button type="button" className="btn" disabled={busy} onClick={onUndo}>
              Undo: put {moved.length === 1 ? "it" : "them"} back
            </button>
            <span className="muted">Read the folder again to deal with what's left in it.</span>
          </div>
        </>
      )}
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
