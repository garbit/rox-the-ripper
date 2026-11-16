import { useEffect, useState, type ReactNode } from "react";
import { Disc, type DiscMode } from "../components/Disc";
import { FilmPicker } from "../components/FilmPicker";
import type { IconName } from "../components/Icon";
import { Icon } from "../components/Icon";
import { JobRow } from "../components/JobRow";
import { Banner, ConfirmButton, Page, Poster, ProgressBar, useAction } from "../components/ui";
import { blockerCopy } from "../lib/copy";
import { clockTime, filmName, jobName, percent, plural, runtime, size, speed, timeLeft } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { Job, MovieChoice, Progress } from "../lib/types";

/** Everything the big panel at the top shows for one moment in time. */
interface Scene {
  disc: DiscMode;
  glyph?: IconName;
  /** Rim progress; `undefined` leaves the rim empty. */
  fraction?: number | null;
  eyebrow?: string;
  headline: string;
  detail?: ReactNode;
  bar?: number | null;
  actions?: ReactNode;
  poster?: Job;
}

export function Rip() {
  const { state, backend, go } = useApp();
  const action = useAction();
  const { status, jobs, progress, settings } = state;
  const { activity } = status;

  const current = activity.kind === "working" ? jobs.find((j) => j.id === activity.job_id) : undefined;
  const run = (work: () => Promise<unknown>) => () => void action.run(work);

  const scene = ((): Scene => {
    switch (activity.kind) {
      case "starting":
        return { disc: "absent", glyph: "disc", headline: "Starting up", detail: "Looking for a disc drive." };

      case "blocked": {
        const copy = blockerCopy(activity.blocker);
        const needsMakemkv =
          activity.blocker === "makemkv_expired" || activity.blocker === "makemkv_too_old";
        return {
          disc: "absent",
          glyph: "alert",
          eyebrow: "On hold",
          headline: copy.headline,
          detail: copy.detail,
          actions: needsMakemkv ? (
            <button type="button" className="btn btn--primary" onClick={() => go("setup")}>
              Update MakeMKV…
            </button>
          ) : (
            <button type="button" className="btn btn--primary" onClick={() => go("setup")}>
              Open setup
            </button>
          ),
        };
      }

      case "paused":
        return {
          disc: "absent",
          glyph: "pause",
          eyebrow: "Paused",
          headline: "Rox is leaving the drive alone",
          detail: "Other apps, MakeMKV included, can use the drive. Discs you put in won't be ripped until you resume.",
          actions: (
            <button type="button" className="btn btn--primary" onClick={run(() => backend.setPaused(false))}>
              <Icon name="play" size={14} />
              Resume
            </button>
          ),
        };

      case "no_drive":
        return {
          disc: "absent",
          headline: "No disc drive found",
          detail: "Plug in a DVD drive. Rox looks again every few seconds.",
        };

      case "waiting_for_disc":
        return activity.tray_open
          ? {
              disc: "inviting",
              eyebrow: "Ready",
              headline: "Put a disc in",
              detail: "Push the tray shut and Rox takes it from there. The tray opens again when the disc is done.",
            }
          : {
              disc: "inviting",
              eyebrow: "Ready",
              headline: "The tray is shut and empty",
              detail: "Open it to put a disc in.",
              actions: (
                <button type="button" className="btn btn--primary" disabled={action.busy} onClick={run(() => backend.openTray())}>
                  <Icon name="eject" size={14} />
                  Open tray
                </button>
              ),
            };

      case "disc_loading":
        return {
          disc: "spinning",
          fraction: null,
          eyebrow: "Disc going in",
          headline: "Waiting for the drive",
          detail: "The drive is spinning the disc up.",
        };

      case "disc_finished": {
        const finished = jobs.find((j) => j.id === activity.job_id);
        return {
          disc: "done",
          eyebrow: "Finished",
          headline: finished ? `${jobName(finished)} is done` : "This disc is done",
          detail: settings.auto_eject
            ? "The tray didn't open by itself. Take the disc out to carry on."
            : "Take the disc out to carry on. (Opening the tray automatically is turned off in Settings.)",
          actions: (
            <>
              <button type="button" className="btn btn--primary" disabled={action.busy} onClick={run(() => backend.openTray())}>
                <Icon name="eject" size={14} />
                Open tray
              </button>
              <button type="button" className="btn" disabled={action.busy} onClick={run(() => backend.ripAgain())}>
                Rip it again
              </button>
            </>
          ),
        };
      }

      case "trouble":
        return {
          disc: "absent",
          glyph: "alert",
          eyebrow: "Trouble with the drive",
          headline: "MakeMKV didn't answer properly",
          detail: (
            <>
              {activity.message}. Rox keeps trying. If MakeMKV's own window is open, close it: only one program
              can use the drive at a time.
            </>
          ),
          actions: (
            <button type="button" className="btn" disabled={action.busy} onClick={run(() => backend.checkAgain())}>
              Try now
            </button>
          ),
        };

      case "working":
        return working(current, current ? progress[current.id] : undefined, (
          <ConfirmButton
            label="Stop"
            icon="stop"
            confirmLabel="Stop and delete this rip"
            onConfirm={run(() => backend.cancelRip())}
          />
        ));
    }
  })();

  const queue = reviewQueue(jobs);
  const recent = jobs.filter((job) => job.id !== current?.id).slice(0, 8);
  const canPause = activity.kind !== "blocked" && activity.kind !== "starting";

  return (
    <Page
      title="Rip"
      actions={
        canPause &&
        !status.paused && (
          <button
            type="button"
            className="btn btn--quiet"
            onClick={run(() => backend.setPaused(true))}
            title={
              activity.kind === "working"
                ? "Finish this disc, then leave the drive alone"
                : "Leave the drive alone until resumed"
            }
          >
            <Icon name="pause" size={14} />
            {activity.kind === "working" ? "Pause after this disc" : "Pause"}
          </button>
        )
      }
    >
      <section className={`stage stage--${scene.disc}`} aria-live="polite">
        <Disc mode={scene.disc} glyph={scene.glyph} fraction={scene.fraction} />
        <div className="stage__text">
          {scene.eyebrow && <div className="stage__eyebrow">{scene.eyebrow}</div>}
          <h2 className="stage__headline">{scene.headline}</h2>
          {scene.detail && <p className="stage__detail">{scene.detail}</p>}
          {scene.bar !== undefined && <ProgressBar fraction={scene.bar} />}
          {action.error && <p className="stage__error">{action.error}</p>}
          {scene.actions && <div className="stage__actions">{scene.actions}</div>}
        </div>
        {scene.poster?.choice && (
          <Poster path={scene.poster.choice.poster_path} title={scene.poster.choice.title} size="lg" />
        )}
      </section>

      {current && <RipSteps job={current} progress={progress[current.id]} />}
      {current && canNameNow(current) && <NameWhileRipping job={current} />}

      {status.paused && activity.kind === "working" && (
        <p className="hint">
          <Icon name="pause" size={14} />
          Pausing after this disc.{" "}
          <button type="button" className="link" onClick={run(() => backend.setPaused(false))}>
            Keep going instead
          </button>
        </p>
      )}

      {queue.length > 0 && (
        <button type="button" className="callout" onClick={() => go("review")}>
          <Icon name="inbox" size={18} />
          <span className="callout__text">
            <strong>
              {plural(queue.length, "rip")} {queue.length === 1 ? "needs" : "need"} a look
            </strong>
            <span>Ripped, but Rox couldn't name {queue.length === 1 ? "it" : "them"} with confidence.</span>
          </span>
          <Icon name="chevron" size={16} />
        </button>
      )}

      {recent.length > 0 && (
        <section className="section">
          <div className="section__head">
            <h2>Recent discs</h2>
            <button type="button" className="link" onClick={() => go("history")}>
              All history
            </button>
          </div>
          <ul className="list">
            {recent.map((job) => (
              <JobRow key={job.id} job={job} />
            ))}
          </ul>
        </section>
      )}
    </Page>
  );
}

