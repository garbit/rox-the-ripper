// The one door between the window and the Rust side.
//
// Inside the app this talks to src-tauri. Opened in a plain browser during
// development (`pnpm dev`), it is replaced by a scripted stand-in so screens
// can be worked on without a drive. The website's demo (`pnpm demo`) is that
// stand-in, built as a page.

import type {
  FiledEpisode,
  IfFiled,
  IfFilmFiled,
  InTheWay,
  JoinOffer,
  LookedUpAgain,
  OnTheBox,
  AppEvent,
  ApplyReport,
  CatalogueView,
  Correction,
  DetailsView,
  InstallStep,
  MovieChoice,
  MovieSummary,
  LastOrganise,
  LibraryMove,
  OrganisePlan,
  OrganiseStep,
  PlexChoice,
  Proposal,
  PlexSignIn,
  Preflight,
  LibrariesReached,
  RefileReport,
  SeriesSummary,
  Settings,
  ShowsSuggestion,
  Snapshot,
  UndoReport,
  SubtitleAllowance,
  UpdateStatus,
} from "./types";

/** The legal notice, and whether it has been accepted as worded now. */
export interface LegalStatus {
  accepted: boolean;
  /** When this notice was accepted, in seconds since 1970. */
  accepted_at: number | null;
  /** The version installed when it was accepted; an update that keeps the wording does not ask again. */
  accepted_version: string | null;
  /** A notice was accepted before, but its wording has changed since. */
  notice_changed: boolean;
  version: string;
  notice: string;
}

/** Which episode, or run of episodes, one ripped title is. */
export interface EpisodeAnswer {
  title_id: number;
  episode: number;
  last_episode: number | null;
}

/** One ripped title as numbered in Needs review, with its length, to check against the season's listing. */
export interface NumberedTitle extends EpisodeAnswer {
  /** Null when the rip's length isn't known: it is then named but not checked. */
  duration_secs: number | null;
}

/** What a season's listing on TMDB says of one numbered title. */
export interface ListedFit {
  title_id: number;
  /** The listed names of the episodes it holds, in order, where known. */
  names: string[];
  /** Their listed running times added up, when every one is known. */
  listed_mins: number | null;
  /** Whether the title's length fits that; null when it couldn't be checked. */
  fits: boolean | null;
  /** Some of its episodes aren't in the season's listing. */
  past_end: boolean;
}

export interface Backend {
  legalStatus(): Promise<LegalStatus>;
  /** The file of open-source licences this build came with; none in a development build. */
  licencesFile(): Promise<string | null>;
  /** Record acceptance of the notice; the engine starts then. */
  acceptLegal(): Promise<void>;
  /** The user declined the notice: close the app. */
  declineLegal(): Promise<void>;

  /** Current state now, and every change from here on. */
  subscribe(onEvent: (event: AppEvent) => void): Promise<Snapshot>;

  getSettings(): Promise<Settings>;
  /** Change only the fields in `patch`; the rest stay as the app has them. */
  saveSettings(patch: Partial<Settings>): Promise<Settings>;
  preflight(): Promise<Preflight>;
  /** Rejects with a readable message if TMDB refuses the key. */
  testTmdb(credential: string): Promise<void>;
  /** Check a Jellyfin address and API key; resolves to the server's name. */
  testJellyfin(url: string, apiKey: string): Promise<string>;
  /** Check a Plex server's address and token; resolves to the server's name. */
  testPlex(url: string, token: string): Promise<string>;
  /** Start signing in with Plex; the page it gives is then opened in the browser. */
  plexSignIn(): Promise<PlexSignIn>;
  /** Null until the user has approved the sign-in; then the account's servers. */
  plexSignInResult(pinId: number): Promise<PlexChoice[] | null>;
  /** Send a sample notification to a webhook address. */
  testWebhook(url: string): Promise<void>;
  /**
   * Mark a folder as the films library, creating it first if asked. Rejects a
   * folder on a disk or share that isn't connected. Leaves the shows folder alone.
   */
  useMoviesFolder(path: string, create: boolean): Promise<Settings>;
  /**
   * Use the MakeMKV at `path` (MakeMKV.app, or makemkvcon itself), or with `null` whichever copy is
   * found in the usual places. Refused, changing nothing, when that isn't a MakeMKV that runs.
   */
  useMakemkv(path: string | null): Promise<Settings>;
  /** A TV shows folder to offer beside the films folder `path`; nothing is made. */
  suggestShowsFolder(path: string): Promise<ShowsSuggestion | null>;
  /** Mark a folder as the shows library, creating it first if asked. */
  useShowsFolder(path: string, create: boolean): Promise<Settings>;
  /** macOS: stop the system opening a player when a DVD goes in. */
  disableAutoplay(): Promise<void>;
  /** macOS: download MakeMKV, check it, install it. Resolves to where it went. */
  installMakemkv(onStep: (step: InstallStep) => void): Promise<string>;
  /** Give MakeMKV a registration key. Rejects with MakeMKV's own words. */
  registerMakemkv(key: string): Promise<void>;

