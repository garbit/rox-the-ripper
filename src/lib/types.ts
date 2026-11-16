// Shapes shared with the Rust side. Field names match the JSON that
// src-tauri sends, so they are snake_case.

export type JobState =
  | "scanning"
  | "identifying"
  | "ripping"
  | "needs_review"
  | "waiting_for_library"
  | "moving"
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
  /** TMDB could not be reached or refused the key. */
  | "lookup_failed"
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

/** One disc's trip from the drive to the library. */
export interface Job {
  id: string;
  /** Seconds since the Unix epoch. */
  created_at: number;
  finished_at: number | null;
  state: JobState;
  /** Volume label of the disc. */
  label: string;
  /** MakeMKV's name for the disc, often the real title. */
  disc_name: string | null;
  kind: JobKind | null;
  titles: RippedTitle[];
  /** The title that holds the film, among `titles`. */
  main_title: number | null;
  /** Film candidates, best first. */
  candidates: MovieCandidate[];
  choice: MovieChoice | null;
  review: ReviewReason | null;
  error: string | null;
  /** This job's own folder inside the staging folder. */
  staging_dir: string;
  /** Where the film was filed (or, for a conflict, the file in the way). */
  target: string | null;
  note: string | null;
}

export type Blocker =
  | "setup_incomplete"
  | "makemkv_missing"
  | "makemkv_expired"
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
  name: string;
  state: "empty_closed" | "empty_open" | "inserted" | "loading" | "no_drive" | "unknown";
  disc_label: string;
}

export interface Status {
  activity: Activity;
  paused: boolean;
  drive: DriveInfo | null;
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
}

export interface Notice {
  kind: "done" | "needs_review" | "failed" | "waiting_for_library";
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
  | { type: "notice"; data: Notice };

export type AudioPolicy = "preferred_plus_original" | "preferred_only" | "all";
export type SubtitlePolicy = "preferred_only" | "same_as_audio" | "all" | "none";

/**
 * The settings file. The whole object is sent back on save, so fields this
 * screen does not know about pass through untouched.
 */
export interface Settings {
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
  setup_done: boolean;
  [other: string]: unknown;
}

export type CheckId = "makemkv" | "tmdb" | "movies" | "staging" | "autoplay";

export interface Check {
  id: CheckId;
  status: "ok" | "warning" | "action";
  /** What exactly was found, e.g. `not_found`, `unmarked`, `ready`. */
  code: string;
  path: string | null;
  /** True when ripping cannot start until this is fixed. */
  required: boolean;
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

export interface Proposal {
  source: string;
  target: string | null;
  status: ProposalStatus;
  candidates: MovieCandidate[];
  note: string | null;
}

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
}

export interface UndoReport {
  restored: number;
  /** Files that could not be put back: path, then why. */
  left: [string, string][];
}
