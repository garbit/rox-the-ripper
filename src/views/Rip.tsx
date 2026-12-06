import { useEffect, useState, type ReactNode } from "react";
import { Disc, type DiscMode } from "../components/Disc";
import { FilmPicker } from "../components/FilmPicker";
import type { IconName } from "../components/Icon";
import { Icon } from "../components/Icon";
import { JobRow, jobStatus } from "../components/JobRow";
import { Banner, Chip, ConfirmButton, Page, Poster, ProgressBar, useAction } from "../components/ui";
import { demo, type Backend } from "../lib/backend";
import { blockerCopy } from "../lib/copy";
import {
  clockTime,
  dayLabel,
  driveLabel,
  jobName,
  percent,
  plural,
  size,
  sizeOf,
  speed,
  timeLeftShort,
  timeOfDay,
} from "../lib/format";
import { reviewQueue, useApp, type View } from "../lib/store";
import type { Activity, DriveInfo, Job, MovieChoice, Progress, Settings } from "../lib/types";

/** Everything the big panel at the top shows for one moment in time. */
interface Scene {
  disc: DiscMode;
  glyph?: IconName;
  /** Rim progress; `undefined` leaves the rim empty. */
  fraction?: number | null;
  eyebrow?: string;
  headline: string;
  detail?: ReactNode;
  /** Figures shown as tiles, label then value. */
  stats?: [string, string][];
  bar?: number | null;
  actions?: ReactNode;
  poster?: Job;
}

/** Discs in every drive at once are shown side by side, unless something holds up every drive. */
const FOR_EVERY_DRIVE: ReadonlySet<Activity["kind"]> = new Set(["starting", "blocked", "paused", "no_drive"]);

export function Rip() {
  const { state, backend, go } = useApp();
  const action = useAction();
  const { status, jobs, progress, settings } = state;
  const { activity } = status;
  const drives = status.drives ?? [];
  const sideBySide = drives.length > 1 && !FOR_EVERY_DRIVE.has(activity.kind);

  // The jobs being worked on, one per busy drive.
  const working = (sideBySide ? drives.map((d) => d.activity) : [activity])
    .map((a) => (a.kind === "working" ? jobs.find((j) => j.id === a.job_id) : undefined))
    .filter((job): job is Job => job != null);
  const busyDrives = working.length;
  const current = sideBySide ? undefined : working[0];
  // MakeMKV can go quiet for minutes (unlocking a disc), so the clock keeps
  // going between its updates rather than waiting for the next one.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (busyDrives === 0) return;
    const tick = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(tick);
  }, [busyDrives]);
  const run: Runner = (work) => () => void action.run(work);
  const context = (drive: number | undefined, busy: boolean, runner: Runner): SceneContext => ({
    jobs,
    progress,
    settings,
    now,
    backend,
    go,
    busy,
    run: runner,
    drive,
  });

  const queue = reviewQueue(jobs);
  const wide = useWide();
  const recent = jobs.filter((job) => !working.some((w) => w.id === job.id)).slice(0, 8);
  const canPause = activity.kind !== "blocked" && activity.kind !== "starting";
  // Which drive a disc is in, said only when there is more than one.
  const whereIs = (job: Job): string | undefined => {
    if (!sideBySide) return undefined;
    const slot = drives.find((d) => d.activity.kind === "working" && d.activity.job_id === job.id);
    return slot ? driveLabel(slot.drive.name, slot.drive.index) : undefined;
  };

  return (
    <Page
      title="Rip"
      pane={<RecentDiscs jobs={recent} queue={queue.length} compact />}
      actions={
        canPause &&
        !status.paused && (
          <button
            type="button"
            className="btn btn--quiet"
            onClick={run(() => backend.setPaused(true))}
            title={
              busyDrives > 0
                ? `Finish ${busyDrives > 1 ? "these discs" : "this disc"}, then leave the drives alone`
                : "Leave the drives alone until resumed"
            }
          >
            <Icon name="pause" size={14} />
            {busyDrives > 1 ? "Pause after these discs" : busyDrives === 1 ? "Pause after this disc" : "Pause"}
          </button>
        )
      }
    >
      <div className={`rip rip--${busyDrives > 0 ? "working" : "idle"}${sideBySide ? " rip--drives" : ""}`}>
      {status.makemkv_key_expired && activity.kind !== "blocked" && (
        <Banner
          tone="warn"
          action={
            <button type="button" className="btn btn--sm" onClick={() => go("setup")}>
              Add a key…
            </button>
          }
        >
          MakeMKV's key has expired. Discs it reads without a key are still ripped; any it refuses will wait in the
          drive until you add a new one.
        </Banner>
      )}
      {sideBySide ? (
        <div className="stages">
          {drives.map(({ drive, activity: doing }) => (
            <DriveStage key={drive.index} drive={drive} activity={doing} context={context} />
          ))}
        </div>
      ) : (
        <StagePanel
          scene={sceneFor(activity, context(status.drive?.index, action.busy, run))}
          job={current}
          done={activity.kind === "disc_finished"}
          discSize={wide ? 232 : 176}
          error={action.error}
        />
      )}

      {working.filter(canNameNow).map((job) => (
        <NameWhileRipping key={job.id} job={job} where={whereIs(job)} />
      ))}

      {jobs
        .filter((job) => job.state === "awaiting_part")
        .map((job) => (
          <p className="hint" key={job.id}>
            <Icon name="disc" size={14} />
            {jobName(job)} is waiting for its next disc. Put it in and it can be joined on.{" "}
            <button
              type="button"
              className="link"
              disabled={action.busy}
              onClick={run(() => backend.retryJob(job.id))}
              title="There is no other disc: file what was ripped"
            >
              File it as it is
            </button>{" "}
            <ConfirmButton
              label="Discard"
              confirmLabel="Delete the rip"
              disabled={action.busy}
              onConfirm={run(() => backend.discardJob(job.id))}
            />
          </p>
        ))}

      {status.paused && busyDrives > 0 && (
        <p className="hint">
          <Icon name="pause" size={14} />
          {busyDrives > 1 ? "Pausing after these discs." : "Pausing after this disc."}{" "}
          <button type="button" className="link" onClick={run(() => backend.setPaused(false))}>
            Keep going instead
          </button>
        </p>
      )}

        <div className="rip__inline">
          <RecentDiscs jobs={recent} queue={queue.length} compact={false} />
        </div>
      </div>
    </Page>
  );
}