  setPaused(paused: boolean): Promise<void>;
  /**
   * Stop the rip of one job, or every rip. While the film is copying, the rip is deleted. Once it
   * is copied and other things from its disc are being copied after it, only that stops: the film
   * is kept and filed.
   */
  cancelRip(jobId?: string): Promise<void>;
  /**
   * Stop the rip of a TV disc and keep the episodes already copied: they are filed, or wait in
   * review, as usual, and the rest are noted as missing. Not for a film.
   */
  stopAndKeep(jobId: string): Promise<void>;
  /** Open a drive's tray, by MakeMKV's number; by default the one the status is about. */
  openTray(drive?: number): Promise<void>;
  /** Rip a drive's disc again (by MakeMKV's number), or every drive's. */
  ripAgain(drive?: number): Promise<void>;
  checkAgain(): Promise<void>;

  /** File one ripped title as a film. The job's other ripped titles are deleted. */
  resolveReview(jobId: string, titleId: number, choice: MovieChoice): Promise<void>;
  /**
   * File ripped titles as episodes of one season of a series. Titles given no
   * episode are deleted. An episode already in the library stops it, unless
   * `ifFiled` says to keep the library's file (this rip of it is deleted) or
   * to replace it.
   */
  resolveReviewTv(
    jobId: string,
    seriesId: number,
    season: number,
    episodes: EpisodeAnswer[],
    ifFiled?: IfFiled,
  ): Promise<void>;
  /** Which of these episodes the library has already. Changes nothing. */
  episodesAlreadyFiled(seriesId: number, season: number, episodes: EpisodeAnswer[]): Promise<FiledEpisode[]>;
  /** Name a rip as a film but keep it in staging, for the next disc to be joined on. */
  holdForNextDisc(jobId: string, titleId: number, choice: MovieChoice): Promise<void>;
  /** Whether MKVToolNix, which joins discs, is installed. */
  canJoin(): Promise<boolean>;
  /** Join a rip in review onto a film waiting for its next disc; `fileNow` files the result. */
  joinHeld(jobId: string, titleId: number, heldId: string, fileNow: boolean): Promise<void>;
  /** Look a disc in review up again; resolves true if it could now be filed. */
  identifyAgain(jobId: string): Promise<boolean>;
  /** Look up again every rip TMDB couldn't be asked about, filing each that is now certain. */
  identifyAllAgain(): Promise<LookedUpAgain>;
  /**
   * Give the season and disc number read off a TV disc. For a disc still ripping it is used when
   * the copy ends; for one in review it is used now, and resolves true if the disc could be filed.
   */
  sayWhatTheBoxSays(jobId: string, said: OnTheBox): Promise<boolean>;
  /**
   * Work out a TV disc's episodes from what is said in them and file it. Only when asked: it takes a while
   * and uses the day's few OpenSubtitles downloads. `season` is tried first. Each step arrives as a
   * `subtitles` event; resolves with where the disc was placed.
   */
  placeBySubtitles(
    jobId: string,
    seriesId: number | null,
    season: number | null,
  ): Promise<[season: number, firstEpisode: number, lastEpisode: number]>;
  /** What is left of today's subtitle downloads; null when the service hasn't been asked since its count restarted. */
  subtitleAllowance(): Promise<SubtitleAllowance | null>;
  /** Sign in to OpenSubtitles with the saved account to check it; resolves with what is left today. */
  checkSubtitleAccount(): Promise<SubtitleAllowance | null>;
  /** Name the film of a disc that is still ripping; `null` takes it back. */
  chooseDuringRip(jobId: string, choice: MovieChoice | null, keepForNextDisc: boolean): Promise<void>;
  /** While a matched film, or a TV disc placed by itself, rips: say the match is wrong, so the rip waits in review instead of being filed. */
  doubtMatch(jobId: string, doubted: boolean): Promise<void>;
  /** What joining a rip onto the film in its way involves; null when that isn't on offer. */
  joinOffer(jobId: string): Promise<JoinOffer | null>;
  /**
   * The copy of a film already in the library that this rip of the same film is held
   * behind, and the rip, to choose between. Null for any other job.
   */
  inTheWay(jobId: string): Promise<InTheWay | null>;
  /**
   * Put this rip in the place of the library's copy of its film, or keep both. While the
   * disc is still copying the answer waits for it to finish (null takes it back); a rip
   * in review is filed at once.
   */
  setIfFiled(jobId: string, how: IfFilmFiled | null): Promise<void>;
  /**
   * While a film copies: say which of the other things on its disc (`Job.also_on_disc`) to copy
   * after it, before the disc comes out. `titleIds` is the whole set wanted, so leaving one out
   * unticks it; items already copying, copied or failed stay as they are. Rejects once the film's
   * copy is over and nothing more can be added.
   */
  alsoCopy(jobId: string, titleIds: number[]): Promise<void>;
  /** Rip a disc that was passed over because its film is already filed: now, or when it is next put in. */
  ripAnyway(jobId: string): Promise<void>;
  /** Join a rip in review onto the end of the film already filed under its name. */
  joinPart(jobId: string): Promise<void>;
  discardJob(jobId: string): Promise<void>;
  retryJob(jobId: string): Promise<void>;
  /** Stop a job's move into the library; `retryJob` starts it again. */
  stopFiling(jobId: string): Promise<void>;
  /** Hold one rip's filing; its copy keeps what it copied, to carry on from. */
  pauseFiling(jobId: string): Promise<void>;
  resumeFiling(jobId: string): Promise<void>;
  /** Let the next waiting rip go first: one being copied carries on later, one waiting goes to the back. */
  skipFiling(jobId: string): Promise<void>;
  /** Put a waiting rip at the front of the filing queue. */
  fileNext(jobId: string): Promise<void>;
  /** Hold all filing, or let it carry on. */
  setFilingPaused(paused: boolean): Promise<void>;
  /** Connect the libraries' network shares again; true when a missing library is back. */
  /** Connect the libraries' shares again; says for each folder whether it can be read now. */
  reconnectLibraries(): Promise<LibrariesReached>;
  searchMovies(query: string): Promise<MovieSummary[]>;
  searchSeries(query: string): Promise<SeriesSummary[]>;
  /** A season's listing laid over a disc's titles as numbered: names and whether each length fits. */
  seasonEpisodes(seriesId: number, season: number, titles: NumberedTitle[]): Promise<ListedFit[]>;
  /**
   * File a film folder already in the library as a different film. With `file`, a film loose at the
   * top of the films folder (`folder` is then the films folder), it moves into a folder of its own.
   */
  refileFilm(folder: string, choice: MovieChoice, file?: string): Promise<RefileReport>;
  /** File a show's folders as a different series (or the same, to add episode names). */
  refileShow(folders: string[], seriesId: number): Promise<RefileReport>;
  /** Where a film would be filed, as a full path. */
  movieTarget(choice: MovieChoice): Promise<string>;

