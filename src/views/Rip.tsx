import { useEffect, useRef, useState, type ReactNode } from "react";
import { AlsoOnDisc, copyingAfterFilm, filmInRip, offersMore } from "../components/AlsoOnDisc";
import { Disc, type DiscMode } from "../components/Disc";
import { FilmPicker } from "../components/FilmPicker";
import { SeriesPicker, type SeriesPick } from "../components/SeriesPicker";
import type { IconName } from "../components/Icon";
import { Icon } from "../components/Icon";
import { canFileAgain, filingHeld, JobRow, jobStatus } from "../components/JobRow";
import { LibraryOffline } from "../components/LibraryOffline";
import { CopyWhileRipping, passedOver } from "../components/WhichCopy";
import { Banner, Chip, ConfirmButton, Page, Poster, ProgressBar, RevealButton, useAction } from "../components/ui";
import { demo, type Backend } from "../lib/backend";
import { blockerCopy, MAKEMKV_KEY_EXPIRED, MAKEMKV_KEY_EXPIRED_STILL_RIPPING, sentence } from "../lib/copy";
import {
  clockTime,
  dayLabel,
  driveLabel,
  jobName,
  percent,
  plural,
  runtime,
  size,
  sizeOf,
  speed,
  timeLeft,
  timeLeftShort,
  timeOfDay,
} from "../lib/format";
import { reviewQueue, useApp, type View } from "../lib/store";
import type { Activity, DiscItem, DriveInfo, DriveStatus, Job, MovieChoice, Progress, Settings, Status } from "../lib/types";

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
  /** A disc is being worked on: every part keeps its room, filled or not, so nothing moves from step to step. */
  working?: boolean;
  /** The same in a few words, for a drive's row when there are several. */
  brief?: ReactNode;
  /** The drive wants a person: a disc to take out, or something gone wrong. */
  wantsYou?: boolean;
  /** Trouble reading the disc, in a few words, for a drive's row in place of its figures. */
  trouble?: string;
  /**
   * What a screen reader is told when this changes, if not the eyebrow and
   * headline. Only ever a change of state: never a figure that moves as the
   * disc copies, or it would be read out again at every tick.
   */
  says?: string;
}

/** The sentence a screen reader hears for `scene`. */
function announce(scene: Scene): string {
  if (scene.says) return scene.says;
  return [scene.eyebrow, scene.headline].filter(Boolean).join(". ") + ".";
}

/** What holds up every drive at once. With several drives it is said once, above their rows. */
const FOR_EVERY_DRIVE: ReadonlySet<Activity["kind"]> = new Set(["starting", "blocked", "paused", "no_drive"]);

/** Once a second drive has been seen, the screen keeps a row per drive, so unplugging one doesn't rearrange it. */
let seenSeveral = false;

/** Each drive's name, numbered where two are the same model. */
function driveLabels(slots: DriveStatus[]): Map<number, string> {
  const names = slots.map((slot) => driveLabel(slot.drive.name, slot.drive.index));
  const labels = new Map<number, string>();
  slots.forEach((slot, at) => {
    const same = names.filter((name) => name === names[at]).length;
    const nth = names.slice(0, at + 1).filter((name) => name === names[at]).length;
    labels.set(slot.drive.index, same > 1 ? `${names[at]} · ${nth}` : (names[at] ?? ""));
  });
  return labels;
}

/**
 * Library folders whose drive or share isn't connected, as the checks Setup
 * shows last found, and what waits in staging to go into them.
 */
function useLibraryAway(): { paths: string[]; waiting: string | null } {
  const { state, refreshPreflight } = useApp();
  const waiting = state.jobs.filter((job) => job.state === "waiting_for_library");
  // A rip held up for the library is news of a share gone: look again, so the
  // notice doesn't wait for the window to be brought back to the front.
  const held = waiting.map((job) => job.id).join(",");
  useEffect(() => {
    if (held) void refreshPreflight().catch(() => undefined);
  }, [held, refreshPreflight]);
  const paths = (state.preflight?.checks ?? [])
    .filter((check) => (check.id === "movies" || check.id === "shows") && check.code === "not_connected")
    .map((check) => check.path ?? (check.id === "movies" ? state.settings.movies_dir : state.settings.shows_dir));
  if (paths.length === 0 || waiting.length === 0) return { paths, waiting: null };
  const sizes = waiting.flatMap((job) => job.titles.filter((t) => t.file != null).map((t) => t.size_bytes));
  const total = sizes.every((s) => s != null) ? sizes.reduce<number>((sum, s) => sum + (s ?? 0), 0) : null;
  const count = waiting.length === 1 ? "1 rip" : `${waiting.length} rips`;
  return {
    paths,
    waiting: `${count}${total ? ` (${size(total)})` : ""} ${waiting.length === 1 ? "is waiting in staging, and is filed by itself" : "are waiting in staging, and are filed by themselves"} once the library is back.`,
  };
}

