import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { StartFailed, Starting } from "../components/Starting";
import { errorText, loadBackend, type Backend } from "./backend";
import { libraryMoved } from "./libraryVersion";
import type {
  ApplyReport,
  AppEvent,
  Job,
  LibraryMove,
  OrganiseStep,
  Preflight,
  Progress,
  Settings,
  Status,
  SubtitleStep,
  UndoReport,
  UpdateStatus,
} from "./types";

export type View = "rip" | "review" | "history" | "organise" | "library" | "setup" | "settings" | "about";

interface State {
  status: Status;
  /** Newest first. */
  jobs: Job[];
  /** Latest progress per job id. */
  progress: Record<string, Progress>;
  /** Where working out a disc's episodes from its subtitles has got to, per job id. */
  subtitles: Record<string, SubtitleStep>;
  settings: Settings;
  preflight: Preflight | null;
}

type Action =
  | { type: "event"; event: AppEvent }
  | { type: "settings"; settings: Settings }
  | { type: "preflight"; preflight: Preflight };

const BUSY: ReadonlySet<Job["state"]> = new Set(["scanning", "identifying", "ripping", "moving"]);

function withJob(jobs: Job[], job: Job): Job[] {
  const rest = jobs.filter((j) => j.id !== job.id);
  rest.push(job);
  return rest.sort((a, b) => b.created_at - a.created_at || (a.id < b.id ? 1 : -1));
}

function reduce(state: State, action: Action): State {
  switch (action.type) {
    case "settings":
      return { ...state, settings: action.settings };
    case "preflight":
      return { ...state, preflight: action.preflight };
    case "event": {
      const { event } = action;
      switch (event.type) {
        case "status":
          return { ...state, status: event.data };
        case "job": {
          const job = event.data;
          let progress = state.progress;
          // A step has ended, so its progress no longer describes anything.
          const stale = progress[job.id];
          const wrongStage = stale && (job.state === "moving") !== (stale.stage === "move");
          if (stale && (!BUSY.has(job.state) || wrongStage)) {
            progress = { ...progress };
            delete progress[job.id];
          }
          let subtitles = state.subtitles;
          // Filed or gone: the search for its episodes is over.
          if (subtitles[job.id] && job.state !== "needs_review") {
            subtitles = { ...subtitles };
            delete subtitles[job.id];
          }
          return { ...state, jobs: withJob(state.jobs, job), progress, subtitles };
        }
        case "subtitles":
          return { ...state, subtitles: { ...state.subtitles, [event.data.job_id]: event.data.step } };
        case "progress":
          return {
            ...state,
            progress: { ...state.progress, [event.data.job_id]: { ...event.data, received_at: Date.now() } },
          };
        case "notice":
          return state;
      }
    }
  }
}

interface App {
  state: State;
  backend: Backend;
  view: View;
  /** The job a screen was opened for, if it was opened for one. */
  focusJob: string | null;
  go(view: View, jobId?: string): void;
  /** Save a change to the settings. Rejects with a readable message. */
  saveSettings(patch: Partial<Settings>): Promise<void>;
  /** Make `path` the films folder, creating it first if asked. */
  useMoviesFolder(path: string, create: boolean): Promise<void>;
  useShowsFolder(path: string, create: boolean): Promise<void>;
  /** Use the MakeMKV at `path`, or with `null` the one found in the usual places. */
  useMakemkv(path: string | null): Promise<void>;
  refreshPreflight(): Promise<void>;
  /** Where updating the app has got to. */
  update: UpdateStatus;
  /** A library move going on now (Organise, undoing it, changing a film or show), on whichever screen. */
  moving: LibraryRun | null;
  /**
   * Move the ready files of the Organise preview into the library. Run here,
   * not on the Organise screen, so leaving the screen doesn't lose it.
   */
  organiseApply(count: number): Promise<ApplyReport>;
  /** Put the last organise's files back, run here for the same reason. */
  organiseUndo(): Promise<UndoReport | null>;
  /** Change a film or show in the Library, shown in the sidebar while it runs, for the same reason. */
  refile<T>(job: () => Promise<T>): Promise<T>;
}

/**
 * A library move going on. The backend's Organise flag says whether one is;
 * this window only knows how far it has got when it started it itself.
 */