/** The big panel: a disc, what is happening to it, and its steps. */
function StagePanel({
  scene,
  job,
  done,
  discSize,
  error,
  label,
}: {
  scene: Scene;
  job: Job | undefined;
  done: boolean;
  discSize: number;
  error: string | null;
  /** The drive's name, when the panel is one of several. */
  label?: string;
}) {
  return (
    <section
      className={`stage stage--${scene.disc}${label ? " stage--drive" : ""}`}
      aria-live="polite"
      aria-label={label}
    >
      {label && (
        <div className="stage__drive" title={label}>
          <Icon name="disc" size={13} />
          {label}
        </div>
      )}
      <Disc mode={scene.disc} glyph={scene.glyph} fraction={scene.fraction} size={discSize} />
      <div className="stage__text">
        {/* Always there, even empty, so headlines line up from state to state. */}
        <div className="stage__eyebrow">{scene.eyebrow ?? "\u00a0"}</div>
        <h2 className="stage__headline">{scene.headline}</h2>
        {scene.detail && <p className="stage__detail">{scene.detail}</p>}
        {scene.stats && (
          <dl className="stats">
            {scene.stats.map(([name, value]) => (
              <div className={`stats__tile${name === "Now" ? " stats__tile--wide" : ""}`} key={name}>
                <dt>{name}</dt>
                <dd title={value}>{value}</dd>
              </div>
            ))}
          </dl>
        )}
        {scene.bar !== undefined && <ProgressBar fraction={scene.bar} />}
        {error && <p className="stage__error">{error}</p>}
        {scene.actions && <div className="stage__actions">{scene.actions}</div>}
      </div>
      {scene.poster?.choice && (
        <Poster path={scene.poster.choice.poster_path} title={scene.poster.choice.title} size="lg" />
      )}
      <RipSteps job={job} done={done} />
    </section>
  );
}

