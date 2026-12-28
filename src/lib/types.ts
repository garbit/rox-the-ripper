// Shapes shared with the Rust side. Field names match the JSON that
// src-tauri sends, so they are snake_case.

export type JobState =
  | "scanning"
  | "identifying"
  | "ripping"
  | "needs_review"
  | "waiting_for_library"
  /** A film that carries on onto another disc, kept in staging for it. */
  | "awaiting_part"
  | "moving"
  | "filing_stopped"
  | "done"
  | "failed"
  | "interrupted"
  | "cancelled"
  | "discarded";

export type JobKind = "movie" | "tv" | "unknown";

/** Why a rip is waiting for a person. */
export type ReviewReason =
  /** The label says nothing about the content (`DVD_VIDEO`). */
  | "generic_label"
  | "no_match"
  | "not_confident"
  /** Several feature-length titles; someone must pick one. */
  | "several_features"
  | "tv"
  | "unknown_kind"
  /** TMDB could not be reached. */
  | "lookup_failed"
  /** TMDB refused the key. */
  | "tmdb_refused"
  /** Named as a film whose earlier disc is waiting for its next one. */
  | "next_part"
  /** A different file is already at the destination (`target`). */
  | "conflict";

export interface MovieSummary {
  id: number;
  title: string;
  original_title: string | null;
  year: number | null;
  popularity: number;
  poster_path: string | null;
  overview: string | null;
  original_language?: string | null;
  /** From a search: the running time, for the first few films found. */
  runtime_mins?: number | null;
}

export interface MovieCandidate {
  movie: MovieSummary;
  runtime_mins: number | null;
  /** Overall score, 0 to 1. */
  score: number;
  title_score: number;
  /** Minutes between the disc's running time and the film's. */
  runtime_delta_mins: number | null;
}

/** What joining a rip onto the film already filed under its name involves. */
/** What to do with a rip of a film when another copy of it is already in the library. */
export type IfFilmFiled = "replace" | "keep_both";

/** What can be said of one copy of a film without playing it. */
export interface CopyFacts {
  /** The picture's height in pixels: 576 or 480 for a DVD, 1080 for a Blu-ray. */
  height: number | null;
  size_bytes: number | null;
  duration_secs: number | null;
}

/** A copy of a film already in the library where a rip of that film would go. */
export interface InTheWay {
  path: string;
  filed: CopyFacts;
  /** This rip: as the disc describes it until it is copied. */
  rip: CopyFacts;
}

export interface JoinOffer {
  /** How long the film in the library runs now. */
  film_secs: number | null;
  /** How long the rip runs. */
  part_secs: number | null;
  /** Whether MKVToolNix's mkvmerge, which does the joining, is installed. */
  mkvmerge: boolean;
}

/** The film a rip is filed as. */
export interface MovieChoice {
  tmdb_id: number;
  title: string;
  year: number | null;
  poster_path: string | null;
}

/** A title chosen for ripping. `file` is set while it sits in staging. */
export interface RippedTitle {
  /** MakeMKV's number for the title on the disc. */
  title_id: number;
  duration_secs: number | null;
  size_bytes: number | null;
  file: string | null;
  /** Where it belongs in the library, when that was decided before the rip. */
  target?: string | null;
}

/**
 * Where something else on a film's disc stands: there to be had, ticked by a person, being
 * copied now (after the film), copied, or tried and not copied.
 */
export type DiscItemState = "offered" | "wanted" | "copying" | "copied" | "failed";

/** Something a film's disc holds besides the film, which is copied only when asked for. */
export interface DiscItem {
  /** MakeMKV's number for the title on the disc. */
  title_id: number;
  /** Another cut of the film, or a bonus feature. */
  kind: "cut" | "extra";
  /** "Director's Cut", "Making Of", "Extra 1". */
  name: string;
  /** For an extra TheDiscDB names: "Featurette", "Trailer", "Deleted scene". */
  group?: string | null;
  duration_secs: number | null;
  size_bytes: number | null;
  state: DiscItemState;
}

/** What to do with a title whose episode is already in the library. */
export type IfFiled = "keep" | "replace";

/** An episode a rip holds that the library has already. */
export interface FiledEpisode {
  title_id: number;
  episode: number;
  path: string;
}