export interface LibraryRun {
  kind: LibraryMove;
  /** How many files it is moving, when this window started it. */
  count: number | null;
  step: OrganiseStep | null;
}

const AppContext = createContext<App | null>(null);

export function useApp(): App {
  const app = useContext(AppContext);
  if (!app) throw new Error("useApp must be used inside AppProvider");
  return app;
}

type Boot =
  | { phase: "loading" }
  | { phase: "failed"; message: string }
  | { phase: "ready"; backend: Backend; initial: State };

/** Events arrive outside React. They wait here until the reducer is mounted. */
interface Inbox {
  waiting: AppEvent[];
  deliver: ((event: AppEvent) => void) | null;
}

export function AppProvider({ children }: { children: ReactNode }) {
  const [boot, setBoot] = useState<Boot>({ phase: "loading" });
  // Bumped by Try again, to start once more.
  const [attempt, setAttempt] = useState(0);
  const inbox = useRef<Inbox>({ waiting: [], deliver: null }).current;

  useEffect(() => {
    let live = true;
    setBoot({ phase: "loading" });
    // Events from an attempt that failed part-way describe nothing now.
    inbox.waiting.length = 0;
    (async () => {
      const backend = await loadBackend();
      const snapshot = await backend.subscribe((event) => {
        if (!live) return;
        if (event.type === "notice") {
          void backend.notify(event.data.title, event.data.body);
        }
        if (inbox.deliver) inbox.deliver(event);
        else inbox.waiting.push(event);
      });
      const [settings, preflight] = await Promise.all([
        backend.getSettings(),
        backend.preflight(),
      ]);
      if (!live) return;
      setBoot({
        phase: "ready",
        backend,
        initial: { ...snapshot, progress: {}, subtitles: {}, settings, preflight },
      });
    })().catch((error) => {
      if (live) setBoot({ phase: "failed", message: errorText(error) });
    });
    return () => {
      live = false;
    };
  }, [inbox, attempt]);

  if (boot.phase === "loading") return <Starting />;
  if (boot.phase === "failed") {
    return <StartFailed message={boot.message} onRetry={() => setAttempt((n) => n + 1)} />;
  }
  return (
    <Ready backend={boot.backend} initial={boot.initial} inbox={inbox}>
      {children}
    </Ready>
  );
}