  /**
   * Read-only look at how a folder of earlier rips would be filed. Resolves
   * to `null` when `organiseCancel` stopped it.
   */
  organisePreview(dir: string, onStep: (step: OrganiseStep) => void): Promise<OrganisePlan | null>;
  /** Stop the folder being read for a preview. */
  organiseCancel(): Promise<void>;
  /**
   * Move every ready file of the preview last shown into the library. The
   * rows not moved stay as the preview.
   */
  organiseApply(onStep: (step: OrganiseStep) => void): Promise<ApplyReport>;
  /** What `organiseUndo` would undo; `null` when there is nothing. */
  organiseLast(): Promise<LastOrganise | null>;
  /** Give one file of the preview a person's own answer; resolves to its row as it now stands. */
  organiseCorrect(source: string, correction: Correction): Promise<Proposal>;
  /** Put the last organise's files back. `null` when there is nothing to undo. */
  organiseUndo(): Promise<UndoReport | null>;
  /** The library move going on now, whichever window started it; `null` when there is none. */
  organiseUnderWay(): Promise<LibraryMove | null>;

  /** Everything in the library folders, with cached TMDB details. */
  libraryCatalogue(): Promise<CatalogueView>;
  /** The library as last read, without reading its folders; null if never read. */
  libraryRemembered(): Promise<CatalogueView | null>;
  /** Look up a batch of missing details. Resolves to all details, how many are still missing, and each show's gaps. */
  libraryFillDetails(): Promise<DetailsView>;
  /** Look up one title's details again now (key `movie:<id>` or `tv:<id>`). Resolves as libraryFillDetails does. */
  libraryRefreshDetails(key: string): Promise<DetailsView>;