/** One disc's trip from the drive to the library. */
export interface Job {
  id: string;
  /** Seconds since the Unix epoch. */
  created_at: number;
  finished_at: number | null;
  /** When copying from the disc began (after reading and identifying it) and ended. */
  rip_started_at?: number | null;
  ripped_at?: number | null;
  state: JobState;
  /** Volume label of the disc. */
  label: string;
  /** MakeMKV's name for the disc, often the real title. */
  disc_name: string | null;
  kind: JobKind | null;
  titles: RippedTitle[];
  /**
   * Ripped titles left out when the rip was named, still in staging: kept until what was chosen
   * is filed, so another can be chosen after a clash, then deleted. Absent when there are none.
   */
  set_aside?: RippedTitle[];
  /** You paused filing this rip: it waits, queued, until resumed, and its copy carries on where it stopped. */
  filing_paused?: boolean;
  /** Its place in the filing queue: lowest goes first, the same goes oldest first. Absent for 0. */
  filing_order?: number;
  /** The title that holds the film, among `titles`. */
  main_title: number | null;
  /** Film candidates, best first. */
  candidates: MovieCandidate[];
  choice: MovieChoice | null;
  review: ReviewReason | null;
  error: string | null;
  /** What MakeMKV or the system said about `error`, as written, where the sentence leaves it out. */
  error_detail?: string | null;
  /** This job's own folder inside the staging folder. */
  staging_dir: string;
  /** Where the film was filed (or, for a conflict, the file in the way). */
  target: string | null;
  note: string | null;
  /** Some wanted titles could not be ripped while others could: which, in a sentence. */
  missing?: string | null;
  /** The disc could not be read properly while copying: how often and what to do, in a sentence. */
  hard_to_read?: string | null;
  /** Someone named the film while the disc was ripping; it files itself when done. */
  chosen_during_rip?: boolean;
  /** With a film chosen during the rip: another disc follows, so it waits in staging for it. */
  keep_for_next_disc?: boolean;
  /** A person said during the rip that the matched film, or the episodes a TV disc was placed as, are wrong: it goes to review instead of being filed. */
  doubted?: boolean;
  /** This disc was joined onto the end of another disc of the film, so it has no file of its own. */
  joined?: boolean;
  /** The rip it was joined onto, when that rip was waiting here; none when joined onto a filed film. */
  joined_onto?: string | null;
  /** How many discs this rip's film was joined from: 0 or 1 for one disc. */
  discs?: number;
  /** What TheDiscDB said about the disc, when it was asked. */
  discdb?: DiscDbFinding | null;
  /** MakeMKV's description of the disc, kept for adding it to TheDiscDB. */
  scan_log?: string | null;
  /** When the app first saw the drive in its present stretch of being connected (Unix seconds). */
  drive_since?: number | null;
  /** Which disc of that stretch this was: 1 for the first. */
  drive_disc?: number | null;
  /** MakeMKV's number for the drive the disc was in. */
  drive?: number | null;
  /** For TV episodes: the best guess, and what makes it uncertain. */
  tv?: TvIdentification | null;
  /** For TV episodes: the season and disc number a person read off the disc. */
  on_the_box?: OnTheBox | null;
  /** How long a film-length title left out of the rip runs, when it runs well beyond every title chosen. */
  left_behind_secs?: number | null;
  /** A film found, before it was ripped, to be in the library already as a different copy. */
  in_the_way?: InTheWay | null;
  /** What a person said to do about the copy already in the library. */
  if_filed?: IfFilmFiled | null;
  /** TheDiscDB's fingerprint of the disc, kept even with the lookup off. */
  disc_hash?: string | null;
  /**
   * What else a film's disc holds: its other cuts and bonus features, none of them copied unless
   * ticked while the film copies. A later pass is under way exactly when one is `copying`, and
   * the film is then safe.
   */
  also_on_disc?: DiscItem[];
}

/** What a person read off a TV disc or its box. */
export interface OnTheBox {
  /** The series, when the person chose one; otherwise the app's own guess stands. */
  series_id?: number | null;
  season: number;
  /** Which disc of the season it is. */
  disc?: number | null;
}

export type TvDoubt =
  | "no_series"
  | "series_unclear"
  | "season_unknown"
  | "start_unknown"
  | "past_end_of_season"
  | "runtime_mismatch"
  | "runtimes_unknown";

