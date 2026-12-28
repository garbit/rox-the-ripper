import { TMDB_REFUSED } from "../lib/copy";
import { jobName, percent } from "../lib/format";
import { reviewQueue, useApp, type LibraryRun, type View } from "../lib/store";
import type { Job, Progress, Status } from "../lib/types";
import { copyingAfterFilm } from "./AlsoOnDisc";
import { Icon, type IconName } from "./Icon";
import { updateLine } from "./Updates";

interface Item {
  view: View;
  label: string;
  icon: IconName;
}

const MAIN: Item[] = [
  { view: "rip", label: "Rip", icon: "disc" },
  { view: "review", label: "Needs review", icon: "inbox" },
  { view: "history", label: "History", icon: "clock" },
  { view: "organise", label: "Organise a folder", icon: "folder" },
  { view: "library", label: "Library", icon: "film" },
];

const FOOT: Item[] = [
  { view: "setup", label: "Setup", icon: "checklist" },
  { view: "settings", label: "Settings", icon: "sliders" },
  { view: "about", label: "About", icon: "info" },
];

/** The drive's state in a few words, for the strip at the foot of the sidebar. */
function nowLine(
  status: Status,
  job: Job | undefined,
  progress: Progress | undefined,
): { text: string; tone: "idle" | "busy" | "attention"; fraction: number | null } {
  const idle = (text: string) => ({ text, tone: "idle" as const, fraction: null });
  const { activity } = status;
  switch (activity.kind) {
    case "starting":
      return idle("Starting up");
    case "blocked":
      return { text: "Ripping is on hold", tone: "attention", fraction: null };
    case "paused":
      return idle("Paused");
    case "no_drive":
      return idle("No disc drive");
    case "waiting_for_disc":
      return idle("Waiting for a disc");
    case "disc_loading":
      return { text: "Disc going in", tone: "busy", fraction: null };
    case "disc_finished":
      return idle("Disc finished");
    case "trouble":
      return { text: "Trouble with the drive", tone: "attention", fraction: null };
    case "working": {
      const name = job ? jobName(job) : "disc";
      if (job?.state === "ripping" && progress?.fraction != null) {
        // After the film, progress starts again for what is copied after it, so say what that is.
        const after = copyingAfterFilm(job);
        const what =
          after.length === 0
            ? ""
            : after.every((item) => item.kind === "extra")
              ? "Extras "
              : after.every((item) => item.kind === "cut")
                ? after.length === 1
                  ? "Other cut "
                  : "Other cuts "
                : "Extras and cuts ";
        return {
          text: `${what}${percent(progress.fraction)} · ${name}`,
          tone: "busy",
          fraction: progress.fraction,
        };
      }
      const verb = job?.state === "ripping" ? "Ripping" : "Reading";
      return { text: `${verb} ${name}`, tone: "busy", fraction: null };
    }
  }
}

/**
 * With several drives, the strip counts them rather than following one: how
 * many are ripping, and whether any wants a person (a disc to take out, or a
 * disc that needs naming), which is what to know from another screen.
 */
function severalLine(status: Status, jobs: Job[]): ReturnType<typeof nowLine> | null {
  const drives = status.drives ?? [];
  const held = ["starting", "blocked", "paused", "no_drive", "trouble"].includes(status.activity.kind);
  if (drives.length < 2 || held) return null;
  const ripping = drives.filter((d) => d.activity.kind === "working" || d.activity.kind === "disc_loading").length;
  const takeOut = drives.filter((d) => d.activity.kind === "disc_finished").length;
  const unnamed = drives.filter((d) => {
    const job = d.activity.kind === "working" ? jobs.find((j) => j.id === (d.activity as { job_id: string }).job_id) : undefined;
    return job?.state === "ripping" && job.kind === "movie" && !job.choice && job.titles.every((t) => !t.target);
  }).length;
  const free = drives.length - ripping - takeOut;
  const parts = [
    ripping > 0 ? `${ripping} ripping` : "",
    takeOut > 0 ? `${takeOut} to take out` : "",
    unnamed > 0 ? `${unnamed} to name` : "",
    takeOut === 0 && free > 0 ? `${free} free` : "",
  ].filter(Boolean);
  return {
    text: parts.join(" · "),
    tone: takeOut + unnamed > 0 ? "attention" : ripping > 0 ? "busy" : "idle",
    fraction: null,
  };
}

/**
 * Rips on their way into the library, for a strip of their own above the
 * drive's: it shows on every screen, so nobody quits half-way through a
 * move without knowing one was under way.
 */
function filingLine(
  jobs: Job[],
  progress: Record<string, Progress>,
  status: Status,
): { text: string; fraction: number | null } | null {
  const moving = jobs.filter((job) => job.state === "moving");
  if (moving.length === 0) return null;
  const done = moving.map((job) => (progress[job.id]?.stage === "move" ? (progress[job.id]?.fraction ?? 0) : 0));
  const fraction = done.reduce((sum, f) => sum + f, 0) / moving.length;
  const one = moving.length === 1 ? moving[0] : undefined;
  // Held by you, all at once or each rip: nothing is being copied until you resume.
  const paused = !!status.filing_paused || moving.every((job) => job.filing_paused);
  return {
    // The figure first: a long title is cut short, and the figure must not be.
    text: `${paused ? "Filing paused" : "Filing"} ${percent(fraction)} · ${one ? jobName(one) : `${moving.length} rips`}`,
    fraction,
  };
}