/** Seconds since the Unix epoch, ticking once a second. */
function useNow(): number {
  const [now, setNow] = useState(() => Math.floor(Date.now() / 1000));
  useEffect(() => {
    const tick = setInterval(() => setNow(Math.floor(Date.now() / 1000)), 1000);
    return () => clearInterval(tick);
  }, []);
  return now;
}

/** A single-title film the app isn't sure about, still ripping: it can be named now. */
function canNameNow(job: Job): boolean {
  return (
    job.state === "ripping" &&
    job.kind === "movie" &&
    job.titles.length === 1 &&
    job.titles.every((t) => !t.target)
  );
}

/** Bytes of the disc read so far, judged from MakeMKV's progress. */
function bytesRead(job: Job, progress: Progress | undefined): { done: number; total: number } | null {
  const total = job.titles.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0);
  const fraction = progress?.stage === "rip" ? progress.fraction : null;
  if (!total || fraction == null) return null;
  return { done: fraction * total, total };
}

/** What MakeMKV is doing before the copy proper, in plain words. */
function preparing(progress: Progress | undefined): string {
  const task = progress?.task.toLowerCase() ?? "";
  if (task.includes("decrypt")) return "Unlocking the disc";
  if (task.includes("title")) return "Reading the list of titles";
  if (task.includes("segment")) return "Working out how the film is stitched together";
  if (task.includes("cd-rom") || task.includes("device")) return "Finding the drive";
  if (task.includes("content")) return "Reading the disc's layout";
  if (task.includes("opening")) return "Opening the disc";
  return progress?.task || "Opening the disc";
}