export interface TvIdentification {
  candidates: { series: { id: number; name: string; year: number | null }; title_score: number }[];
  season: number | null;
  assignments: { title_id: number; episode: number; last_episode: number | null; episode_name: string | null }[];
  doubts: TvDoubt[];
}

/** Why a TheDiscDB record was found but not used. */
export type DiscDbSkip =
  | { reason: "titles_differ" }
  | { reason: "nothing_described" }
  | { reason: "no_tmdb_id" }
  | { reason: "not_film_or_series" }
  | { reason: "tmdb_disagrees" }
  | { reason: "several_films" }
  | { reason: "several_seasons" }
  | { reason: "lookup_failed"; detail: string }
  | { reason: "tmdb_refused" };

export interface DiscDbFinding {
  content_hash: string;
  /** Null when TheDiscDB has no record of the disc. */
  record: { title: string; year: number | null; release: string | null; disc: string | null } | null;
  /** True when the record decided how the disc was filed. */
  used: boolean;
  skipped: DiscDbSkip | null;
}

export type Blocker =
  | "setup_incomplete"
  | "makemkv_missing"
  | "makemkv_chosen_unusable"
  | "makemkv_expired"
  | "makemkv_key_expired"
  | "makemkv_too_old"
  | "tmdb_key_missing";

/** What the drive loop is doing right now. */
export type Activity =
  | { kind: "starting" }
  | { kind: "blocked"; blocker: Blocker }
  | { kind: "paused" }
  | { kind: "no_drive" }
  | { kind: "waiting_for_disc"; tray_open: boolean }
  | { kind: "disc_loading" }
  | { kind: "working"; job_id: string }
  | { kind: "disc_finished"; job_id: string | null }
  | { kind: "trouble"; message: string };

export interface DriveInfo {
  /** MakeMKV's number for the drive. */
  index: number;
  name: string;
  state: "empty_closed" | "empty_open" | "inserted" | "loading" | "no_drive" | "unknown";
  disc_label: string;
}

export interface Status {
  /** What the busiest drive is doing, or what stops every drive. */
  activity: Activity;
  paused: boolean;
  /** The drive `activity` is about. */
  drive: DriveInfo | null;
  /** Every drive, when there is more than one. */
  drives?: DriveStatus[];
  /** MakeMKV said its key expired and has had no new one since. It may still be ripping. */
  makemkv_key_expired?: boolean;
  /**
   * A key is entered in MakeMKV's settings, given here or in MakeMKV's own window. `null` where they can't be read
   * (on Windows they are in the registry) and no key was given here.
   */
  makemkv_has_key?: boolean | null;
  /** TMDB refused the key saved when it was last asked with it. */
  tmdb_key_refused?: boolean;
  /**
   * A refused key was replaced by one saved without TMDB checking it, and TMDB hasn't been asked with the
   * new one since. The rips the old key was refused for still wait.
   */
  tmdb_key_unchecked?: boolean;
  /** You paused all filing: copies under way gave up for now, keeping what they copied, and none starts. */
  filing_paused?: boolean;
  /** The rips being copied into the library now, in the order they started. The rest moving are waiting. */
  filing_now?: string[];
}

/** What looking up again every rip TMDB couldn't be asked about came to. */
export interface LookedUpAgain {
  /** Now certain, and filed. */
  filed: number;
  /** Looked up, and still a question for you. */
  waiting: number;
  /** TMDB couldn't be reached for them this time either. */
  missed: number;
  /** Not looked up: you have to say what they are first. */
  left: number;
  /** Something other than TMDB went wrong with them (filing them, say). They still wait. */
  unfinished: number;
  /** What went wrong with the first of those. */
  first_error: string | null;
}

export interface DriveStatus {
  drive: DriveInfo;
  activity: Activity;
}

export type Stage = "scan" | "rip" | "move";

