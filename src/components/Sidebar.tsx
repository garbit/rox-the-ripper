import { jobName, percent } from "../lib/format";
import { reviewQueue, useApp, type View } from "../lib/store";
import type { Job, Progress, Status } from "../lib/types";
import { Icon, type IconName } from "./Icon";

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
        return {
          text: `${percent(progress.fraction)} · ${name}`,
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

export function Sidebar() {
  const { state, view, go } = useApp();
  const waiting = reviewQueue(state.jobs).length;
  const setupNeeded = state.preflight != null && !state.preflight.ready;

  const { activity } = state.status;
  const job = activity.kind === "working" ? state.jobs.find((j) => j.id === activity.job_id) : undefined;
  const now = severalLine(state.status, state.jobs) ?? nowLine(state.status, job, job ? state.progress[job.id] : undefined);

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
          <span className="nav__dot" role="img" aria-label="needs attention" />
        )}
      </button>
    </li>
  );

  return (
    <aside className="sidebar">
      <div className="sidebar__top" data-tauri-drag-region />
      <div className="brand" data-tauri-drag-region>
        <span className="brand__mark" aria-hidden="true" />
        <span className="brand__name">RoxTheRipper</span>
      </div>
      <nav className="nav" aria-label="Sections">
        <ul>{MAIN.map(link)}</ul>
        <ul className="nav__foot">{FOOT.map(link)}</ul>
      </nav>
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