function Ready({
  backend,
  initial,
  inbox,
  children,
}: {
  backend: Backend;
  initial: State;
  inbox: Inbox;
  children: ReactNode;
}) {
  const [state, dispatch] = useReducer(reduce, initial);
  const [view, setView] = useState<View>(() => firstView(initial.settings.setup_done));
  const [focusJob, setFocusJob] = useState<string | null>(null);
  const go = useCallback((next: View, jobId?: string) => {
    setView(next);
    setFocusJob(jobId ?? null);
  }, []);

  useEffect(() => {
    inbox.deliver = (event) => dispatch({ type: "event", event });
    for (const event of inbox.waiting.splice(0)) inbox.deliver(event);
    return () => {
      inbox.deliver = null;
    };
  }, [inbox]);

  const refreshPreflight = useCallback(async () => {
    dispatch({ type: "preflight", preflight: await backend.preflight() });
  }, [backend]);

  // Only the changed fields go to the app, which merges them into its own
  // current settings: a copy held here may be out of date.
  const saveSettings = useCallback(
    async (patch: Partial<Settings>) => {
      const saved = await backend.saveSettings(patch);
      dispatch({ type: "settings", settings: saved });
      await refreshPreflight();
    },
    [backend, refreshPreflight],
  );

  const useMakemkv = useCallback(
    async (path: string | null) => {
      const saved = await backend.useMakemkv(path);
      dispatch({ type: "settings", settings: saved });
      await refreshPreflight();
    },
    [backend, refreshPreflight],
  );

  const useMoviesFolder = useCallback(
    async (path: string, create: boolean) => {
      const saved = await backend.useMoviesFolder(path, create);
      dispatch({ type: "settings", settings: saved });
      await refreshPreflight();
    },
    [backend, refreshPreflight],
  );

  const useShowsFolder = useCallback(
    async (path: string, create: boolean) => {
      const saved = await backend.useShowsFolder(path, create);
      dispatch({ type: "settings", settings: saved });
      await refreshPreflight();
    },
    [backend, refreshPreflight],
  );

  const [update, setUpdate] = useState<UpdateStatus>({ state: "idle", checked_at: null });
  useEffect(() => {
    let live = true;
    // A change can arrive before the answer does, and is newer than it.
    let heard = false;
    backend
      .subscribeUpdates((status) => {
        heard = true;
        if (live) setUpdate(status);
      })
      .then(
        (now) => live && !heard && setUpdate(now),
        () => undefined,
      );
    return () => {
      live = false;
    };
  }, [backend]);

  // Coming back from installing MakeMKV or plugging a drive in: look again.
  useEffect(() => {
    const onFocus = () => {
      void refreshPreflight();
      void backend.getSettings().then((s) => dispatch({ type: "settings", settings: s }));
    };
    window.addEventListener("focus", onFocus);
    return () => window.removeEventListener("focus", onFocus);
  }, [backend, refreshPreflight]);

  const [moving, setMoving] = useState<LibraryRun | null>(null);
  // Started here: the run's own promise says when it ends, so it isn't asked.
  const startedHere = useRef(false);
  const organiseApply = useCallback(
    async (count: number) => {
      startedHere.current = true;
      setMoving({ kind: "organise", count, step: null });
      try {
        return await backend.organiseApply((step) => setMoving({ kind: "organise", count, step }));
      } finally {
        startedHere.current = false;
        // Before the strip goes, so the screens that read the library see it changed.
        libraryMoved();
        setMoving(null);
      }
    },
    [backend],
  );
  const organiseUndo = useCallback(async () => {
    startedHere.current = true;
    setMoving({ kind: "undo", count: null, step: null });
    try {
      return await backend.organiseUndo();
    } finally {
      startedHere.current = false;
      libraryMoved();
      setMoving(null);
    }
  }, [backend]);
  const movingNow = useRef(moving);
  movingNow.current = moving;
  const refile = useCallback(async <T,>(job: () => Promise<T>) => {
    // Another move under way keeps its strip: the backend turns this one down.
    if (movingNow.current) return job();
    startedHere.current = true;
    setMoving({ kind: "refile", count: null, step: null });
    try {
      return await job();
    } finally {
      // Not counted as a library move: the Library reads itself again after it.
      startedHere.current = false;
      setMoving(null);
    }
  }, []);

  // A move this window didn't start (it was reloaded part-way through one)
  // is found from the backend, and watched until it ends.
  useEffect(() => {
    let live = true;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let seen = false;
    const look = () => {
      backend.organiseUnderWay().then(
        (kind) => {
          if (!live || startedHere.current) return;
          if (kind) {
            seen = true;
            setMoving((now) => (now?.kind === kind ? now : { kind, count: null, step: null }));
            timer = setTimeout(look, 2000);
          } else if (seen) {
            libraryMoved();
            setMoving(null);
          }
        },
        () => undefined,
      );
    };
    look();
    return () => {
      live = false;
      if (timer) clearTimeout(timer);
    };
  }, [backend]);

  const app = useMemo<App>(
    () => ({
      state,
      backend,
      view,
      focusJob,
      go,
      saveSettings,
      useMoviesFolder,
      useMakemkv,
      useShowsFolder,
      refreshPreflight,
      update,
      moving,
      organiseApply,
      organiseUndo,
      refile,
    }),
    [
      state,
      backend,
      view,
      focusJob,
      go,
      saveSettings,
      useMoviesFolder,
      useShowsFolder,
      useMakemkv,
      refreshPreflight,
      update,
      moving,
      organiseApply,
      organiseUndo,
      refile,
    ],
  );
  return <AppContext.Provider value={app}>{children}</AppContext.Provider>;
}

const VIEWS: readonly View[] = ["rip", "review", "history", "organise", "library", "setup", "settings", "about"];

/**
 * The screen the window opens on. In development `?view=history` opens on
 * that screen instead, for previews; a built app ignores it.
 */
function firstView(setupDone: boolean): View {
  if (import.meta.env.DEV) {
    const asked = new URLSearchParams(window.location.search).get("view");
    const known = VIEWS.find((view) => view === asked);
    if (known) return known;
  }
  return setupDone ? "rip" : "setup";
}

/** Jobs waiting for a person, oldest first: the order they were ripped in. */
export function reviewQueue(jobs: Job[]): Job[] {
  return jobs.filter((job) => job.state === "needs_review").reverse();
}