export interface Progress {
  job_id: string;
  stage: Stage;
  /** MakeMKV's own name for what it is doing. */
  task: string;
  /** 0 to 1, or null while there is nothing meaningful to measure. */
  fraction: number | null;
  /** Which title is being ripped, from 1, and out of how many. */
  title_index: number;
  title_count: number;
  eta_secs: number | null;
  /** Seconds since this stage began. */
  elapsed_secs?: number;
  /** Seconds spent writing the files, for working out a speed. */
  active_secs?: number | null;
  /** MakeMKV's progress through its current phase, 0 to 1; moves during reading too. */
  phase_fraction?: number | null;
  /** How many of MakeMKV's phases this run has been through. */
  phase_number?: number;
  /** Copying speed over the last minute or so of copying. */
  bytes_per_sec?: number | null;
  /** Bytes copied so far, and in all (unwanted titles a one-run rip copies count too). */
  bytes_done?: number | null;
  bytes_total?: number | null;
  /** How long the latest run took to start copying: MakeMKV reads the disc afresh for every run. */
  setup_secs?: number | null;
  /** How many of the rip's titles are copied and checked so far: what stopping a TV disc and keeping its episodes keeps. */
  titles_copied?: number;
  /** Every title is copied in one run, so none is counted as copied until it ends, though stopping keeps those finished. */
  copying_all?: boolean;
  /** How many times the drive has had trouble reading the disc so far in this rip. The copy goes on. */
  read_errors?: number;
  /** The copy hasn't moved on for this many seconds while saving: a fixed mark, not a clock. Null once it moves again. */
  no_progress_secs?: number | null;
  /** When the window received this (milliseconds), set by the window itself. */
  received_at?: number;
}

export interface Notice {
  kind: "done" | "needs_review" | "failed" | "waiting_for_library" | "makemkv_key_expired" | "on_hold";
  title: string;
  body: string;
  job_id: string | null;
}

export interface Snapshot {
  status: Status;
  /** Newest first. */
  jobs: Job[];
}

export type AppEvent =
  | { type: "status"; data: Status }
  | { type: "job"; data: Job }
  | { type: "progress"; data: Progress }
  | { type: "notice"; data: Notice }
  | { type: "subtitles"; data: SubtitleSearch };

/** How far working out a disc's episodes from its subtitles has got. */
export type SubtitleStep =
  | { kind: "reading"; title: number }
  | { kind: "comparing"; season: number; episode: number; checked: number; of: number }
  | { kind: "checking"; season: number; episode: number }
  | { kind: "filing"; season: number; first_episode: number; last_episode: number }
  | { kind: "failed"; message: string };

export interface SubtitleSearch {
  job_id: string;
  step: SubtitleStep;
}

export type AudioPolicy = "preferred_plus_original" | "preferred_only" | "all";
export type SubtitlePolicy = "preferred_only" | "same_as_audio" | "all" | "none";

export type MediaServer = "jellyfin" | "plex";

/** A sign-in with Plex that has been started. */
export interface PlexSignIn {
  pin_id: number;
  /** The page on plex.tv where the user approves it. */
  url: string;
}

/** One of the signed-in account's own Plex servers. */
export interface PlexChoice {
  name: string;
  /** The address it answered on, or null when it can't be reached from here. */
  url: string | null;
  token: string;
}

/**
 * The settings file. The whole object is sent back on save, so fields this
 * screen does not know about pass through untouched.
 */
export interface Settings {
  /** The media server the library is for; it decides how files are named. */
  media_server: MediaServer;
  movies_dir: string;
  shows_dir: string;
  staging_dir: string;
  tmdb_credential: string | null;
  language: string;
  makemkvcon_path: string | null;
  min_length_secs: number;
  tracks: { audio: AudioPolicy; subtitles: SubtitlePolicy };
  auto_eject: boolean;
  open_tray_when_idle: boolean;
  /** Always rip bonus features and file them beside the film; off, they are offered while it copies. */
  extras: boolean;
  /** Always rip a film's other cuts and file them as versions of it; off, they are offered while it copies. */
  other_cuts?: boolean;
  /** Copy each DVD whole first, so MakeMKV unlocks it once rather than twice. */
  unlock_once?: boolean;
  /** Look discs up on TheDiscDB by a fingerprint of their files. */
  discdb: boolean;
  /** Jellyfin server to ask to look for new files, like http://192.168.1.10:8096. */
  jellyfin_url: string | null;
  jellyfin_api_key: string | null;
  /** Plex server to ask to look for new files, set by signing in with Plex. */
  plex_url: string | null;
  plex_token: string | null;
  /** Address sent a JSON message for each notification. */
  webhook_url: string | null;
  /** The person's own OpenSubtitles API key; with it, a TV disc can be worked out from its subtitles. */
  opensubtitles_api_key?: string | null;
  /** The OpenSubtitles account files are fetched as. */
  opensubtitles_username?: string | null;
  opensubtitles_password?: string | null;
  setup_done: boolean;
  /** Look for a newer version now and then; nothing is downloaded until asked. */
  check_for_updates?: boolean;
  /** Offer release candidates as updates too. */
  prerelease_updates?: boolean;
  [other: string]: unknown;
}