/** One drive's panel, when there are several side by side: its own tray, stop and errors. */
function DriveStage({
  drive,
  activity,
  context,
}: {
  drive: DriveInfo;
  activity: Activity;
  context: (drive: number | undefined, busy: boolean, run: Runner) => SceneContext;
}) {
  const action = useAction();
  const run: Runner = (work) => () => void action.run(work);
  const { state } = useApp();
  const scene = sceneFor(activity, context(drive.index, action.busy, run));
  const job = activity.kind === "working" ? state.jobs.find((j) => j.id === activity.job_id) : undefined;
  return (
    <StagePanel
      scene={scene}
      job={job}
      done={activity.kind === "disc_finished"}
      discSize={88}
      error={action.error}
      label={driveLabel(drive.name, drive.index)}
    />
  );
}

/** Turns work into a click handler that runs it and shows its error. */
type Runner = (work: () => Promise<unknown>) => () => void;

/** What a panel needs to know to show one drive, or the app as a whole. */
interface SceneContext {
  jobs: Job[];
  progress: Record<string, Progress>;
  settings: Settings;
  now: number;
  backend: Backend;
  go: (view: View, id?: string) => void;
  /** An action is under way: buttons that start another wait. */
  busy: boolean;
  run: Runner;
  /** The drive the panel is about, for its tray and "rip again". */
  drive: number | undefined;
}

/** The panel's content for `activity`. */
function sceneFor(activity: Activity, context: SceneContext): Scene {
  const { jobs, progress, settings, now, backend, go, busy, run, drive } = context;
  const current = activity.kind === "working" ? jobs.find((j) => j.id === activity.job_id) : undefined;
  switch (activity.kind) {
    case "starting":
      return { disc: "absent", glyph: "disc", headline: "Starting up", detail: "Looking for a disc drive." };

    case "blocked": {
      const copy = blockerCopy(activity.blocker);
      const needsKey =
        activity.blocker === "makemkv_expired" || activity.blocker === "makemkv_key_expired";
      return {
        disc: "absent",
        glyph: "alert",
        eyebrow: "On hold",
        headline: copy.headline,
        detail: copy.detail,
        actions: needsKey ? (
          <button type="button" className="btn btn--primary" onClick={() => go("setup")}>
            Add a MakeMKV key…
          </button>
        ) : activity.blocker === "makemkv_too_old" ? (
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
        headline: "RoxTheRipper is leaving the drive alone",
        detail: "Other apps, MakeMKV included, can use the drive. Discs you put in won't be ripped until you resume.",
        actions: (
          <>
            <button type="button" className="btn btn--primary" onClick={run(() => backend.setPaused(false))}>
              <Icon name="play" size={14} />
              Resume
            </button>
            {/* The drive's own button does nothing while the computer has a disc mounted. */}
            <button type="button" className="btn" disabled={busy} onClick={run(() => backend.openTray(drive))}>
              <Icon name="eject" size={14} />
              Open tray
            </button>
          </>
        ),
      };

    case "no_drive":
      return {
        disc: "absent",
        headline: "No disc drive found",
        detail: "Plug in a DVD drive. RoxTheRipper looks again every few seconds.",
      };

    case "waiting_for_disc":
      return activity.tray_open
        ? {
            disc: "inviting",
            eyebrow: "Ready",
            headline: "Put a disc in",
            detail: demo
              ? "This is the demo, so there's no real drive. Insert an example disc and watch it go from Read to File."
              : "Push the tray shut and RoxTheRipper takes it from there. The tray opens again when the disc is done.",
            actions: demo ? (
              <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.ripAgain())}>
                <Icon name="disc" size={14} />
                Insert a disc
              </button>
            ) : undefined,
          }
        : {
            disc: "inviting",
            eyebrow: "Ready",
            headline: "The tray is shut and empty",
            detail: "Open it to put a disc in.",
            actions: (
              <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.openTray(drive))}>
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
            <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.openTray(drive))}>
              <Icon name="eject" size={14} />
              Open tray
            </button>
            <button type="button" className="btn" disabled={busy} onClick={run(() => backend.ripAgain(drive))}>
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
            {activity.message}. RoxTheRipper keeps trying. If MakeMKV's own window is open, close it: only one program
            can use the drive at a time.
          </>
        ),
        actions: (
          <button type="button" className="btn" disabled={busy} onClick={run(() => backend.checkAgain())}>
            Try now
          </button>
        ),
      };

    case "working":
      return working(current, current ? progress[current.id] : undefined, now, (
        <ConfirmButton
          label="Stop ripping"
          icon="stop"
          outlined
          confirmLabel="Stop and delete this rip"
          onConfirm={run(() => backend.cancelRip(activity.job_id))}
        />
      ));
  }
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
  if (progress?.stage === "rip" && progress.bytes_done != null && progress.bytes_total) {
    return { done: progress.bytes_done, total: progress.bytes_total };
  }
  const total = job.titles.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0);
  const fraction = progress?.stage === "rip" ? progress.fraction : null;
  if (!total || fraction == null) return null;
  return { done: fraction * total, total };
}

