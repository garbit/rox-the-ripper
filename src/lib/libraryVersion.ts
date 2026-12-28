import type { Job, Settings, Status } from "./types";

// Bumped whenever this window moves files in or out of the library folders
// by a route that leaves no trace in the jobs list (Organise and its undo).
let moves = 0;

/** Note that files went into or out of the library folders. */
export function libraryMoved(): void {
  moves += 1;
}

/**
 * A fingerprint of everything that changes what the library folders hold:
 * where they are, every rip that has finished filing, and organise runs.
 * When it differs from the one a catalogue was read at, read it again.
 */
export function libraryVersion(state: { jobs: Job[]; settings: Settings }): string {
  const filed = state.jobs.filter((job) => job.state === "done");
  const latest = Math.max(0, ...filed.map((job) => job.finished_at ?? 0));
  return [state.settings.movies_dir, state.settings.shows_dir, filed.length, latest, moves].join("|");
}

/**
 * Whether a rip is being copied into the library at this moment. Rips queued
 * for filing but paused, or waiting their turn, copy nothing, so the library
 * can be read meanwhile (the app reads it fresh then too).
 */
export function copyingIn(state: { jobs: Job[]; status: Status }): boolean {
  const now = state.status.filing_now;
  if (now) return now.length > 0;
  return !state.status.filing_paused && state.jobs.some((job) => job.state === "moving" && !job.filing_paused);
}