/** Where updating the app has got to. */
export type UpdateStatus =
  | { state: "idle"; /** When GitHub was last asked, in seconds since 1970. */ checked_at: number | null }
  | { state: "checking" }
  | { state: "available"; version: string; notes_url: string; can_install: boolean }
  | { state: "downloading"; version: string; downloaded: number; total: number | null }
  /** Downloaded, waiting for a disc being ripped or filed (`disc`), a folder being organised (`organising`), or both. */
  | { state: "waiting"; version: string; disc: boolean; organising: boolean }
  | { state: "installing"; version: string }
  | { state: "failed"; message: string; version: string | null; notes_url: string | null };

/** What is left of today's OpenSubtitles downloads, as the service last said. */
export interface SubtitleAllowance {
  remaining: number;
  /** When the count starts again, in seconds since 1970. */
  resets_at: number | null;
}

export type CheckId = "makemkv" | "tmdb" | "movies" | "shows" | "staging" | "autoplay";

export interface Check {
  id: CheckId;
  status: "ok" | "warning" | "action";
  /** What exactly was found, e.g. `not_found`, `not_connected`, `unmarked`, `ready`. */
  code: string;
  path: string | null;
  /** True when ripping cannot start until this is fixed. */
  required: boolean;
  /** For the staging folder: the room on its disk, when that could be measured. */
  room?: Room;
}

/**
 * The room in the staging folder, and roughly how many discs' films fit in it. A rip is refused
 * when its film needs more than is free, so with no room for a DVD the next DVD likely is.
 */
export interface Room {
  free_bytes: number;
  dvds: number;
  blurays: number;
}

/**
 * What to offer for TV shows beside the films folder: a folder (made only once
 * confirmed when `exists` is false), or, when the films folder is a whole drive
 * or share such as /Volumes/Movies, a prompt to choose the TV folder.
 */
export type ShowsSuggestion =
  | {
      kind: "folder";
      path: string;
      /** False when it would be made once confirmed. */
      exists: boolean;
    }
  | { kind: "choose" };

/** Whether each library folder can be read, after reconnecting. */
export interface LibrariesReached {
  movies: boolean;
  shows: boolean;
}

export interface Preflight {
  checks: Check[];
  /** True when every required check passes. */
  ready: boolean;
}

export type ProposalStatus =
  | "ready"
  | "needs_choice"
  | "unmatched"
  | "conflict"
  | "skipped"
  | "organised"
  | "unreadable";

export interface SeriesSummary {
  id: number;
  name: string;
  year: number | null;
  poster_path: string | null;
}

/** The series, season and episode a file was matched to. */
export interface TvMatch {
  series: SeriesSummary | null;
  season: number | null;
  episode: number | null;
  last_episode: number | null;
  doubts: string[];
}

export interface Proposal {
  source: string;
  target: string | null;
  status: ProposalStatus;
  candidates: MovieCandidate[];
  tv?: TvMatch | null;
  note: string | null;
  /** What the file itself says. */
  size_bytes?: number | null;
  duration_secs?: number | null;
  embedded_title?: string | null;
}

/** A person's own answer for one file of a folder preview. */
export type Correction =
  | { kind: "film"; choice: MovieChoice }
  | { kind: "episode"; series_id: number; season: number; episode: number; last_episode?: number | null }
  /** A file name for the file, without its extension; its folder stays. */
  | { kind: "rename"; name: string }
  | { kind: "leave" };

export interface OrganisePlan {
  root: string;
  /** The libraries the targets are under. */
  movies_root: string;
  shows_root: string;
  proposals: Proposal[];
}

/** What happened to one file when a folder preview was carried out. */
export interface AppliedFile {
  source: string;
  target: string;
  result: { result: "moved" } | { result: "already_in_library" } | { result: "failed"; reason: string };
}

export interface ApplyReport {
  /** The undo record, if anything was moved. */
  journal: string | null;
  files: AppliedFile[];
  /** The preview's other rows, as they now stand: still there to be answered and filed. */
  remaining: Proposal[];
}