/** Seconds since the step began: as last reported, plus the time since. */
function runningFor(progress: Progress | undefined, now: number): number | undefined {
  if (progress?.elapsed_secs == null) return undefined;
  const since = progress.received_at != null ? Math.max(0, Math.floor((now - progress.received_at) / 1000)) : 0;
  return progress.elapsed_secs + since;
}

const UNLOCKING = "Unlocking the disc";
/** Shown beside it: the step is silent, and long enough on some discs to look stuck. */
const UNLOCKING_NOTE = "Some discs take ten minutes or so to unlock. Nothing is stuck.";

/** What MakeMKV is doing before the copy proper, in plain words. Kept short: it sits in a tile. */
function preparing(progress: Progress | undefined): string {
  const task = progress?.task.toLowerCase() ?? "";
  if (task.includes("decrypt")) return UNLOCKING;
  if (task.includes("title")) return "Reading the list of titles";
  if (task.includes("segment")) return "Working out how the film is stitched together";
  if (task.includes("cd-rom") || task.includes("device")) return "Finding the drive";
  if (task.includes("content")) return "Reading the disc's layout";
  if (task.includes("opening")) return "Opening the disc";
  return progress?.task || "Opening the disc";
}

function working(job: Job | undefined, progress: Progress | undefined, now: number, stop: ReactNode): Scene {
  if (!job) {
    return { disc: "spinning", fraction: null, headline: "Working on a disc" };
  }
  const name = jobName(job);
  const base = { disc: "spinning" as const, actions: stop };
  const phase = progress?.phase_fraction ?? null;
  const elapsed = runningFor(progress, now);

  // Copying the whole disc before reading it ("Unlock each DVD once").
  if (job.state === "scanning" && progress?.stage === "rip" && progress.active_secs != null) {
    const read = progress.bytes_done != null ? { done: progress.bytes_done, total: progress.bytes_total } : null;
    const rate = progress.bytes_per_sec;
    return {
      ...base,
      fraction: progress.fraction,
      eyebrow: "Copying the whole disc",
      headline: name,
      detail: "Then it's read from this copy, without unlocking the disc again.",
      stats: [
        ...(progress.fraction != null ? ([["Copied", percent(progress.fraction)]] as [string, string][]) : []),
        ...(read
          ? ([["Read", read.total ? sizeOf(read.done, read.total) : size(read.done)]] as [string, string][])
          : []),
        ["Speed", rate ? speed(rate) : "…"],
        ["Time left", timeLeftShort(progress.eta_secs ?? null) ?? "…"],
      ],
      bar: progress.fraction,
    };
  }
  if (job.state === "scanning") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Reading the disc",
      headline: name,
      detail: preparing(progress) === UNLOCKING ? UNLOCKING_NOTE : undefined,
      stats: [
        ["Now", preparing(progress)],
        ["Time so far", elapsed != null ? clockTime(elapsed) : "0:00"],
      ],
      bar: phase,
    };
  }
  if (job.state === "identifying") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Identifying",
      headline: name,
      detail: "Looking it up on TMDB.",
      bar: null,
    };
  }

  // Ripping (or a moment either side of it).
  const fraction = progress?.stage === "rip" ? progress.fraction : null;
  const many = progress != null && progress.title_count > 1;
  const read = bytesRead(job, progress);
  const active = progress?.active_secs ?? null;
  // The recent speed; failing that, the average since copying began.
  const rate = progress?.bytes_per_sec || (read && active && active >= 10 ? read.done / active : null);

  const titleOf: [string, string][] = many ? [["Title", `${progress.title_index} of ${progress.title_count}`]] : [];
  const stats: [string, string][] =
    fraction != null
      ? [
          ["Copied", percent(fraction)],
          ...(read ? ([["Read", sizeOf(read.done, read.total)]] as [string, string][]) : []),
          ["Speed", rate ? speed(rate) : "…"],
          ["Time left", timeLeftShort(progress?.eta_secs ?? null) ?? "…"],
          ...titleOf,
        ]
      : [["Now", preparing(progress)], ["Time so far", elapsed != null ? clockTime(elapsed) : "0:00"], ...titleOf];

  return {
    ...base,
    fraction,
    eyebrow: "Copying",
    headline: name,
    stats,
    bar: fraction ?? phase,
    poster: job,
  };
}