/**
 * A library move that isn't a rip, for a strip of its own: Organise carries
 * on when its screen is left, and quitting would cut it short.
 */
function movingLine(run: LibraryRun | null): { text: string; fraction: number | null; view: View } | null {
  if (!run) return null;
  if (run.kind === "refile") return { text: "Renaming in the library", fraction: null, view: "library" };
  if (run.kind === "undo") return { text: "Putting files back", fraction: null, view: "organise" };
  const step = run.step?.stage === "moving" ? run.step : null;
  if (!step || step.total === 0) return { text: "Organising a folder", fraction: null, view: "organise" };
  const part = step.bytes_total > 0 ? step.bytes_done / step.bytes_total : 0;
  const fraction = Math.min(1, (step.done + part) / step.total);
  return { text: `Organising ${percent(fraction)} · ${step.total === 1 ? "1 file" : `${step.total} files`}`, fraction, view: "organise" };
}

export function Sidebar() {
  const { state, view, go, update, moving } = useApp();
  const updating = updateLine(update);
  const waiting = reviewQueue(state.jobs).length;
  const keyRefused = !!state.status.tmdb_key_refused;
  const setupNeeded = (state.preflight != null && !state.preflight.ready) || keyRefused;

  const { activity } = state.status;
  const job = activity.kind === "working" ? state.jobs.find((j) => j.id === activity.job_id) : undefined;
  const now = severalLine(state.status, state.jobs) ?? nowLine(state.status, job, job ? state.progress[job.id] : undefined);

  const filing = filingLine(state.jobs, state.progress, state.status);
  const organising = movingLine(moving);

  const link = (item: Item) => (
    <li key={item.view}>
      <button
        type="button"
        className={`nav__item${view === item.view ? " nav__item--current" : ""}`}
        aria-current={view === item.view ? "page" : undefined}
        onClick={() => go(item.view)}
      >
        <Icon name={item.icon} size={17} />
        <span className="nav__label">{item.label}</span>
        {item.view === "review" && waiting > 0 && (
          <span className="nav__count" aria-label={`${waiting} waiting`}>
            {waiting}
          </span>
        )}
        {item.view === "setup" && setupNeeded && (
          <span
            className="nav__dot"
            role="img"
            aria-label={keyRefused ? TMDB_REFUSED : "needs attention"}
            title={keyRefused ? TMDB_REFUSED : undefined}
          />
        )}
      </button>
    </li>
  );

  return (
    <aside className="sidebar" aria-label="Sidebar">
      <div className="sidebar__top" data-tauri-drag-region />
      <div className="brand" data-tauri-drag-region>
        <span className="brand__mark" aria-hidden="true" />
        <span className="brand__name">RoxTheRipper</span>
      </div>
      <nav className="nav" aria-label="Sections">
        <ul>{MAIN.map(link)}</ul>
        <ul className="nav__foot">{FOOT.map(link)}</ul>
      </nav>
      {updating && (
        <button type="button" className="now now--update" onClick={() => go("about")} title="Go to About">
          <Icon name="download" size={13} />
          <span className="now__text">{updating}</span>
        </button>
      )}
      {organising && (
        <button
          type="button"
          className="now now--busy now--organising"
          onClick={() => go(organising.view)}
          title={organising.view === "library" ? "Go to Library" : "Go to Organise a folder"}
        >
          <span className="now__light" aria-hidden="true" />
          <span className="now__text">{organising.text}</span>
          {organising.fraction != null && (
            <span className="now__bar" aria-hidden="true">
              <span style={{ width: `${organising.fraction * 100}%` }} />
            </span>
          )}
        </button>
      )}
      {keyRefused && (
        <button type="button" className="now now--attention now--key" onClick={() => go("setup")} title="Go to Setup">
          <span className="now__light" aria-hidden="true" />
          <span className="now__text">{TMDB_REFUSED}</span>
        </button>
      )}
      {filing && (
        <button type="button" className="now now--busy now--filing" onClick={() => go("rip")} title="Go to Rip">
          <span className="now__light" aria-hidden="true" />
          <span className="now__text">{filing.text}</span>
          <span className="now__bar" aria-hidden="true">
            <span style={{ width: `${(filing.fraction ?? 0) * 100}%` }} />
          </span>
        </button>
      )}
      <button
        type="button"
        className={`now now--${now.tone}`}
        onClick={() => go("rip")}
        title="Go to Rip"
      >
        <span className="now__light" aria-hidden="true" />
        <span className="now__text">{now.text}</span>
        {now.fraction != null && (
          <span className="now__bar" aria-hidden="true">
            <span style={{ width: `${now.fraction * 100}%` }} />
          </span>
        )}
      </button>
    </aside>
  );
}