/** How far reading a folder, or filing from it, has got. `done` counts finished items. */
export type OrganiseStep =
  | { stage: "reading" | "looking_up"; done: number; total: number; name: string }
  | { stage: "moving"; done: number; total: number; name: string; bytes_done: number; bytes_total: number };

/** A move of files in or out of the library that isn't a rip: Organise, undoing it, or changing a film or show. */
export type LibraryMove = "organise" | "undo" | "refile";

/** The most recent organise that can still be undone. */
export interface LastOrganise {
  /** How many files it moved. */
  files: number;
  created_unix: number;
  /** The folder they came from. */
  root: string;
}

export interface UndoReport {
  restored: number;
  /** Files that could not be put back: path, then why. */
  left: [string, string][];
}

/** One step of installing MakeMKV, as it happens. */
export type InstallStep =
  | { step: "finding_release" }
  | { step: "downloading"; done: number; total: number | null }
  | { step: "checking" }
  | { step: "installing" }
  | { step: "done"; path: string; version: string };

/** Title, year and TMDB id read from a library folder's name. */
export interface NameParts {
  title: string;
  year: number | null;
  tmdb_id: number | null;
}

export interface VideoFile {
  path: string;
  size_bytes: number;
  duration_secs: number | null;
  added_unix: number;
  /** The picture's height in pixels: 480 or 576 from a DVD, 1080 from a Blu-ray. */
  height?: number | null;
}

export interface FilmEntry extends NameParts {
  folder: string;
  files: VideoFile[];
  extras: number;
}

export interface EpisodeEntry {
  episode: number;
  last_episode: number;
  file: VideoFile;
  /** Other files holding the same episode (a second version, or a copy elsewhere). */
  copies?: VideoFile[];
}

export interface SeasonEntry {
  number: number;
  episodes: EpisodeEntry[];
  /** Episode numbers missing between the first and last held. */
  gaps: number[];
}

export interface ShowEntry extends NameParts {
  /** The main folder: the one carrying the TMDB id, if any does. */
  folder: string;
  /** Every folder the show was found in, main one first. */
  folders: string[];
  seasons: SeasonEntry[];
  /** Videos in its folders not named as an episode (no S01E02 or 1x02). */
  unrecognised: number;
  /** The tallest picture among those videos, when any says. */
  unrecognised_height?: number | null;
}

/** What TMDB says about a film or series. Keyed `movie:<id>` or `tv:<id>`. */
export interface Details {
  title: string;
  year: number | null;
  poster_path: string | null;
  overview: string | null;
  runtime_mins: number | null;
  /** Series: [season, episode count]. */
  season_sizes: [number, number][];
  /** Seconds since the Unix epoch these were fetched; 0 when not known. A show's are fetched again after 30 days. */
  fetched_unix?: number;
  /** Series: the last episode shown so far, as [season, episode]. */
  last_aired?: [number, number] | null;
}

/** What one numbered season of a show in the library is missing. Specials are never counted. */
export interface SeasonGaps {
  number: number;
  /** Whether any of its episodes are in the library. */
  held: boolean;
  /** How many of its episodes have aired, when TMDB's details say. */
  aired: number | null;
  /**
   * Episodes of a held season not in the library: with TMDB's details, every
   * one up to the last aired; without, those between the first and last held.
   */
  missing: number[];
}

/** The TMDB details after looking some up, with how many are still to look up and what each show is missing. */
export interface DetailsView {
  details: Record<string, Details>;
  missing: number;
  gaps: Record<string, SeasonGaps[]>;
}

export interface CatalogueView {
  films: FilmEntry[];
  shows: ShowEntry[];
  /** Library folders that could not be read. */
  unavailable: string[];
  details: Record<string, Details>;
  /** How many items still have no details, or have a show's that are due to be fetched again. */
  missing: number;
  /** What each show is missing, by its main folder. */
  gaps: Record<string, SeasonGaps[]>;
  /** True when this is the library as last read, not as it is now. */
  behind?: boolean;
}

/** What moving a film or show to a different name did. */
export interface RefileReport {
  new_folder: string;
  moved: { from: string; to: string }[];
  /** Files left where they were, with the reason. */
  left: [string, string][];
  /** The files went into a folder that already held the film's other files, not one made for them. */
  into_existing: boolean;
}