/**
 * The steps of a disc, with where it is now. With no disc the row still
 * shows, every step yet to come: it says what will happen to the next disc,
 * and the panel keeps its shape when one goes in. A finished disc still in
 * the drive has every step ticked.
 */
function RipSteps({ job, done }: { job: Job | undefined; done: boolean }) {
  const steps = ["Read", "Identify", "Copy", "Check", "File"];
  const at = done
    ? steps.length
    : !job
    ? -1
    : job.state === "scanning"
      ? 0
      : job.state === "identifying"
        ? 1
        : job.state === "ripping"
          ? 2
          : 3;
  return (
    <ol
      className={`ripsteps${job || done ? "" : " ripsteps--idle"}`}
      aria-label={job || done ? "Progress through this disc" : "What happens to each disc"}
    >
      {steps.map((label, index) => {
        const state = index < at ? "done" : index === at ? "now" : "next";
        return (
          <li key={label} className={`ripstep ripstep--${state}`}>
            <span className="ripstep__mark" aria-hidden="true">
              {state === "done" ? <Icon name="check" size={11} /> : index + 1}
            </span>
            {label}
          </li>
        );
      })}
    </ol>
  );
}

/** While an unsure disc rips, let the person say which film it is, and whether another disc follows. */
function NameWhileRipping({ job, where }: { job: Job; where?: string }) {
  const { backend, state } = useApp();
  const action = useAction();
  const saved = job.chosen_during_rip ? job.choice : null;
  // Shown at once; the app catches up a moment later.
  const [picked, setPicked] = useState<MovieChoice | null>(saved);
  const [keep, setKeep] = useState(Boolean(job.keep_for_next_disc));
  useEffect(() => setPicked(saved), [saved?.tmdb_id]); // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => setKeep(Boolean(job.keep_for_next_disc)), [job.keep_for_next_disc]);

  const send = (choice: MovieChoice | null, more: boolean) => {
    const before = { picked, keep };
    setPicked(choice);
    setKeep(more);
    void action.run(() => backend.chooseDuringRip(job.id, choice, more)).then((ok) => {
      if (!ok) {
        setPicked(before.picked);
        setKeep(before.keep);
      }
    });
  };
  // A disc well short of the film it is named as is most likely its first disc.
  const choose = (choice: MovieChoice | null) => send(choice, choice != null && isShortOf(job, choice));

  // This film's earlier disc is already waiting: this one is joined onto it.
  const waiting = picked
    ? state.jobs.find((other) => other.state === "awaiting_part" && other.choice?.tmdb_id === picked.tmdb_id)
    : undefined;

  const said = !picked ? "Which film is this?" : waiting ? "The next disc of a film that's waiting" : "This disc's film";
  // With discs in more than one drive, say which disc is meant.
  const heading = where ? `${said} (${where})` : said;

  return (
    <section className="namenow">
      <div className="namenow__head">
        <h2>{heading}</h2>
        {!picked && <p className="muted">Pick it now and RoxTheRipper carries on from there when the copy finishes.</p>}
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
      {picked && waiting && (
        <p className="namenow__note">
          The first disc of {picked.title} is waiting. When this copy finishes, you'll be asked to join this disc onto
          it.
        </p>
      )}
      {picked && !waiting && (
        <div className="namenow__then">
          <h3>When the copy finishes</h3>
          <ul className="choices">
            <li>
              <label className={`choice${keep ? "" : " choice--on"}`}>
                <input
                  type="radio"
                  name={`then-${job.id}`}
                  checked={!keep}
                  disabled={action.busy}
                  onChange={() => send(picked, false)}
                />
                <span className="choice__name">File it in the library</span>
                <span className="choice__facts">The whole film is on this disc</span>
              </label>
            </li>
            <li>
              <label className={`choice${keep ? " choice--on" : ""}`}>
                <input
                  type="radio"
                  name={`then-${job.id}`}
                  checked={keep}
                  disabled={action.busy}
                  onChange={() => send(picked, true)}
                />
                <span className="choice__name">Keep it for the next disc</span>
                <span className="choice__facts">The film carries on onto another disc</span>
              </label>
            </li>
          </ul>
          {keep && (
            <p className="namenow__note">
              It waits on this computer. Put the next disc in and the two are joined into one file, then copied to the
              library once.
            </p>
          )}
        </div>
      )}
    </section>
  );
}