  pickFolder(title: string, startAt?: string): Promise<string | null>;
  pickFile(title: string): Promise<string | null>;
  reveal(path: string): Promise<void>;
  openUrl(url: string): Promise<void>;
  notify(title: string, body: string): Promise<void>;
  appVersion(): Promise<string>;
  /** Where updating has got to now; `onChange` hears every change after. */
  subscribeUpdates(onChange: (status: UpdateStatus) => void): Promise<UpdateStatus>;
  /** Look for a newer version now. The answer arrives through `subscribeUpdates`. */
  checkForUpdates(): Promise<void>;
  /** Download the update found and install it once no disc is being ripped. */
  installUpdate(): Promise<void>;
  /** Stop waiting for a rip to finish before updating. */
  cancelUpdate(): Promise<void>;
}

export const inTauri = "__TAURI_INTERNALS__" in window;

/** True in the website's demo (`pnpm demo`), which runs on the scripted stand-in. */
export const demo = import.meta.env.MODE === "demo";

/** True on a Mac, where MakeMKV can be installed for the user. */
export const onMac = /Mac/.test(navigator.platform || navigator.userAgent);

async function tauriBackend(): Promise<Backend> {
  const [{ invoke, Channel }, dialog, opener, notification] = await Promise.all([
    import("@tauri-apps/api/core"),
    import("@tauri-apps/plugin-dialog"),
    import("@tauri-apps/plugin-opener"),
    import("@tauri-apps/plugin-notification"),
  ]);

  // Ask once; a refusal just means no banners.
  let mayNotify: Promise<boolean> | null = null;
  const notifyAllowed = () =>
    (mayNotify ??= (async () => {
      if (await notification.isPermissionGranted()) return true;
      return (await notification.requestPermission()) === "granted";
    })().catch(() => false));

  return {
    legalStatus: () => invoke("legal_status"),
    licencesFile: () => invoke("licences_file"),
    acceptLegal: () => invoke("accept_legal"),
    declineLegal: () => invoke("decline_legal"),
    subscribe(onEvent) {
      const channel = new Channel<AppEvent>();
      channel.onmessage = onEvent;
      return invoke<Snapshot>("subscribe", { channel });
    },
    getSettings: () => invoke("get_settings"),
    saveSettings: (patch) => invoke("patch_settings", { patch }),
    preflight: () => invoke("preflight"),
    testTmdb: (credential) => invoke("test_tmdb", { credential }),
    testJellyfin: (url, apiKey) => invoke("test_jellyfin", { url, apiKey }),
    testPlex: (url, token) => invoke("test_plex", { url, token }),
    plexSignIn: () => invoke("plex_sign_in"),
    plexSignInResult: (pinId) => invoke("plex_sign_in_result", { pinId }),
    testWebhook: (url) => invoke("test_webhook", { url }),
    useMoviesFolder: (path, create) => invoke("use_movies_folder", { path, create }),
    useMakemkv: (path) => invoke("use_makemkv", { path }),
    useShowsFolder: (path, create) => invoke("use_shows_folder", { path, create }),
    suggestShowsFolder: (path) => invoke("suggest_shows_folder", { path }),
    disableAutoplay: () => invoke("disable_autoplay"),
    installMakemkv(onStep) {
      const channel = new Channel<InstallStep>();
      channel.onmessage = onStep;
      return invoke<string>("install_makemkv", { channel });
    },
    registerMakemkv: (key) => invoke("register_makemkv", { key }),
    setPaused: (paused) => invoke("set_paused", { paused }),
    cancelRip: (jobId) => invoke("cancel_rip", { jobId: jobId ?? null }),
    stopAndKeep: (jobId) => invoke("stop_and_keep", { jobId }),
    openTray: (drive) => invoke("open_tray", { drive: drive ?? null }),
    ripAgain: (drive) => invoke("rip_again", { drive: drive ?? null }),
    checkAgain: () => invoke("check_again"),
    identifyAgain: (jobId) => invoke("identify_again", { jobId }),
    identifyAllAgain: () => invoke("identify_all_again"),
    sayWhatTheBoxSays: (jobId, said) => invoke("say_what_the_box_says", { jobId, said }),
    placeBySubtitles: (jobId, seriesId, season) => invoke("place_by_subtitles", { jobId, seriesId, season }),
    subtitleAllowance: () => invoke("subtitle_allowance"),
    checkSubtitleAccount: () => invoke("check_subtitle_account"),
    resolveReview: (jobId, titleId, choice) =>
      invoke("resolve_review", { jobId, titleId, choice }),
    resolveReviewTv: (jobId, seriesId, season, episodes, ifFiled) =>
      invoke("resolve_review_tv", { jobId, seriesId, season, episodes, ifFiled: ifFiled ?? null }),
    episodesAlreadyFiled: (seriesId, season, episodes) =>
      invoke("episodes_already_filed", { seriesId, season, episodes }),
    chooseDuringRip: (jobId, choice, keepForNextDisc) =>
      invoke("choose_during_rip", { jobId, choice, keepForNextDisc }),
    holdForNextDisc: (jobId, titleId, choice) =>
      invoke("hold_for_next_disc", { jobId, titleId, choice }),
    canJoin: () => invoke("can_join"),
    joinHeld: (jobId, titleId, heldId, fileNow) =>
      invoke("join_held", { jobId, titleId, heldId, fileNow }),
    joinOffer: (jobId) => invoke("join_offer", { jobId }),
    inTheWay: (jobId) => invoke("in_the_way", { jobId }),
    setIfFiled: (jobId, how) => invoke("set_if_filed", { jobId, how }),
    alsoCopy: (jobId, titleIds) => invoke("also_copy", { jobId, titleIds }),
    ripAnyway: (jobId) => invoke("rip_anyway", { jobId }),
    joinPart: (jobId) => invoke("join_part", { jobId }),
    discardJob: (jobId) => invoke("discard_job", { jobId }),
    doubtMatch: (jobId, doubted) => invoke("doubt_match", { jobId, doubted }),
    retryJob: (jobId) => invoke("retry_job", { jobId }),
    stopFiling: (jobId) => invoke("stop_filing", { jobId }),
    pauseFiling: (jobId) => invoke("pause_filing", { jobId }),
    resumeFiling: (jobId) => invoke("resume_filing", { jobId }),
    skipFiling: (jobId) => invoke("skip_filing", { jobId }),
    fileNext: (jobId) => invoke("file_next", { jobId }),
    setFilingPaused: (paused) => invoke("set_filing_paused", { paused }),
    reconnectLibraries: () => invoke("reconnect_libraries"),
    searchMovies: (query) => invoke("search_movies", { query }),
    searchSeries: (query) => invoke("search_series", { query }),
    seasonEpisodes: (seriesId, season, titles) => invoke("season_episodes", { seriesId, season, titles }),
    refileFilm: (folder, choice, file) => invoke("refile_film", { folder, choice, file: file ?? null }),
    refileShow: (folders, seriesId) => invoke("refile_show", { folders, seriesId }),
    movieTarget: (choice) => invoke("movie_target", { choice }),
    organisePreview(dir, onStep) {
      const channel = new Channel<OrganiseStep>();
      channel.onmessage = onStep;
      return invoke<OrganisePlan | null>("organise_preview", { dir, channel });
    },
    organiseCancel: () => invoke("organise_cancel"),
    organiseApply(onStep) {
      const channel = new Channel<OrganiseStep>();
      channel.onmessage = onStep;
      return invoke<ApplyReport>("organise_apply", { channel });
    },
    organiseLast: () => invoke("organise_last"),
    organiseCorrect: (source, correction) => invoke("organise_correct", { source, correction }),
    organiseUndo: () => invoke("organise_undo"),
    organiseUnderWay: () => invoke("organise_under_way"),
    libraryCatalogue: () => invoke("library_catalogue"),
    libraryRemembered: () => invoke("library_remembered"),
    libraryFillDetails: () => invoke("library_fill_details"),
    libraryRefreshDetails: (key) => invoke("library_refresh_details", { key }),
    async pickFolder(title, startAt) {
      const picked = await dialog.open({
        title,
        directory: true,
        multiple: false,
        canCreateDirectories: true,
        defaultPath: startAt,
      });
      return typeof picked === "string" ? picked : null;
    },
    async pickFile(title) {
      const picked = await dialog.open({ title, directory: false, multiple: false });
      return typeof picked === "string" ? picked : null;
    },
    reveal: (path) => invoke("reveal", { path }),
    async openUrl(url) {
      try {
        await opener.openUrl(url);
      } catch (error) {
        // Callers fire and forget, so say so where it can be seen.
        void invoke("report_window_error", { message: `could not open ${url}: ${errorText(error)}` });
        throw error;
      }
    },
    async notify(title, body) {
      if (await notifyAllowed()) notification.sendNotification({ title, body });
    },
    // Not the bundle's version, which leaves out a release candidate's suffix.
    appVersion: () => invoke("app_version"),
    subscribeUpdates(onChange) {
      const channel = new Channel<UpdateStatus>();
      channel.onmessage = onChange;
      return invoke<UpdateStatus>("subscribe_updates", { channel });
    },
    checkForUpdates: () => invoke("check_for_updates"),
    installUpdate: () => invoke("install_update"),
    cancelUpdate: () => invoke("cancel_update"),
  };
}

/**
 * Close the window, which quits the app. It asks first, as the Quit menu
 * does, if a disc is being ripped or files are being moved. Works even when
 * the app couldn't start, so the start-up screen can always offer it.
 */
export async function closeWindow(): Promise<void> {
  if (!inTauri) {
    console.info("closed the window; the app would quit");
    return;
  }
  const { getCurrentWindow } = await import("@tauri-apps/api/window");
  await getCurrentWindow().close();
}

/** Send an error in this window to the app's log: the window has nowhere to show it. */
export function reportWindowError(message: string): void {
  if (!inTauri) return;
  void import("@tauri-apps/api/core").then(({ invoke }) =>
    invoke("report_window_error", { message }).catch(() => undefined),
  );
}

export async function loadBackend(): Promise<Backend> {
  if (inTauri) return tauriBackend();
  if (import.meta.env.DEV || demo) {
    const { mockBackend } = await import("./mock");
    return mockBackend();
  }
  throw new Error("RoxTheRipper has to be opened as an app, not in a browser.");
}

/** Text of whatever a failed command threw. */
export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}
