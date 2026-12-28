import { reviewHeadline } from "../lib/copy";
import { dayLabel, driveLabel, jobName, percent, relativeTo, ripTime, size, tidyPath, timeOfDay } from "../lib/format";
import { useApp } from "../lib/store";
import type { Job, Progress } from "../lib/types";
import type { IconName } from "./Icon";
import { Icon } from "./Icon";
import { Chip, ConfirmButton, Poster, RevealButton, useAction, type Tone } from "./ui";

interface StatusWords {
  tone: Tone;
  label: string;
  icon?: IconName;
}

/**
 * A rip queued for filing that waits for you: paused by itself, or with all
 * filing paused. It is not filed until you resume it on the Rip screen.
 */
export function filingHeld(job: Job, allPaused: boolean | undefined): boolean {
  return job.state === "moving" && (!!job.filing_paused || !!allPaused);
}

/** `allPaused`: all filing is paused, so a rip queued for filing waits too. */
export function jobStatus(job: Job, progress?: Progress, allPaused?: boolean): StatusWords {
  switch (job.state) {
    case "scanning":
      return { tone: "busy", label: "Reading" };
    case "identifying":
      return { tone: "busy", label: "Identifying" };
    case "ripping":
      return { tone: "busy", label: "Ripping" };
    case "moving":
      if (filingHeld(job, allPaused)) return { tone: "muted", label: "Filing paused" };
      return {
        tone: "busy",
        label: progress?.fraction != null ? `Filing ${percent(progress.fraction)}` : "Filing",
      };
    case "filing_stopped":
      return { tone: "muted", label: "Not filed" };
    case "awaiting_part":
      return { tone: "warn", label: "Waiting for next disc" };
    case "needs_review":
      return { tone: "warn", label: "Needs review" };
    case "waiting_for_library":
      return { tone: "warn", label: "Waiting for library" };
    case "done":
      return job.joined ? { tone: "ok", label: "Joined", icon: "check" } : { tone: "ok", label: "Filed", icon: "check" };
    case "failed":
      return { tone: "err", label: "Failed" };
    case "interrupted":
      return { tone: "muted", label: "Interrupted" };
    case "cancelled":
      return { tone: "muted", label: "Stopped" };
    case "discarded":
      return { tone: "muted", label: "Discarded" };
  }
}

function detail(job: Job, moviesDir: string, allPaused: boolean): string {
  switch (job.state) {
    case "done": {
      const where = job.target ? tidyPath(relativeTo(job.target, moviesDir)) : "";
      const discs = (job.discs ?? 0) > 1 ? `Joined from ${job.discs} discs into one file. ` : "";
      const missing = `${job.missing ? `${job.missing} ` : ""}${job.hard_to_read ? `${job.hard_to_read} ` : ""}`;
      const text = `${missing}${discs}${job.note ? `${job.note} ` : ""}${where}`.trim();
      return job.discdb?.used ? `${text} · Named by TheDiscDB` : text;
    }
    case "failed":
      return job.error ?? "Something went wrong.";
    case "needs_review":
      return [reviewHeadline(job.review), job.missing, job.hard_to_read].filter(Boolean).join(" ");
    case "waiting_for_library":
      return `Ripped. It will be filed as soon as the ${job.kind === "tv" ? "TV" : "films"} folder is reachable.`;
    case "moving":
      if (job.filing_paused)
        return "Filing is paused. It carries on where it stopped when you resume it on the Rip screen.";
      return allPaused
        ? "All filing is paused. It carries on where it stopped when you resume filing on the Rip screen."
        : "Moving into the library.";
    case "awaiting_part":
      return (job.discs ?? 0) > 1
        ? `${job.discs} discs joined so far and kept here so the next can be joined on. Put that disc in, or file the film as it is.`
        : "Ripped and kept here so the next disc can be joined on. Put that disc in, or file this one as it is.";
    case "filing_stopped":
      return "Ripped and kept safe. Filing was stopped; it starts from the beginning when you ask.";
    case "interrupted":
      return "The app closed part-way through. Put the disc back in to rip it again.";
    case "cancelled":
      return "Stopped before it finished. Nothing was kept.";
    case "discarded":
      return "Ripped, then thrown away.";
    default:
      return job.disc_name && job.disc_name !== job.label ? `Disc label ${job.label}` : "";
  }
}

/** 1st, 2nd, 3rd, 4th… */
function ordinal(n: number): string {
  const tens = n % 100;
  const suffix = tens >= 11 && tens <= 13 ? "th" : (["th", "st", "nd", "rd"][n % 10] ?? "th");
  return `${n}${suffix}`;
}

/** When the job started, as briefly as still makes sense. */
function when(job: Job): string {
  const day = dayLabel(job.created_at);
  return day === "Today" ? timeOfDay(job.created_at) : day;
}

/**
 * A rip the app will file when asked, as `retry_job` decides: a film named and
 * still on disk, or a rip whose every remaining file already knows where it
 * goes (episodes), that is waiting, stopped, held for a next disc, or failed.
 */
export function canFileAgain(job: Job): boolean {
  const ripped = job.titles.filter((t) => t.file != null);
  return (
    (job.state === "failed" ||
      job.state === "waiting_for_library" ||
      job.state === "filing_stopped" ||
      job.state === "awaiting_part") &&
    ((job.choice != null && job.titles.some((t) => t.title_id === job.main_title && t.file != null)) ||
      (ripped.length > 0 && ripped.every((t) => t.target != null)))
  );
}

/**
 * A rip whose files are still in staging that History lets you throw away, as
 * `discard_job` allows. Rips in review are discarded from Needs review, and an
 * interrupted one is refused.
 */