/** True when the disc's film runs well short of the picked film's running time, when both are known. */
function isShortOf(job: Job, choice: MovieChoice): boolean {
  const secs = job.titles[0]?.duration_secs;
  const mins = job.candidates.find((c) => c.movie.id === choice.tmdb_id)?.runtime_mins;
  return secs != null && mins != null && secs < mins * 60 * 0.8;
}

/** True when the window is wide enough for the roomy layout. */
function useWide(): boolean {
  const query = "(min-width: 1181px)";
  const [wide, setWide] = useState(() => window.matchMedia(query).matches);
  useEffect(() => {
    const list = window.matchMedia(query);
    const change = () => setWide(list.matches);
    list.addEventListener("change", change);
    return () => list.removeEventListener("change", change);
  }, []);
  return wide;
}

/** Recent discs: a compact list in the side pane, full rows under the panel on narrow windows. */
function RecentDiscs({ jobs, queue, compact }: { jobs: Job[]; queue: number; compact: boolean }) {
  const { go } = useApp();
  return (
    <section className={compact ? "recent recent--compact" : "section"}>
      {queue > 0 && (
        <button type="button" className="callout" onClick={() => go("review")}>
          <Icon name="inbox" size={18} />
          <span className="callout__text">
            <strong>
              {plural(queue, "rip")} {queue === 1 ? "needs" : "need"} a look
            </strong>
            {!compact && <span>Ripped, but RoxTheRipper couldn't name {queue === 1 ? "it" : "them"} with confidence.</span>}
          </span>
          <Icon name="chevron" size={16} />
        </button>
      )}
      <div className="section__head">
        <h2>Recent discs</h2>
        <button type="button" className="link" onClick={() => go("history")}>
          All history
        </button>
      </div>
      {jobs.length === 0 ? (
        <p className="muted">Discs you rip appear here.</p>
      ) : compact ? (
        <ul className="recent__list">
          {jobs.map((job) => {
            const status = jobStatus(job);
            return (
              <li key={job.id}>
                <button
                  type="button"
                  className="recent__row"
                  onClick={() => go(job.state === "needs_review" ? "review" : "history", job.id)}
                >
                  <Poster path={job.choice?.poster_path ?? null} title={jobName(job)} size="sm" />
                  <span className="recent__name">{jobName(job)}</span>
                  <span className="recent__meta">
                    <Chip tone={status.tone} icon={status.icon}>
                      {status.label}
                    </Chip>
                    <span className="muted">{dayOrTime(job.created_at)}</span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      ) : (
        <ul className="list list--jobs">
          {jobs.map((job) => (
            <JobRow key={job.id} job={job} />
          ))}
        </ul>
      )}
    </section>
  );
}

function dayOrTime(unix: number): string {
  const day = dayLabel(unix);
  return day === "Today" ? timeOfDay(unix) : day;
}