export function Rip() {
  const { state, backend, go, useMakemkv } = useApp();
  const away = useLibraryAway();
  const action = useAction();
  const { status, jobs, progress, settings } = state;
  const { activity } = status;
  const listed = status.drives ?? [];
  if (listed.length > 1) seenSeveral = true;
  const drives: DriveStatus[] =
    listed.length > 1 ? listed : seenSeveral && status.drive ? [{ drive: status.drive, activity }] : [];
  const several = drives.length > 0;
  // Something holds every drive: said once above the rows, which stay where they are.
  const held = several && FOR_EVERY_DRIVE.has(activity.kind);
  const sideBySide = several && !held;
  const labels = driveLabels(drives);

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
    several,
    findMakemkv: () => useMakemkv(null),
    libraryAway: away.paths.length > 0,
    filingPaused: !!status.filing_paused,
  });

  const queue = reviewQueue(jobs);
  const wide = useWide();
  const recent = jobs.filter((job) => !working.some((w) => w.id === job.id)).slice(0, 8);
  const canPause = activity.kind !== "blocked" && activity.kind !== "starting";
  const filing = jobs.filter((job) => job.state === "moving");
  const heldScene = held ? sceneFor(activity, context(undefined, action.busy, run)) : null;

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
      <div className={`rip rip--${busyDrives > 0 ? "working" : "idle"}${several ? " rip--drives" : ""}`}>
      {/* Strips that come and go are said aloud from here, which is always there, and only by
          their state: their figures change every second. */}
      <p className="sr-only" aria-live="polite">
        {heldScene ? announce(heldScene) : ""}
      </p>
      <p className="sr-only" aria-live="polite">
        {filingSays(filingQueue(filing, status, progress))}
      </p>
      {status.makemkv_key_expired && activity.kind !== "blocked" && (
        <Banner
          tone="warn"
          action={
            <button type="button" className="btn btn--sm" onClick={() => go("setup")}>
              Add a key…
            </button>
          }
        >
          {MAKEMKV_KEY_EXPIRED}. {MAKEMKV_KEY_EXPIRED_STILL_RIPPING}
        </Banner>
      )}
      <LibraryOffline paths={away.paths} waiting={away.waiting} />
      {several ? (
        <>
          {heldScene && <HeldStrip scene={heldScene} error={action.error} />}
          <ul className="drives">
            {drives.map(({ drive, activity: doing }) => (
              <DriveRow
                key={drive.index}
                drive={drive}
                activity={doing}
                held={held ? activity.kind : null}
                label={labels.get(drive.index) ?? ""}
                context={context}
              />
            ))}
          </ul>
        </>
      ) : (
        <StagePanel
          scene={sceneFor(activity, context(status.drive?.index, action.busy, run))}
          job={current}
          done={activity.kind === "disc_finished" ? stepsDone(jobs.find((j) => j.id === activity.job_id)) : 0}
          filing={activity.kind === "disc_finished" && jobs.find((j) => j.id === activity.job_id)?.state === "moving"}
          discSize={wide ? 232 : 176}
          error={action.error}
        />
      )}

      {!several && working.filter(canNameNow).map((job) => <NameWhileRipping key={job.id} job={job} bring />)}
      {!several && working.filter(canSayBoxNow).map((job) => <EpisodesOrFilm key={job.id} job={job} bring />)}
      {/* Nothing waits on it, so it is not scrolled to. */}
      {!several && working.filter(placedWhileRipping).map((job) => <PlacedWhileRipping key={job.id} job={job} />)}
      {!several && working.filter(asksWhichCopy).map((job) => <CopyWhileRipping key={job.id} job={job} bring />)}
      {/* An offer, not a question: it is not scrolled to, and nothing waits on it. */}
      {!several &&
        working.filter(offersMore).map((job) => <AlsoOnDisc key={job.id} job={job} progress={progress[job.id]} />)}

      {filing.length > 0 && <FilingNow jobs={filing} status={status} progress={progress} />}

      {jobs
        .filter((job) => job.state === "awaiting_part")
        .map((job) => (
          <WaitingForNextDisc key={job.id} job={job} />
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
  filing = false,
  discSize,
  error,
}: {
  scene: Scene;
  job: Job | undefined;
  /** Steps a finished disc got through; 0 while a disc is in progress or there is none. */
  done: number;
  /** The finished disc's rip is being filed now. */
  filing?: boolean;
  discSize: number;
  error: string | null;
}) {
  return (
    <section className={`stage stage--${scene.disc}${scene.working ? " stage--working" : ""}`}>
      {/* Only what changes of state: the figures beside it change every second. */}
      <p className="sr-only" aria-live="polite">
        {announce(scene)}
      </p>
      <Disc mode={scene.disc} glyph={scene.glyph} fraction={scene.fraction} size={discSize} />
      <div className="stage__text">
        {/* Always there, even empty, so headlines line up from state to state. */}
        <div className="stage__eyebrow">{scene.eyebrow ?? "\u00a0"}</div>
        <h2 className="stage__headline" title={scene.headline}>
          {scene.headline}
        </h2>
        {(scene.detail || scene.working) && <p className="stage__detail">{scene.detail}</p>}
        {(scene.stats || scene.working) && (
          <dl className="stats">
            {(scene.stats ?? []).map(([name, value]) => (
              <div className={`stats__tile${name === "Now" ? " stats__tile--wide" : ""}`} key={name}>
                <dt>{name}</dt>
                <dd title={value}>{value}</dd>
              </div>
            ))}
          </dl>
        )}
        {scene.bar !== undefined && <ProgressBar fraction={scene.bar} />}
        {error && (
          <p className="stage__error" role="alert">
            {error}
          </p>
        )}
        {scene.actions && <div className="stage__actions">{scene.actions}</div>}
      </div>
      {/* The poster's place is kept from the moment a disc goes in, so the
          text beside it doesn't narrow when the film is found. */}
      {scene.poster?.choice ? (
        <Poster path={scene.poster.choice.poster_path} title={scene.poster.choice.title} size="lg" />
      ) : (
        scene.working && <div className="poster poster--lg poster--wait" aria-hidden="true" />
      )}
      <RipSteps job={job} done={done} filing={filing} />
    </section>
  );
}

/** With several drives: what holds all of them up, said once above their rows. */
function HeldStrip({ scene, error }: { scene: Scene; error: string | null }) {
  return (
    <section className="heldstrip">
      <Icon name={scene.glyph ?? "disc"} size={20} />
      <div className="heldstrip__text">
        <h2>{scene.headline}</h2>
        {scene.detail && <p>{scene.detail}</p>}
        {error && (
          <p className="stage__error" role="alert">
            {error}
          </p>
        )}
      </div>
      {scene.actions && <div className="heldstrip__actions">{scene.actions}</div>}
    </section>
  );
}

/**
 * One drive's row, when there are several. Every row has the same parts in
 * the same places whatever its drive is doing, so the list never rearranges:
 * the disc or poster, the drive's name and state, one line of figures, a
 * bar, and its buttons at the end.
 */
function DriveRow({
  drive,
  activity,
  held,
  label,
  context,
}: {
  drive: DriveInfo;
  activity: Activity;
  /** What is holding every drive, when something is. */
  held: Activity["kind"] | null;
  label: string;
  context: (drive: number | undefined, busy: boolean, run: Runner) => SceneContext;
}) {
  const action = useAction();
  const run: Runner = (work) => () => void action.run(work);
  const { state } = useApp();
  const ctx = context(drive.index, action.busy, run);
  const scene = held ? heldDrive(drive, held, ctx) : sceneFor(activity, ctx);
  const job = !held && activity.kind === "working" ? state.jobs.find((j) => j.id === activity.job_id) : undefined;
  const naming = job != null && (canNameNow(job) || canSayBoxNow(job));
  const figures = scene.stats?.map(([name, value]) => figure(name, value)).join(" · ");
  return (
    <li className={`driverow driverow--${scene.disc}${scene.wantsYou || naming ? " driverow--you" : ""}`} aria-label={label}>
      <div className="driverow__art">
        {scene.poster?.choice ? (
          <Poster path={scene.poster.choice.poster_path} title={scene.poster.choice.title} size="sm" />
        ) : (
          <Disc mode={scene.disc} glyph={scene.glyph} fraction={scene.fraction} size={64} />
        )}
      </div>
      <div className="driverow__main">
        {/* The row's figures change every second, so only its state is said aloud. */}
        <p className="sr-only" aria-live="polite">
          {label}: {announce(scene)}
        </p>
        <div className="driverow__top">
          <span className="driverow__drive" title={label}>
            {label}
          </span>
          <span className="stage__eyebrow">
            {scene.eyebrow ?? ""}
          </span>
          {(scene.wantsYou || naming) && <Chip tone="warn">Needs you</Chip>}
        </div>
        <h2 className="driverow__headline" title={scene.headline}>
          {scene.headline}
        </h2>
        <div className="driverow__detail">
          {scene.trouble ? <span className="stage__trouble">{scene.trouble}</span> : figures || scene.brief || scene.detail || "\u00a0"}
        </div>
        <div className="driverow__bar">{scene.bar !== undefined && <ProgressBar fraction={scene.bar} />}</div>
        {action.error && (
          <p className="stage__error" role="alert">
            {action.error}
          </p>
        )}
      </div>
      <div className="driverow__actions">{scene.actions}</div>
      {/* The same five steps as the big panel has, along the foot of the row. */}
      <RipSteps
        job={job}
        done={!held && activity.kind === "disc_finished" ? stepsDone(state.jobs.find((j) => j.id === activity.job_id)) : 0}
        filing={!held && activity.kind === "disc_finished" && state.jobs.find((j) => j.id === activity.job_id)?.state === "moving"}
      />
      {job && canNameNow(job) && <NameWhileRipping job={job} />}
      {job && canSayBoxNow(job) && <EpisodesOrFilm job={job} />}
      {job && placedWhileRipping(job) && <PlacedWhileRipping job={job} />}
      {job && asksWhichCopy(job) && <CopyWhileRipping job={job} />}
      {/* What else the disc holds is an offer: it never makes this the drive that needs you. */}
      {job && offersMore(job) && <AlsoOnDisc job={job} progress={ctx.progress[job.id]} />}
    </li>
  );
}

/**
 * How many of the five steps a disc still in the drive got through: none if it
 * has no rip to show, all five once it is filed, and all but File while it is
 * copied but not yet filed (being filed, waiting to be named or for the
 * library, filing stopped, or filing failed with the copy safe in staging).
 */
function stepsDone(job: Job | undefined): number {
  if (!job || job.state === "done") return 5;
  if (job.state === "failed") return canFileAgain(job) ? 4 : 0;
  if (job.state === "interrupted" || job.state === "cancelled" || job.state === "discarded") return 0;
  return 4;
}

/** A figure as it reads in a line of them: `39%`, `16 min left`. */
function figure(name: string, value: string): string {
  if (name === "Time left") return value === "…" ? "working out the time left" : `${value} left`;
  if (name === "Time so far") return `${value} so far`;
  if (name === "Speed" && value === "…") return "";
  return value;
}

/** A drive's row while something holds every drive: what is in it, and its tray. */
function heldDrive(drive: DriveInfo, held: Activity["kind"], context: SceneContext): Scene {
  const { busy, run, backend } = context;
  const disc = drive.disc_label.trim();
  return {
    disc: drive.state === "inserted" ? "still" : "absent",
    glyph: "disc",
    eyebrow: held === "paused" ? "Paused" : "On hold",
    headline: drive.state === "inserted" ? (disc ? `${disc} is in the drive` : "A disc is in the drive") : "No disc",
    brief: held === "paused" ? "Left alone until you resume." : "Waiting for the trouble above to be put right.",
    // The drive's own button does nothing while the computer has a disc mounted.
    actions:
      held === "paused" ? (
        <button type="button" className="btn btn--sm" disabled={busy} onClick={run(() => backend.openTray(drive.index))}>
          <Icon name="eject" size={14} />
          Open tray
        </button>
      ) : undefined,
  };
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
  /** There is a row per drive: a disc's result belongs to the drive it was in. */
  several: boolean;
  /** Stop using the MakeMKV chosen in Settings, for one found in the usual places. */
  findMakemkv: () => Promise<void>;
  /** The notice above says the library can't be reached, so a panel needn't say so again. */
  libraryAway: boolean;
  /** All filing is paused, so a rip that has just finished waits to be filed. */
  filingPaused: boolean;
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
        ) : activity.blocker === "makemkv_chosen_unusable" ? (
          <>
            <button type="button" className="btn btn--primary" disabled={busy} onClick={run(context.findMakemkv)}>
              Find it for me
            </button>
            <button type="button" className="btn" onClick={() => go("settings")}>
              Open Settings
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
        headline: context.several ? "Leaving the drives alone" : "Leaving the drive alone",
        detail: `Other apps, MakeMKV included, can use ${context.several ? "them" : "the drive"}. Discs you put in won't be ripped until you resume.`,
        actions: (
          <>
            <button type="button" className="btn btn--primary" onClick={run(() => backend.setPaused(false))}>
              <Icon name="play" size={14} />
              Resume
            </button>
            {/* The drive's own button does nothing while the computer has a disc mounted.
                With several drives each row has its own. */}
            {drive !== undefined && (
              <button type="button" className="btn" disabled={busy} onClick={run(() => backend.openTray(drive))}>
                <Icon name="eject" size={14} />
                Open tray
              </button>
            )}
          </>
        ),
      };

    case "no_drive":
      return {
        disc: "absent",
        headline: "No disc drive found",
        detail: "Plug in a DVD drive. RoxTheRipper looks again every few seconds.",
      };

    case "waiting_for_disc": {
      const last = lastDisc(jobs, drive, context.several);
      const result = last && <LastDisc job={last} />;
      return activity.tray_open
        ? {
            disc: "inviting",
            eyebrow: "Ready",
            headline: "Put a disc in",
            detail: (
              <>
                {demo
                  ? "This is the demo, so there's no real drive. Insert an example disc and watch it go from Read to File."
                  : "Push the tray shut and RoxTheRipper takes it from there. The tray opens again when the disc is done."}
                {result}
              </>
            ),
            brief: result ?? "Push the tray shut and it starts.",
            actions: demo ? (
              <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.ripAgain(drive))}>
                <Icon name="disc" size={14} />
                Insert a disc
              </button>
            ) : undefined,
          }
        : {
            disc: "inviting",
            eyebrow: "Ready",
            headline: "The tray is shut and empty",
            detail: (
              <>
                Open it to put a disc in.
                {result}
              </>
            ),
            brief: result ?? "Open it to put a disc in.",
            actions: (
              <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.openTray(drive))}>
                <Icon name="eject" size={14} />
                Open tray
              </button>
            ),
          };
    }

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
      const name = finished ? jobName(finished) : "This disc";
      const takeOut = settings.auto_eject
        ? "The tray didn't open by itself. Take the disc out to carry on."
        : "Take the disc out to carry on. (Opening the tray automatically is turned off in Settings.)";
      const tray = (
        <button type="button" className="btn btn--primary" disabled={busy} onClick={run(() => backend.openTray(drive))}>
          <Icon name="eject" size={14} />
          Open tray
        </button>
      );
      // A long job to start with one click by mistake.
      const again = (
        <ConfirmButton
          label="Rip it again"
          confirmLabel="Yes, rip it again"
          cancelLabel="No"
          danger={false}
          outlined
          disabled={busy}
          onConfirm={run(() => backend.ripAgain(drive))}
        />
      );
      const went = finished?.state;
      // Copied, and safe in staging: filing it again is what's wanted, not ripping the disc again.
      const fileAgain = (label: string) =>
        finished && (
          <button type="button" className="btn" disabled={busy} onClick={run(() => backend.retryJob(finished.id))}>
            {label}
          </button>
        );
      if (went === "failed" && finished && canFileAgain(finished)) {
        return {
          disc: "absent",
          glyph: "alert",
          eyebrow: "Not filed",
          headline: `${name} couldn't be filed`,
          detail: (
            <>
              {finished.error ? `${finished.error} ` : ""}
              It's copied and safe in staging, so the disc doesn't need ripping again. Put the trouble right, then try
              filing it again. {takeOut}
            </>
          ),
          brief: finished.error ?? "Copied, but not filed. The copy is safe in staging.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              {fileAgain("Try filing again")}
            </>
          ),
        };
      }
      if (went === "moving" && finished && filingHeld(finished, context.filingPaused)) {
        return {
          disc: "done",
          eyebrow: "Filing paused",
          headline: `${name} is waiting to be filed`,
          detail: `It's copied and safe in staging. ${finished.filing_paused ? "You paused filing it" : "All filing is paused"}, so it's filed once you resume${finished.filing_paused ? " it" : ""} below. ${takeOut}`,
          brief: "Copied, and waiting while filing is paused. Take the disc out.",
          wantsYou: true,
          actions: tray,
        };
      }
      if (went === "moving") {
        return {
          disc: "done",
          eyebrow: "Filing",
          headline: `${name} is being filed`,
          detail: `It's copied, and on its way into your library. ${takeOut}`,
          brief: "Copied, and being filed. Take the disc out.",
          wantsYou: true,
          actions: tray,
        };
      }
      if (went === "waiting_for_library") {
        return {
          disc: "done",
          eyebrow: "Not filed yet",
          headline: `${name} is waiting for the library`,
          detail: context.libraryAway
            ? `It's copied and safe in staging. ${takeOut}`
            : `It's copied and safe in staging. It will be filed as soon as the library folder can be reached. ${takeOut}`,
          brief: "Copied, and waiting for the library. Take the disc out.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              {finished && canFileAgain(finished) && fileAgain("Try filing now")}
            </>
          ),
        };
      }
      if (went === "filing_stopped") {
        return {
          disc: "done",
          eyebrow: "Not filed",
          headline: `Filing ${name} was stopped`,
          detail: `It's copied and safe in staging. Filing starts again from the beginning when you ask. ${takeOut}`,
          brief: "Copied, but filing was stopped. Take the disc out.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              {finished && canFileAgain(finished) && fileAgain("File now")}
            </>
          ),
        };
      }
      if (went === "awaiting_part") {
        return {
          disc: "done",
          eyebrow: "Not filed yet",
          headline: `${name} is waiting for its next disc`,
          detail: `It's copied and kept in staging, so the next disc can be joined on. Put that disc in once this one is out, or file it as it is. ${takeOut}`,
          brief: "Copied, and kept for the next disc. Take the disc out.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              {finished && canFileAgain(finished) && fileAgain("File as it is")}
            </>
          ),
        };
      }
      if (went === "discarded") {
        return {
          disc: "absent",
          glyph: "trash",
          eyebrow: "Discarded",
          headline: `${name} was discarded`,
          detail: `Nothing was filed. ${takeOut}`,
          brief: "Discarded, so nothing was filed. Take the disc out.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              {again}
            </>
          ),
        };
      }
      if (went === "failed" || went === "interrupted" || went === "cancelled") {
        const stopped = went === "cancelled";
        return {
          disc: "absent",
          glyph: stopped ? "stop" : "alert",
          eyebrow: stopped ? "Stopped" : "Not ripped",
          headline: stopped ? `${name} was stopped` : `${name} couldn't be ripped`,
          detail: (
            <>
              {!stopped && finished?.error ? `${finished.error} ` : ""}
              Nothing was filed. Take the disc out, or try it again.
            </>
          ),
          brief: stopped ? "Nothing was filed. The disc is still in the drive." : (finished?.error ?? "Nothing was filed."),
          wantsYou: true,
          actions: (
            <>
              {tray}
              {again}
            </>
          ),
        };
      }
      if (went === "needs_review") {
        return {
          disc: "done",
          eyebrow: "Ripped",
          headline: `${name} needs a look`,
          detail: finished?.doubted
            ? `It's ripped, and waiting in Needs review because you said ${finished.kind === "tv" ? "they weren't the right episodes" : "it wasn't the right film"}. ${takeOut}`
            : `It's ripped, but RoxTheRipper couldn't name it with confidence, so it's waiting in Needs review. ${takeOut}`,
          brief: "Ripped, and waiting in Needs review. Take the disc out.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              <button type="button" className="btn" onClick={() => finished && go("review", finished.id)}>
                Review
              </button>
            </>
          ),
        };
      }
      if (finished && passedOver(finished)) {
        return {
          disc: "done",
          eyebrow: "Not ripped",
          headline: `${name} is already in your library`,
          detail: `So this disc wasn't ripped. If it's a better copy, or a different cut, rip it anyway and choose which to keep. ${takeOut}`,
          brief: "Already in your library, so it wasn't ripped.",
          wantsYou: true,
          actions: (
            <>
              {tray}
              <button type="button" className="btn" disabled={busy} onClick={run(() => backend.ripAnyway(finished.id))}>
                Rip it anyway
              </button>
            </>
          ),
        };
      }
      return {
        disc: "done",
        eyebrow: "Finished",
        headline: finished ? `${name} is done` : "This disc is done",
        detail: takeOut,
        brief: "Take the disc out to carry on.",
        wantsYou: true,
        actions: (
          <>
            {tray}
            {again}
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
        brief: activity.message,
        wantsYou: true,
        detail: (
          <>
            {sentence(activity.message)} RoxTheRipper keeps trying. If MakeMKV's own window is open, close it: only one program
            can use the drive at a time.
          </>
        ),
        actions: (
          <button type="button" className="btn" disabled={busy} onClick={run(() => backend.checkAgain())}>
            Try now
          </button>
        ),
      };

    case "working": {
      // A film the app matched by itself can be called wrong while it copies:
      // the rip then waits in review instead of being filed under that name.
      const matched =
        current?.state === "ripping" && current.kind === "movie" && current.choice != null && !current.chosen_during_rip;
      // Once the film is copied and something else from its disc is being copied after it,
      // stopping costs only that: the film is kept, and filed, or waits in review when you have
      // said it is the wrong film. When the film was filed before, what this rip copied first is
      // what is kept. The button says which it is, and is a new one at each change, so a
      // "delete" half-pressed can't become something else.
      const kept =
        copyingAfterFilm(current).length === 0 || !current
          ? null
          : current.doubted
            ? "Stop and keep it for review"
            : filmInRip(current)
              ? "Stop and file the film"
              : "Stop and file what is copied";
      // A TV disc with episodes copied can be stopped and those kept.
      const episodes = current ? episodesKept(current, progress[current.id]) : 0;
      return working(current, current ? progress[current.id] : undefined, now, (
        <>
          {kept ? (
            <ConfirmButton
              key={kept}
              label="Stop copying"
              icon="stop"
              outlined
              confirmLabel={kept}
              cancelLabel="Carry on"
              onConfirm={run(() => backend.cancelRip(activity.job_id))}
            />
          ) : episodes !== 0 ? (
            <StopKeeping
              key="episodes"
              copied={episodes}
              onKeep={run(() => backend.stopAndKeep(activity.job_id))}
              onDelete={run(() => backend.cancelRip(activity.job_id))}
            />
          ) : (
            <ConfirmButton
              key="film"
              label="Stop ripping"
              icon="stop"
              outlined
              confirmLabel="Stop and delete this rip"
              onConfirm={run(() => backend.cancelRip(activity.job_id))}
            />
          )}
          {matched && current && (
            <button
              type="button"
              className="btn btn--quiet"
              disabled={busy}
              title={
                current.doubted
                  ? "File it as this film when the copy finishes"
                  : "Carry on copying, but keep it in Needs review to be named instead of filing it as this film"
              }
              onClick={run(() => backend.doubtMatch(current.id, !current.doubted))}
            >
              {current.doubted ? "It is this film" : "Not this film?"}
            </button>
          )}
        </>
      ));
    }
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

/** A film still copying that the library already has as another copy: which to keep can be said now. */
function asksWhichCopy(job: Job): boolean {
  return job.state === "ripping" && job.kind === "movie" && job.in_the_way != null && !job.doubted;
}

/** Episodes the app couldn't place, still ripping: the season and disc number off the box can be given now. */
function canSayBoxNow(job: Job): boolean {
  return job.state === "ripping" && job.kind === "tv" && job.titles.every((t) => !t.target);
}

/**
 * Episodes the app placed by itself, still ripping, to be filed unseen: what they will be filed as
 * can be shown now, and said to be wrong. Not a disc you named as a film while it copied.
 */
function placedWhileRipping(job: Job): boolean {
  return (
    job.state === "ripping" &&
    job.kind === "tv" &&
    job.choice == null &&
    job.titles.length > 0 &&
    job.titles.every((t) => t.target != null)
  );
}

/** Bytes of the disc read so far, judged from MakeMKV's progress. */
function bytesRead(job: Job, progress: Progress | undefined): { done: number; total: number } | null {
  if (progress?.stage === "rip" && progress.bytes_done != null && progress.bytes_total) {
    return { done: progress.bytes_done, total: progress.bytes_total };
  }
  // After the film, progress starts again and measures only what is being copied now.
  const after = copyingAfterFilm(job);
  const copying: { size_bytes: number | null }[] = after.length > 0 ? after : job.titles;
  const total = copying.reduce((sum, t) => sum + (t.size_bytes ?? 0), 0);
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

/**
 * How many episodes stopping a TV disc now would keep: those copied and checked so far, or
 * "unknown" while one run copies them all, which says which are finished only once it ends. None
 * for a film, or a disc you named as a film while it copied: stopping those deletes the rip.
 */
function episodesKept(job: Job, progress: Progress | undefined): number | "unknown" {
  if (job.state !== "ripping" || job.kind !== "tv" || job.choice != null || job.chosen_during_rip) return 0;
  if (progress?.stage !== "rip") return 0;
  const copied = progress.titles_copied ?? 0;
  return copied === 0 && progress.copying_all ? "unknown" : copied;
}

/**
 * Stop for a TV disc with episodes copied: asked twice, like every stop, and then with the
 * choice of keeping what is copied or deleting the rip. Carrying on has focus.
 */
function StopKeeping({
  copied,
  onKeep,
  onDelete,
}: {
  copied: number | "unknown";
  onKeep: () => void;
  onDelete: () => void;
}) {
  const [armed, setArmed] = useState(false);
  useEffect(() => {
    if (!armed) return;
    const timer = setTimeout(() => setArmed(false), 8000);
    return () => clearTimeout(timer);
  }, [armed]);
  if (!armed) {
    return (
      <button type="button" className="btn btn--danger-outline" onClick={() => setArmed(true)}>
        <Icon name="stop" size={14} />
        Stop ripping
      </button>
    );
  }
  const act = (then: () => void) => () => {
    setArmed(false);
    then();
  };
  return (
    <span className="confirm">
      <button type="button" className="btn" autoFocus onClick={() => setArmed(false)}>
        Carry on
      </button>
      <button type="button" className="btn btn--primary" onClick={act(onKeep)}>
        {copied === "unknown"
          ? "Stop and keep the episodes copied so far"
          : copied === 1
            ? "Stop and keep the episode copied"
            : `Stop and keep the ${copied} episodes copied`}
      </button>
      <button type="button" className="btn btn--danger" onClick={act(onDelete)}>
        Stop and delete this rip
      </button>
    </span>
  );
}

/** How sure the app is of the film it is copying, in a sentence. */
function matchNote(job: Job): string {
  if (canNameNow(job)) {
    return job.choice ? "Named by you." : "Not sure which film this is. Say which below, or leave it for Needs review.";
  }
  if (!job.choice) return "";
  if (job.doubted) return "You said this isn't the right film. It will wait in Needs review to be named.";
  return job.discdb?.used ? "Named by TheDiscDB." : "Matched on its name and running time.";
}

/**
 * What is being copied once the film is done, for the line above its name: the one thing by
 * name, or what they are, and how far through them when they take several runs.
 */
function copyingNow(items: DiscItem[], progress: Progress | undefined): string {
  if (items.length === 1) return `Copying · ${items[0]!.name}`;
  const what = items.every((item) => item.kind === "extra")
    ? "the extras"
    : items.every((item) => item.kind === "cut")
      ? "the other cuts"
      : "what you ticked";
  const several = progress != null && progress.title_count > 1;
  return `Copying ${what}${several ? ` · ${progress.title_index} of ${progress.title_count}` : ""}`;
}

/**
 * Trouble reading the disc while it copies: a sentence or two for under its name, a few words
 * for a drive's row, and what a screen reader is told. That last only changes with the state
 * (trouble begins, the copy stops moving on, it moves again), never with the count.
 */
function readTrouble(progress: Progress | undefined): { long: string; short: string; says: string } | null {
  if (progress?.stage !== "rip") return null;
  const errors = progress.read_errors ?? 0;
  const times = errors === 1 ? "once" : `${errors} times`;
  const stuck = progress.no_progress_secs;
  if (stuck != null) {
    const mins = Math.max(1, Math.round(stuck / 60));
    const forHow = plural(mins, "minute");
    return {
      long: `No progress for ${forHow}${errors > 0 ? `, with ${plural(errors, "read error")}` : ""}. The drive may be stuck on a scratch.`,
      short: `No progress for ${forHow}`,
      says: `No progress for ${forHow}. The drive may be stuck on a scratch.`,
    };
  }
  if (errors > 0) {
    return {
      long: `The drive has had trouble reading the disc ${times}. The file may skip where that happened.`,
      short: `Trouble reading the disc ${times}`,
      says: "The drive is having trouble reading the disc.",
    };
  }
  return null;
}

/** `about 16:42`, for a copy with this many seconds to go. */
function finishTime(now: number, etaSecs: number | null | undefined): string | null {
  if (etaSecs == null || etaSecs < 90) return null;
  return `Should finish about ${timeOfDay(Math.floor(now / 1000) + etaSecs)}.`;
}

/**
 * A disc being worked on. Every step shows the same parts in the same places
 * (a line of words, four figures' worth of room, a bar, Stop), so the panel
 * holds still from Read to File and Stop never moves under the pointer.
 */
function working(job: Job | undefined, progress: Progress | undefined, now: number, stop: ReactNode): Scene {
  if (!job) {
    return { disc: "spinning", fraction: null, headline: "Working on a disc", working: true, bar: null };
  }
  const name = jobName(job);
  const base = { disc: "spinning" as const, actions: stop, working: true, poster: job };
  const phase = progress?.phase_fraction ?? null;
  const elapsed = runningFor(progress, now);
  const soFar: [string, string] = ["Time so far", elapsed != null ? clockTime(elapsed) : "0:00"];

  // Copying the whole disc before reading it ("Unlock each DVD once").
  if (job.state === "scanning" && progress?.stage === "rip" && progress.active_secs != null) {
    const read = progress.bytes_done != null ? { done: progress.bytes_done, total: progress.bytes_total } : null;
    const rate = progress.bytes_per_sec;
    return {
      ...base,
      fraction: progress.fraction,
      eyebrow: "Copying the whole disc",
      headline: name,
      says: `${name}. Copying the whole disc.`,
      detail: "Then it's read from this copy, without unlocking the disc again.",
      stats: [
        ["Copied", progress.fraction != null ? percent(progress.fraction) : "…"],
        ["Read", read ? (read.total ? sizeOf(read.done, read.total) : size(read.done)) : "…"],
        ["Speed", rate ? speed(rate) : "…"],
        ["Time left", timeLeftShort(progress.eta_secs ?? null) ?? "…"],
      ],
      bar: progress.fraction,
    };
  }
  if (job.state === "scanning") {
    const unlocking = preparing(progress) === UNLOCKING;
    return {
      ...base,
      fraction: null,
      eyebrow: "Reading the disc",
      headline: name,
      says: `${name}. Reading the disc.`,
      detail: unlocking ? UNLOCKING_NOTE : undefined,
      stats: [["Now", preparing(progress)], soFar],
      // Unlocking has no measure: MakeMKV's own bar sits full for minutes, which looks finished or stuck.
      bar: unlocking ? null : phase,
    };
  }
  if (job.state === "identifying") {
    return {
      ...base,
      fraction: null,
      eyebrow: "Identifying",
      headline: name,
      says: `${name}. Identifying.`,
      // The lookup takes seconds; on a busy network share the library check
      // after it can take longer, so the wording covers both.
      stats: [["Now", "Looking it up and checking your library"], soFar],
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
  // The film is copied, and something else from its disc is being copied after it.
  const after = copyingAfterFilm(job);
  const episodes = episodesKept(job, progress);
  const note =
    after.length > 0 && !job.doubted
      ? filmInRip(job)
        ? "The film is copied. Stopping now keeps it."
        : "The film is already filed. Stopping now keeps what is copied."
      : episodes === "unknown"
        ? "Copying every episode in one go. You can stop and keep the ones finished."
        : episodes > 0
          ? `${plural(episodes, "episode")} copied so far. You can stop now and keep ${episodes === 1 ? "it" : "them"}.`
          : matchNote(job);
  const finish = fraction != null ? finishTime(now, progress?.eta_secs) : null;
  // Before the first figure arrives MakeMKV is opening (and maybe unlocking) the disc again.
  const before = fraction == null ? `${preparing(progress)}.` : null;
  // The count is for the whole rip. While the next title is opened or unlocked it is not news,
  // and what MakeMKV is doing is.
  const trouble = before == null ? readTrouble(progress) : null;
  // Stuck: the last speed and the time left from it no longer hold.
  const stuck = progress?.no_progress_secs != null;
  const saysCopying = `${name}. ${after.length === 1 ? `Copying ${after[0]!.name}` : after.length > 0 ? copyingNow(after, undefined) : "Copying"}.`;

  return {
    ...base,
    fraction,
    eyebrow:
      after.length > 0
        ? copyingNow(after, progress)
        : many
          ? `Copying · title ${progress.title_index} of ${progress.title_count}`
          : "Copying",
    headline: name,
    // Which title of how many is left out, and how many read errors: they change as the disc copies.
    says: trouble ? `${saysCopying} ${trouble.says}` : saysCopying,
    // Trouble reading the disc matters more than the time it should finish. Beside a note, such as
    // that the episodes copied so far can be kept, it is said briefly to leave room in two lines.
    detail: trouble ? (
      <>
        <span className="stage__trouble">{note ? `${trouble.short}.` : trouble.long}</span>
        {note && ` ${note}`}
      </>
    ) : (
      [note, before ?? (job.doubted && job.kind === "movie" ? null : finish)].filter(Boolean).join(" ") || undefined
    ),
    trouble: trouble?.short,
    stats: [
      ["Copied", fraction != null ? percent(fraction) : "…"],
      ["Read", read ? sizeOf(read.done, read.total) : "…"],
      ["Speed", rate && !stuck ? speed(rate) : "…"],
      ["Time left", (!stuck && timeLeftShort(progress?.eta_secs ?? null)) || "…"],
    ],
    bar: fraction ?? (before === `${UNLOCKING}.` ? null : phase),
  };
}

/** The last disc that was in a drive, if it was today's work: shown until the next one goes in. */
function lastDisc(jobs: Job[], drive: number | undefined, several: boolean): Job | undefined {
  const mine = jobs.filter(
    (job) =>
      job.state !== "scanning" &&
      job.state !== "identifying" &&
      job.state !== "ripping" &&
      job.state !== "discarded" &&
      (!several || job.drive === drive),
  );
  const last = mine.reduce<Job | undefined>((best, job) => (!best || job.created_at > best.created_at ? job : best), undefined);
  return last && Date.now() / 1000 - last.created_at < 6 * 3600 ? last : undefined;
}

/** How the last disc went, in a line: its name, where it stands, and the one thing to do about it. */
function LastDisc({ job }: { job: Job }) {
  const { state, go, backend } = useApp();
  const anyway = useAction();
  const [asked, setAsked] = useState(false);
  const status = jobStatus(job, state.progress[job.id], state.status.filing_paused);
  return (
    <span className="lastdisc">
      <span className="lastdisc__label">Last disc</span>
      <span className="lastdisc__name" title={jobName(job)}>
        {jobName(job)}
      </span>
      <Chip tone={status.tone} icon={status.icon}>
        {status.label}
      </Chip>
      {job.state === "done" && job.target && <RevealButton path={job.target} label="Show" />}
      {/* Passed over because the film is filed already: the tray is open by now, so this is for when it goes back in. */}
      {passedOver(job) &&
        (asked ? (
          <span className="muted">Put it back in and it's ripped this time.</span>
        ) : (
          <button
            type="button"
            className="btn btn--sm"
            disabled={anyway.busy}
            title="Rip this disc even though the film is in your library, then choose which copy to keep"
            onClick={() => void anyway.run(() => backend.ripAnyway(job.id)).then((ok) => ok && setAsked(true))}
          >
            Rip it anyway
          </button>
        ))}
      {job.state === "needs_review" && (
        <button type="button" className="btn btn--sm" onClick={() => go("review", job.id)}>
          Review
        </button>
      )}
      {(job.state === "failed" || job.state === "interrupted") && (
        <button type="button" className="btn btn--sm btn--quiet" onClick={() => go("history", job.id)}>
          Why
        </button>
      )}
    </span>
  );
}

/** The filing queue as you see it: what is being copied, what waits its turn (in the order it will go), and what you paused. */
interface FilingQueue {
  copying: Job[];
  waiting: Job[];
  paused: Job[];
  /** You paused all filing. */
  allPaused: boolean;
}

/** Sorts `jobs` (newest first, as kept) into the filing queue, in the order the app files them. */
function filingQueue(jobs: Job[], status: Status, progress: Record<string, Progress>): FilingQueue {
  const moving = jobs.filter((job) => job.state === "moving");
  // Oldest first, then by place in the queue: File next and Skip move a rip.
  const inTurn = [...moving].reverse().sort((a, b) => (a.filing_order ?? 0) - (b.filing_order ?? 0));
  // An app that doesn't say which are being copied: those that have said how far they've got.
  const now = status.filing_now ?? inTurn.filter((job) => progress[job.id]?.stage === "move").map((job) => job.id);
  const copying = now.flatMap((id) => moving.find((job) => job.id === id) ?? []);
  const rest = inTurn.filter((job) => !now.includes(job.id));
  return {
    copying,
    waiting: rest.filter((job) => !job.filing_paused),
    paused: rest.filter((job) => job.filing_paused),
    allPaused: !!status.filing_paused,
  };
}

/** Rips on their way into the library. The drive is free by now, so this is the only place Check and File show. */
function FilingNow({ jobs, status, progress }: { jobs: Job[]; status: Status; progress: Record<string, Progress> }) {
  const { backend } = useApp();
  const action = useAction();
  const queue = filingQueue(jobs, status, progress);
  const { copying, waiting, paused, allPaused } = queue;
  const first = waiting[0]?.id;
  return (
    <section className="filing" aria-label="Filing into the library">
      <Icon name="folder" size={16} />
      <div className="filing__body">
        <div className="filing__head">
          <span className="muted">{filingSummary(queue)}</span>
          <button
            type="button"
            className="btn btn--sm btn--quiet"
            disabled={action.busy}
            title={
              allPaused
                ? "Carry on filing. Each copy carries on where it stopped."
                : "Hold all filing. Copies under way stop where they are, and nothing new starts until you resume."
            }
            onClick={() => void action.run(() => backend.setFilingPaused(!allPaused))}
          >
            <Icon name={allPaused ? "play" : "pause"} size={14} />
            {allPaused ? "Resume filing" : "Pause filing"}
          </button>
        </div>
        {action.error && (
          <p className="stage__error" role="alert">
            {action.error}
          </p>
        )}
        <ul className="filing__list">
          {copying.map((job) => (
            <FilingRow key={job.id} job={job} progress={progress[job.id]} as="copying" canSkip={waiting.length > 0} />
          ))}
          {waiting.map((job) => (
            <FilingRow key={job.id} job={job} progress={progress[job.id]} as="waiting" first={job.id === first} held={allPaused} />
          ))}
          {paused.map((job) => (
            <FilingRow key={job.id} job={job} progress={progress[job.id]} as="paused" />
          ))}
        </ul>
      </div>
    </section>
  );
}

/** The line above the filing rows: how many of each, or that it's all paused. */
function filingSummary({ copying, waiting, paused, allPaused }: FilingQueue): string {
  if (allPaused) return "Filing is paused. Each copy carries on where it stopped when you resume.";
  const parts = [
    copying.length > 0 ? `${plural(copying.length, "rip")} being filed` : "",
    waiting.length > 0 ? `${waiting.length} waiting` : "",
    paused.length > 0 ? `${paused.length} paused` : "",
  ].filter(Boolean);
  return sentence(parts.length > 0 ? parts.join(", ") : "Filing into the library");
}

/** What a screen reader is told about filing: which rips, and which are waiting or paused, never how far along. */
function filingSays({ copying, waiting, paused, allPaused }: FilingQueue): string {
  const list = (jobs: Job[]) => {
    const names = jobs.map(jobName);
    const last = names.pop()!;
    return names.length > 0 ? `${names.join(", ")} and ${last}` : last;
  };
  const said = [
    allPaused && copying.length + waiting.length + paused.length > 0 ? "Filing is paused." : "",
    copying.length > 0 ? `Filing ${list(copying)} in the library.` : "",
    waiting.length > 0 ? `${list(waiting)} ${waiting.length > 1 ? "are" : "is"} waiting to be filed.` : "",
    paused.length > 0 ? `${list(paused)} ${paused.length > 1 ? "are" : "is"} paused.` : "",
  ];
  return said.filter(Boolean).join(" ");
}

function FilingRow({
  job,
  progress,
  as,
  canSkip = false,
  first = false,
  held = false,
}: {
  job: Job;
  progress: Progress | undefined;
  /** Being copied now, waiting its turn, or paused by you. */
  as: "copying" | "waiting" | "paused";
  /** Another rip is waiting, so this one can let it go first. */
  canSkip?: boolean;
  /** First of those waiting: File next would change nothing. */
  first?: boolean;
  /** All filing is paused, so nothing waiting starts. */
  held?: boolean;
}) {
  const { backend } = useApp();
  const action = useAction();
  const moving = progress?.stage === "move" ? progress : undefined;
  const fraction = moving?.fraction ?? null;
  const copying = as === "copying";
  // Only a copy to another disk or a network share sends bytes; a rename on the same disk is over at once.
  const copied = moving?.bytes_done ?? null;
  const active = moving?.active_secs ?? null;
  // The recent speed; failing that, the average since the copy began.
  const rate = copying ? moving?.bytes_per_sec || (copied && active && active >= 3 ? copied / active : null) : null;
  const left = rate ? timeLeft(moving?.eta_secs ?? null) : null;
  const name = jobName(job);
  const run = (work: () => Promise<void>) => () => void action.run(work);
  const button = (label: string, title: string, work: () => Promise<void>, icon?: IconName) => (
    <button type="button" className="btn btn--sm" disabled={action.busy} title={title} onClick={run(work)}>
      {icon && <Icon name={icon} size={14} />}
      {label}
    </button>
  );
  const sofar = fraction != null && fraction > 0 ? ` · ${percent(fraction)}` : "";
  // The name gives way to a narrow window, never how far it has got.
  const where = copying
    ? fraction != null
      ? ` · ${percent(fraction)}`
      : "…"
    : as === "paused"
      ? ` · Paused${sofar}`
      : ` · ${held ? "Waiting" : "Waiting its turn"}${sofar}`;
  return (
    <li className={`filing__row filing__row--${as}`}>
      <div className="filing__text">
        <div className="filing__line">
          <span className={`filing__name${copying ? "" : " filing__name--quiet"}`}>
            <span className="filing__title">{name}</span>
            <span className="filing__where">{where}</span>
          </span>
          {rate != null && (
            <span className="muted">
              {speed(rate)}
              {left ? ` · ${left}` : ""}
            </span>
          )}
        </div>
        {(copying || fraction != null) && (
          <ProgressBar fraction={fraction} label={copying ? `Filing ${name}` : `${name}, copied so far`} />
        )}
        {action.error && (
          <p className="stage__error" role="alert">
            {action.error}
          </p>
        )}
      </div>
      <div className="filing__actions">
        {as === "waiting" &&
          !first &&
          button("File next", "Move this rip to the front of the queue. It starts once a copy under way finishes.", () =>
            backend.fileNext(job.id),
          )}
        {as === "paused"
          ? button("Resume", "Carry on filing this rip, from where its copy stopped.", () => backend.resumeFiling(job.id), "play")
          : button(
              "Pause",
              copying
                ? "Hold this rip. Its copy stops where it is and carries on from there when you resume."
                : "Hold this rip. It won't start until you resume it.",
              () => backend.pauseFiling(job.id),
              "pause",
            )}
        {copying &&
          canSkip &&
          button(
            "Skip",
            "Let the next rip go first. This copy stops where it is and carries on after the rips ahead of it.",
            () => backend.skipFiling(job.id),
          )}
        {button(
          "Stop",
          "Stop filing this rip. Anything copied so far is thrown away; the rip is kept, and can be filed later from History.",
          () => backend.stopFiling(job.id),
        )}
      </div>
    </li>
  );
}

/** A film kept for its next disc: what is held, and the two ways out. */
function WaitingForNextDisc({ job }: { job: Job }) {
  const { backend } = useApp();
  const action = useAction();
  const secs = job.titles.find((t) => t.title_id === job.main_title)?.duration_secs;
  const discs = job.discs ?? 1;
  return (
    <section className="heldfilm">
      <Poster path={job.choice?.poster_path ?? null} title={jobName(job)} size="sm" />
      <div className="heldfilm__text">
        <h2>{jobName(job)} is waiting for its next disc</h2>
        <p>
          {discs > 1 ? `${discs} discs joined so far` : "Its first disc is ripped"}
          {secs ? ` (${Math.round(secs / 60)} min)` : ""} and kept on this computer. Put the next disc in and it can be
          joined on.
        </p>
        {action.error && <p className="stage__error">{action.error}</p>}
      </div>
      <div className="heldfilm__actions">
        <button
          type="button"
          className="btn btn--sm"
          disabled={action.busy}
          onClick={() => void action.run(() => backend.retryJob(job.id))}
          title="There is no other disc: file what was ripped"
        >
          File it as it is
        </button>
        <ConfirmButton
          label="Discard"
          icon="trash"
          confirmLabel="Delete the rip"
          disabled={action.busy}
          onConfirm={() => void action.run(() => backend.discardJob(job.id))}
        />
      </div>
    </section>
  );
}

/**
 * The steps of a disc, with where it is now. With no disc the row still
 * shows, every step yet to come: it says what will happen to the next disc,
 * and the panel keeps its shape when one goes in. A finished disc still in
 * the drive has the steps its rip got through ticked: all five once it is filed.
 */
function RipSteps({
  job,
  done,
  filing = false,
}: {
  job: Job | undefined;
  done: number;
  /** The finished disc's rip is being filed now: the step after `done` is under way. */
  filing?: boolean;
}) {
  const steps = ["Read", "Identify", "Copy", "Check", "File"];
  const at = done
    ? done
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
        const state = index < at ? "done" : index === at && (!done || filing) ? "now" : "next";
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
function NameWhileRipping({
  job,
  bring = false,
  onTv,
}: {
  job: Job;
  bring?: boolean;
  /** For a disc the app read as TV: go back to asking which episodes these are. */
  onTv?: () => void;
}) {
  const { backend, state } = useApp();
  const action = useAction();
  // Under the big panel the question starts below the fold: show it once, as it appears.
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    if (bring) box.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [bring]);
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

  // A film-length title left out of the copy: whatever is picked, this copy is not filed as the film.
  const leftBehind = onTv ? (job.left_behind_secs ?? null) : null;

  const heading =
    !picked || leftBehind != null
      ? "Which film is this?"
      : waiting
        ? "The next disc of a film that's waiting"
        : "This disc's film";

  return (
    <section className="namenow" ref={box}>
      <div className="namenow__head">
        <h2>{heading}</h2>
        {!picked && leftBehind == null && (
          <p className="muted">Pick it now and RoxTheRipper carries on from there when the copy finishes.</p>
        )}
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
      {leftBehind != null && (
        <Banner tone="warn">
          The film itself isn't being copied. The disc's longest title runs {runtime(leftBehind)} and was left out, so
          this copy will wait in Needs review whatever is picked here.
        </Banner>
      )}
      {onTv && leftBehind == null && job.titles.length > 1 && (
        <p className="namenow__note">
          {plural(job.titles.length, "title")} are being copied. The longest is filed as the film, and the rest are
          deleted once it is.
        </p>
      )}
      {picked && waiting && leftBehind == null && (
        <p className="namenow__note">
          The first disc of {picked.title} is waiting. When this copy finishes, you'll be asked to join this disc onto
          it.
        </p>
      )}
      {picked && !waiting && leftBehind == null && (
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
      {onTv && (
        <div>
          <button
            type="button"
            className="link"
            disabled={action.busy}
            onClick={() => {
              // The film is taken back first, or the copy would still be filed as it.
              if (!picked) onTv();
              else void action.run(() => backend.chooseDuringRip(job.id, null, false)).then((ok) => ok && onTv());
            }}
          >
            It's a TV series, not a film
          </button>
        </div>
      )}
    </section>
  );
}

/**
 * A disc the app read as TV and couldn't place, still ripping: asks for the season and disc number,
 * with a way to say it is a film instead and pick which.
 */
function EpisodesOrFilm({ job, bring = false }: { job: Job; bring?: boolean }) {
  const [film, setFilm] = useState(job.chosen_during_rip === true && job.choice != null);
  return film ? (
    <NameWhileRipping job={job} bring={bring} onTv={() => setFilm(false)} />
  ) : (
    <BoxWhileRipping job={job} bring={bring} onFilm={() => setFilm(true)} />
  );
}

/**
 * Which episodes a placed disc will be filed as: `episodes 1–3`, or null when they don't run on
 * from one another or the app has doubts about them.
 */
function placedEpisodes(job: Job): string | null {
  const tv = job.tv;
  if (!tv || tv.doubts.length > 0 || tv.assignments.length === 0) return null;
  const spans = tv.assignments
    .map((a) => [a.episode, a.last_episode ?? a.episode] as const)
    .sort((a, b) => a[0] - b[0]);
  const runOn = spans.every(([first], i) => i === 0 || first === spans[i - 1]![1] + 1);
  if (!runOn) return null;
  const first = spans[0]![0];
  const last = spans[spans.length - 1]![1];
  return first === last ? `episode ${first}` : `episodes ${first}–${last}`;
}

/**
 * A TV disc the app placed by itself, still ripping: which series, season and episodes it will be
 * filed as, and "Not these episodes?", which keeps it in Needs review when the copy finishes (or
 * when you stop it keeping the episodes copied) instead of filing it.
 */
function PlacedWhileRipping({ job }: { job: Job }) {
  const { backend } = useApp();
  const action = useAction();
  const series = job.tv?.candidates[0]?.series ?? null;
  const season = job.tv?.season ?? null;
  const episodes = placedEpisodes(job);
  const what =
    series && season != null
      ? `${series.name}${series.year ? ` (${series.year})` : ""}, season ${season}${episodes ? `, ${episodes}` : ""}`
      : (job.note ?? jobName(job));
  const doubted = Boolean(job.doubted);
  return (
    <section className="namenow namenow--quiet" aria-label="Which episodes these are">
      <div className="namenow__head">
        <h2>{doubted ? `You said these aren't ${what}` : what}</h2>
        <p className="muted">
          {doubted
            ? "The copy carries on. When it finishes, or you stop it and keep the episodes copied, the disc waits in Needs review for you to say which episodes they are."
            : "When the copy finishes they're filed as these episodes. If that's wrong, say so and the disc waits in Needs review instead."}
        </p>
      </div>
      {action.error && <Banner tone="err">{action.error}</Banner>}
      <div className="namenow__ways">
        <button
          type="button"
          className="btn btn--sm"
          disabled={action.busy}
          title={doubted ? `File them as ${what} when the copy finishes` : undefined}
          onClick={() => void action.run(() => backend.doubtMatch(job.id, !doubted))}
        >
          {doubted ? "They are the right episodes" : "Not these episodes?"}
        </button>
      </div>
    </section>
  );
}

/** A whole number of one to three digits, or null. */
function smallNumber(text: string): number | null {
  return /^\d{1,3}$/.test(text.trim()) && Number(text) > 0 ? Number(text) : null;
}

/**
 * While a TV disc the app couldn't place rips, let the person give the season and disc number
 * printed on it, which is the one thing that places episodes all of the same length.
 */
function BoxWhileRipping({
  job,
  bring = false,
  onFilm,
}: {
  job: Job;
  bring?: boolean;
  /** Ask which film it is instead. */
  onFilm?: () => void;
}) {
  const { backend } = useApp();
  const action = useAction();
  const box = useRef<HTMLElement>(null);
  useEffect(() => {
    if (bring) box.current?.scrollIntoView({ block: "nearest", behavior: "smooth" });
  }, [bring]);

  const said = job.on_the_box ?? null;
  const guess = job.tv?.candidates[0]?.series ?? null;
  // The app's own series stands unless it is unsure of it.
  const unsure = !guess || (job.tv?.doubts ?? []).some((d) => d === "no_series" || d === "series_unclear");
  const [series, setSeries] = useState<SeriesPick | null>(guess);
  const [season, setSeason] = useState(said ? String(said.season) : "");
  const [disc, setDisc] = useState(said?.disc ? String(said.disc) : "");
  const [editing, setEditing] = useState(said == null);

  const seasonNo = smallNumber(season);
  const discNo = smallNumber(disc);
  const ready = series != null && seasonNo != null && discNo != null;
  const save = () => {
    if (!ready) return;
    void action
      .run(() => backend.sayWhatTheBoxSays(job.id, { series_id: series.id, season: seasonNo, disc: discNo }))
      .then((ok) => {
        if (ok) setEditing(false);
      });
  };

  if (said && !editing) {
    return (
      <section className="namenow" ref={box}>
        <div className="namenow__head">
          <h2>
            {series ? `${series.name}, season ${said.season}` : `Season ${said.season}`}
            {said.disc ? `, disc ${said.disc}` : ""}
          </h2>
          <p className="muted">
            When the copy finishes the episodes are filed from that if they fit. Otherwise the disc waits in Needs
            review.
          </p>
        </div>
        <div className="namenow__ways">
          <button type="button" className="btn btn--sm" onClick={() => setEditing(true)}>
            Change
          </button>
          {onFilm && (
            <button type="button" className="link" onClick={onFilm}>
              It's a film, not a TV series
            </button>
          )}
        </div>
      </section>
    );
  }

  return (
    <section className="namenow" ref={box}>
      <div className="namenow__head">
        <h2>Which season and disc is this?</h2>
        <p className="muted">
          RoxTheRipper can't tell which episodes these are. Give the season and disc number printed on the disc or
          its box, or leave it for Needs review.
        </p>
      </div>
      {action.error && <Banner tone="err">{action.error}</Banner>}
      {unsure && (
        <SeriesPicker
          picked={series}
          onPick={setSeries}
          initialQuery={job.disc_name ?? job.label}
          disabled={action.busy}
        />
      )}
      <div className="review__season">
        <label>
          Season
          <input
            className="input"
            inputMode="numeric"
            value={season}
            onChange={(e) => setSeason(e.target.value)}
            aria-label="Season"
          />
        </label>
        <label>
          Disc
          <input
            className="input"
            inputMode="numeric"
            value={disc}
            onChange={(e) => setDisc(e.target.value)}
            aria-label="Disc number"
          />
        </label>
        <button type="button" className="btn btn--sm btn--primary" disabled={!ready || action.busy} onClick={save}>
          {action.busy ? "Saving…" : "Use these"}
        </button>
      </div>
      {onFilm && (
        <div>
          <button type="button" className="link" disabled={action.busy} onClick={onFilm}>
            It's a film, not a TV series
          </button>
        </div>
      )}
    </section>
  );
}

/** True when the disc's film runs well short of the picked film's running time, when both are known. */
function isShortOf(job: Job, choice: MovieChoice): boolean {
  const secs = Math.max(0, ...job.titles.map((t) => t.duration_secs ?? 0)) || null;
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
  const { go, state } = useApp();
  const tally = todaysTally(state.jobs);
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
      {tally && <p className="recent__tally">{tally}</p>}
      {jobs.length === 0 ? (
        <p className="muted">Discs you rip appear here.</p>
      ) : compact ? (
        <ul className="recent__list">
          {jobs.map((job) => {
            const status = jobStatus(job, undefined, state.status.filing_paused);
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

/** `Today: 6 discs · 5 filed · 1 needs a look`, once a disc has been through today. */
/**
 * Today's discs in a line, and where each stands. Every disc counted is in
 * exactly one part, so the parts add up to the total.
 */
function todaysTally(jobs: Job[]): string | null {
  const today = jobs.filter((job) => dayLabel(job.created_at) === "Today" && job.state !== "discarded");
  if (today.length === 0) return null;
  const count = (...states: Job["state"][]) => today.filter((job) => states.includes(job.state)).length;
  // A disc of a film already in the library ends "done" without being ripped.
  const already = today.filter(passedOver).length;
  const parts = [
    [count("scanning", "identifying", "ripping"), "being ripped"],
    [count("done") - already, "filed"],
    [already, "already in your library"],
    [count("moving", "waiting_for_library", "filing_stopped"), "still to file"],
    [count("needs_review"), count("needs_review") === 1 ? "needs a look" : "need a look"],
    [count("awaiting_part"), "waiting for a next disc"],
    [count("cancelled"), "stopped"],
    [count("failed", "interrupted"), "failed"],
  ] as const;
  const said = parts.filter(([n]) => n > 0).map(([n, what]) => `${n} ${what}`);
  return [`Today: ${plural(today.length, "disc")}`, ...said].join(" · ");
}

function dayOrTime(unix: number): string {
  const day = dayLabel(unix);
  return day === "Today" ? timeOfDay(unix) : day;
}
