import type { ReactNode } from "react";
import { Disc, type DiscMode } from "../components/Disc";
import type { IconName } from "../components/Icon";
import { Icon } from "../components/Icon";
import { JobRow } from "../components/JobRow";
import { ConfirmButton, Page, Poster, ProgressBar, useAction } from "../components/ui";
import { blockerCopy, MAKEMKV_DOWNLOAD } from "../lib/copy";
import { jobName, percent, plural, runtime, timeLeft } from "../lib/format";
import { reviewQueue, useApp } from "../lib/store";
import type { Job, Progress } from "../lib/types";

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
            <>
              <button type="button" className="btn btn--primary" onClick={run(() => backend.openUrl(MAKEMKV_DOWNLOAD))}>
                Get MakeMKV
                <Icon name="external" size={14} />
              </button>
              <button type="button" className="btn" disabled={action.busy} onClick={run(() => backend.checkAgain())}>
                Check again
              </button>
            </>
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

function working(job: Job | undefined, progress: Progress | undefined, stop: ReactNode): Scene {
  if (!job) {
    return { disc: "spinning", fraction: null, headline: "Working on a disc" };
  }
  const name = jobName(job);
  const base = { disc: "spinning" as const, actions: stop };

  if (job.state === "scanning") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Reading the disc",
      headline: name,
      detail: "Finding out what's on it. This takes about a minute.",
      bar: null,
    };
  }
  if (job.state === "identifying") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Working out what this is",
      headline: name,
      detail: "Looking it up on TMDB.",
      bar: null,
    };
  }

  // Ripping (or a moment either side of it).
  const fraction = progress?.stage === "rip" ? progress.fraction : null;
  const many = progress != null && progress.title_count > 1;
  const main = job.titles.find((t) => t.title_id === job.main_title) ?? job.titles[0];
  const facts = [
    fraction != null ? percent(fraction) : null,
    fraction != null ? timeLeft(progress?.eta_secs ?? null) : (progress?.task || "Opening the disc"),
    many ? `title ${progress.title_index} of ${progress.title_count}` : null,
    main && job.titles.length === 1 ? runtime(main.duration_secs) : null,
  ].filter(Boolean);

  return {
    ...base,
    fraction,
    eyebrow: "Ripping",
    headline: name,
    detail: (
      <>
        <span className="stage__facts">{facts.join(" · ")}</span>
        {!job.choice && (
          <span className="stage__aside">
            {job.kind === "tv"
              ? "Looks like TV episodes. They'll wait in Needs review."
              : "Not sure what this is yet. It will wait in Needs review once it's ripped."}
          </span>
        )}
      </>
    ),
    bar: fraction,
    poster: job,
  };
}