function working(job: Job | undefined, progress: Progress | undefined, stop: ReactNode): Scene {
  if (!job) {
    return { disc: "spinning", fraction: null, headline: "Working on a disc" };
  }
  const name = jobName(job);
  const base = { disc: "spinning" as const, actions: stop };
  const phase = progress?.phase_fraction ?? null;
  const elapsed = progress?.elapsed_secs;

  if (job.state === "scanning") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Step 1 of 5 · Reading the disc",
      headline: name,
      detail: (
        <>
          <span className="stage__facts">
            {[preparing(progress), elapsed != null ? `${clockTime(elapsed)} so far` : null]
              .filter(Boolean)
              .join(" · ")}
          </span>
          <span className="stage__aside">
            MakeMKV reads the whole layout of the disc before anything can be copied. This usually takes about
            a minute; a scratched disc can take longer.
          </span>
        </>
      ),
      bar: phase,
    };
  }
  if (job.state === "identifying") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Step 2 of 5 · Working out what this is",
      headline: name,
      detail: "Looking it up on TMDB by name and running time. A few seconds.",
      bar: null,
    };
  }

  // Ripping (or a moment either side of it).
  const fraction = progress?.stage === "rip" ? progress.fraction : null;
  const many = progress != null && progress.title_count > 1;
  const main = job.titles.find((t) => t.title_id === job.main_title) ?? job.titles[0];
  const read = bytesRead(job, progress);
  const active = progress?.active_secs ?? null;
  const rate = read && active && active >= 10 ? read.done / active : null;

  const facts =
    fraction != null
      ? [
          percent(fraction),
          read ? `${size(read.done)} of ${size(read.total)}` : null,
          rate ? speed(rate) : null,
          timeLeft(progress?.eta_secs ?? null),
          many ? `title ${progress.title_index} of ${progress.title_count}` : null,
        ]
      : [
          preparing(progress),
          elapsed != null ? `${clockTime(elapsed)} so far` : null,
          many ? `title ${progress.title_index} of ${progress.title_count}` : null,
        ];

  const named = job.chosen_during_rip && job.choice;
  return {
    ...base,
    fraction,
    eyebrow: "Step 3 of 5 · Copying it off the disc",
    headline: name,
    detail: (
      <>
        <span className="stage__facts">{facts.filter(Boolean).join(" · ")}</span>
        {fraction == null && (
          <span className="stage__aside">
            MakeMKV opens the disc once more before it starts copying. About a minute, then the copy itself
            runs at the drive's speed{main ? `; a ${runtime(main.duration_secs)} film usually takes 25 to 50 minutes` : ""}.
          </span>
        )}
        {!job.choice && !canNameNow(job) && job.kind === "tv" && (
          <span className="stage__aside">TV episodes it couldn't place will wait in Needs review.</span>
        )}
        {named && (
          <span className="stage__aside">You named this film; it will be filed as soon as the copy is done.</span>
        )}
      </>
    ),
    bar: fraction ?? phase,
    poster: job,
  };
}