export function discardable(job: Job): boolean {
  return (
    (job.state === "failed" ||
      job.state === "waiting_for_library" ||
      job.state === "filing_stopped" ||
      job.state === "awaiting_part") &&
    stagedTitles(job).length > 0
  );
}

/**
 * A rip's titles still in staging: those waiting to be filed, and those set aside when it was named,
 * which are kept until it is filed. Discarding it deletes them all.
 */
export function stagedTitles(job: Job): Job["titles"] {
  return [...job.titles, ...(job.set_aside ?? [])].filter((t) => t.file != null);
}

/**
 * Whether part of a rip went into the library before the rest stopped (the film before another
 * cut, say, or some episodes): discarding it then deletes only what is still in staging.
 */
export function partlyFiled(job: Job): boolean {
  return job.titles.some((t) => t.file == null && t.target != null) && stagedTitles(job).length > 0;
}

/** What a rip's files still in staging take up, `6.5 GB`, or "" when that wasn't recorded. */
export function stagedSize(job: Job): string {
  const staged = stagedTitles(job);
  if (staged.length === 0 || staged.some((t) => t.size_bytes == null)) return "";
  return size(staged.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0));
}

export function JobRow({
  job,
  showDay = true,
  showTiming = false,
  openInLibrary = false,
}: {
  job: Job;
  showDay?: boolean;
  /** Add how long the rip took, where that was recorded. */
  showTiming?: boolean;
  /** Offer to show a filed rip's title in the Library screen. */
  openInLibrary?: boolean;
}) {
  const { state, backend, go } = useApp();
  const action = useAction();
  // A disc joined onto an earlier one shows the film that disc was filed as.
  const onto = job.joined_onto ? state.jobs.find((other) => other.id === job.joined_onto) : undefined;
  const filedAs = job.target ?? (onto?.state === "done" ? onto.target : null);
  const allPaused = !!state.status.filing_paused;
  const status = jobStatus(job, state.progress[job.id], allPaused);
  const text = action.error ?? detail(job, state.settings.movies_dir, allPaused);
  // Which drive it was in, where there is more than one to tell apart.
  const drives = state.status.drives ?? [];
  const inDrive = drives.find((d) => d.drive.index === job.drive)?.drive;
  const where = showTiming && drives.length > 1 && inDrive ? `In the ${driveLabel(inDrive.name, inDrive.index)}` : null;
  // How long the drive had been at it when a disc failed: a drive that fails
  // more the longer it is on needs unplugging, not a cleaner disc.
  const nth =
    job.state === "failed" && job.drive_disc ? `${ordinal(job.drive_disc)} disc since the drive was plugged in` : null;
  const timing = [showTiming ? ripTime(job) : null, showTiming ? where : null, nth].filter(Boolean).join(" · ") || null;
  const canRetry = canFileAgain(job);
  const staged = discardable(job) ? stagedSize(job) : null;
  const rest = partlyFiled(job);

  return (
    <li className="jobrow">
      {job.choice ? (
        <Poster path={job.choice.poster_path} title={job.choice.title} size="sm" />
      ) : (
        <div className="poster poster--sm">
          <Icon name={job.kind === "tv" ? "tv" : "disc"} size={16} />
        </div>
      )}
      <div className="jobrow__main">
        <div className="jobrow__title">
          <span className="jobrow__name">{jobName(job)}</span>
          <Chip tone={status.tone} icon={status.icon}>
            {status.label}
          </Chip>
        </div>
        {text && (
          <div className={`jobrow__detail${job.state === "failed" || action.error ? " jobrow__detail--err" : ""}`} title={text}>
            {text}
          </div>
        )}
        {showTiming && job.state === "failed" && job.error_detail && (
          <details className="jobrow__said">
            <summary>More detail</summary>
            <p>{job.error_detail}</p>
          </details>
        )}
        {timing && <div className="jobrow__timing">{timing}</div>}
      </div>
      <div className="jobrow__side">
        {job.state === "done" && filedAs && <RevealButton path={filedAs} label="Show" />}
        {openInLibrary && job.state === "done" && filedAs && (
          <button
            type="button"
            className="btn btn--quiet btn--sm"
            title="Show this title in the Library screen"
            onClick={() => go("library", job.id)}
          >
            <Icon name="film" size={14} />
            Open in Library
          </button>
        )}
        {job.state === "needs_review" && (
          <button type="button" className="btn btn--sm" onClick={() => go("review", job.id)}>
            Review
          </button>
        )}
        {job.state === "moving" && (
          <button
            type="button"
            className="btn btn--sm"
            disabled={action.busy}
            onClick={() => void action.run(() => backend.stopFiling(job.id))}
          >
            Stop
          </button>
        )}
        {staged != null && (
          <ConfirmButton
            label={`${rest ? "Discard the rest" : "Discard"}${staged ? ` (${staged})` : ""}`}
            icon="trash"
            confirmLabel={rest ? "Delete what is in staging" : "Delete the rip"}
            disabled={action.busy}
            onConfirm={() => void action.run(() => backend.discardJob(job.id))}
          />
        )}
        {canRetry && (
          <button
            type="button"
            className="btn btn--sm"
            disabled={action.busy}
            onClick={() => void action.run(() => backend.retryJob(job.id))}
          >
            {job.state === "filing_stopped" ? "File now" : job.state === "awaiting_part" ? "File as it is" : "Try again"}
          </button>
        )}
      </div>
      <time className="jobrow__time">{showDay ? when(job) : timeOfDay(job.created_at)}</time>
    </li>
  );
}