/** The five steps of a disc, with where it is now. */
function RipSteps({ job, progress }: { job: Job; progress: Progress | undefined }) {
  const now = useNow();
  const at = job.state === "scanning" ? 0 : job.state === "identifying" ? 1 : job.state === "ripping" ? 2 : 3;
  const identified = job.choice
    ? filmName(job.choice)
    : job.kind === "tv"
      ? "TV episodes"
      : job.kind === "unknown"
        ? "Couldn't tell a film from episodes"
        : "Not sure which film yet";
  const steps: { label: string; detail?: string }[] = [
    { label: "Read the disc", detail: at === 0 ? preparing(progress) : `${plural(job.titles.length, "title")} to copy` },
    { label: "Work out what it is", detail: at > 1 ? identified : undefined },
    { label: "Copy it off the disc" },
    { label: "Check the copy is complete" },
    { label: job.kind === "tv" ? "File the episodes in your library" : "File it in your library" },
  ];
  return (
    <section className="ripsteps" aria-label="Progress through this disc">
      <ol>
        {steps.map((step, index) => {
          const state = index < at ? "done" : index === at ? "now" : "next";
          return (
            <li key={step.label} className={`ripstep ripstep--${state}`}>
              <span className="ripstep__mark" aria-hidden="true">
                {state === "done" ? <Icon name="check" size={12} /> : index + 1}
              </span>
              <span className="ripstep__label">{step.label}</span>
              {step.detail && state !== "next" && <span className="ripstep__detail">{step.detail}</span>}
            </li>
          );
        })}
      </ol>
      <p className="ripsteps__clock muted">This disc so far: {clockTime(now - job.created_at)}</p>
    </section>
  );
}

/** While an unsure disc rips, let the person say which film it is. */
function NameWhileRipping({ job }: { job: Job }) {
  const { backend } = useApp();
  const action = useAction();
  const choose = (choice: MovieChoice | null) => void action.run(() => backend.chooseDuringRip(job.id, choice));
  const picked = job.chosen_during_rip ? job.choice : null;

  return (
    <section className="namenow">
      <div className="namenow__head">
        <Icon name="inbox" size={18} />
        <div>
          <h2>{picked ? `Will be filed as ${filmName(picked)}` : "Which film is this?"}</h2>
          <p className="muted">
            {picked
              ? "As soon as the copy is done, no review needed. Pick another to change it, or click it again to undo."
              : `Rox isn't sure, so ${job.candidates.length > 0 ? "these are its best guesses" : "search for it"}. Pick it now and it's filed the moment the copy finishes. Otherwise it waits in Needs review for you.`}
          </p>
        </div>
      </div>
      {action.error && <Banner tone="err">{action.error}</Banner>}
      <FilmPicker
        candidates={job.candidates}
        initialQuery={job.disc_name ?? job.label}
        picked={picked}
        onPick={choose}
        limit={6}
        disabled={action.busy}
      />
    </section>
  );
}
