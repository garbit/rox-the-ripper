import type { Job, MovieChoice } from "./types";

/** `2 h 12 min`, `43 min`, `under a minute`. */
export function runtime(secs: number | null | undefined): string {
  if (secs == null) return "length unknown";
  const mins = Math.round(secs / 60);
  if (mins < 1) return "under a minute";
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  if (h === 0) return `${m} min`;
  return m === 0 ? `${h} h` : `${h} h ${m} min`;
}

/**
 * How long a disc took to rip, from going in to the copy being done, split
 * into reading it and copying it: `Ripped in 31 min · reading 4 min, copying
 * 27 min`. Null for a disc whose copy never finished or was ripped before
 * these times were kept.
 */
export function ripTime(job: Pick<Job, "created_at" | "rip_started_at" | "ripped_at">): string | null {
  const { created_at: start, rip_started_at: copying, ripped_at: end } = job;
  if (copying == null || end == null || end < copying || copying < start) return null;
  return `Ripped in ${runtime(end - start)} · reading ${runtime(copying - start)}, copying ${runtime(end - copying)}`;
}

/**
 * A drive's name as people know it. MakeMKV gives the kind of drive, maker,
 * model, firmware and serial number (`DVD+R-DL ASUS SDRW-08U9M-U A114
 * KZ12345678`); this keeps maker and model (`ASUS SDRW-08U9M-U`), and calls
 * LG's drives by that name rather than their maker code `HL-DT-ST`.
 */
export function driveLabel(name: string, index: number): string {
  const words = name.trim().split(/\s+/).filter(Boolean);
  if (words.length > 2 && /^(BD|DVD|CD)[-+A-Z0-9]*$/.test(words[0] ?? "")) words.shift();
  // Firmware looks like `1.05` or `A114`; a serial number, when there is
  // one, follows it. Without firmware before it, the last word is the model.
  const firmware = (word: string | undefined) => word != null && /^[A-Z]?\d+(\.\d+)?[A-Z]?$/.test(word);
  if (words.length > 3 && firmware(words[words.length - 2])) words.splice(-2);
  else if (words.length > 2 && firmware(words[words.length - 1])) words.pop();
  if (words[0] === "HL-DT-ST") words[0] = "LG";
  return words.length > 0 ? words.join(" ") : `Drive ${index + 1}`;
}

/** `6.5 GB`, `740 MB`. */
export function size(bytes: number | null | undefined): string {
  if (bytes == null) return "";
  const gb = bytes / 1024 ** 3;
  if (gb >= 1) return `${gb.toFixed(gb >= 10 ? 0 : 1)} GB`;
  return `${Math.max(1, Math.round(bytes / 1024 ** 2))} MB`;
}

/** Time left, deliberately vague: an estimate should not look exact. */
export function timeLeft(secs: number | null): string | null {
  if (secs == null) return null;
  if (secs < 50) return "less than a minute left";
  const mins = Math.round(secs / 60);
  if (mins < 60) return `about ${mins} min left`;
  const h = Math.floor(mins / 60);
  const m = Math.round((mins % 60) / 5) * 5;
  return m === 0 ? `about ${h} h left` : `about ${h} h ${m} min left`;
}

/** `4:07` or `1:02:31`, for a clock that counts. */
export function clockTime(secs: number): string {
  const s = Math.max(0, Math.floor(secs));
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(s % 60)}` : `${m}:${pad(s % 60)}`;
}

/** `3.9 MB/s`. */
export function speed(bytesPerSec: number): string {
  return `${(bytesPerSec / 1024 ** 2).toFixed(1)} MB/s`;
}

export function percent(fraction: number): string {
  return `${Math.min(100, Math.max(0, Math.floor(fraction * 100)))}%`;
}

const clock = new Intl.DateTimeFormat(undefined, { hour: "numeric", minute: "2-digit" });
const dayName = new Intl.DateTimeFormat(undefined, {
  weekday: "long",
  day: "numeric",
  month: "long",
});
const dayNameWithYear = new Intl.DateTimeFormat(undefined, {
  day: "numeric",
  month: "long",
  year: "numeric",
});

function startOfDay(date: Date): number {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

export function timeOfDay(unixSecs: number): string {
  return clock.format(new Date(unixSecs * 1000));
}

/** `14:05`, or `14:05 tomorrow`, for a moment that is still to come. */
export function timeAhead(unixSecs: number, now = new Date()): string {
  const tomorrow = startOfDay(new Date(unixSecs * 1000)) > startOfDay(now);
  return tomorrow ? `${timeOfDay(unixSecs)} tomorrow` : timeOfDay(unixSecs);
}

/** `Today`, `Yesterday`, `Saturday 14 November`, `3 March 2025`. */
export function dayLabel(unixSecs: number, now = new Date()): string {
  const date = new Date(unixSecs * 1000);
  const days = Math.round((startOfDay(now) - startOfDay(date)) / 86_400_000);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return date.getFullYear() === now.getFullYear()
    ? dayName.format(date)
    : dayNameWithYear.format(date);
}

export function filmName(choice: MovieChoice): string {
  return choice.year ? `${choice.title} (${choice.year})` : choice.title;
}

/** What to call a job: the chosen film, else the disc's name, else its label. */
export function jobName(job: Job): string {
  if (job.choice) return filmName(job.choice);
  return job.disc_name?.trim() || job.label.trim() || "Unnamed disc";
}

/** Last part of a path, on either kind of separator. */
export function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** `path` without `root` in front, when it is inside it. */
export function relativeTo(path: string, root: string): string {
  const trimmed = root.replace(/[\\/]+$/, "");
  if (path.startsWith(trimmed) && /^[\\/]/.test(path.slice(trimmed.length))) {
    return path.slice(trimmed.length + 1);
  }
  return path;
}

/** Swap the home folder for `~` so paths are shorter to read. */
export function tidyPath(path: string): string {
  return path.replace(/^\/Users\/[^/]+/, "~").replace(/^\/home\/[^/]+/, "~");
}

const TMDB_IMAGES = "https://image.tmdb.org/t/p/";

export function posterUrl(path: string | null | undefined, width: 154 | 342 = 342): string | null {
  if (!path) return null;
  // Already a whole address: the stand-in's own pictures.
  if (/^(data:|https?:)/.test(path)) return path;
  return `${TMDB_IMAGES}w${width}${path}`;
}

export function plural(n: number, one: string, many = `${one}s`): string {
  return `${n} ${n === 1 ? one : many}`;
}

/**
 * "0.8 of 4.4 GB": a size out of a total, both in the total's unit so the
 * figure stays short ("845 MB of 4.4 GB" would not fit a progress tile).
 */
export function sizeOf(done: number, total: number): string {
  const gb = (bytes: number) => bytes / 1024 ** 3;
  if (gb(total) < 1) return `${Math.round(done / 1024 ** 2)} of ${size(total)}`;
  const d = gb(done);
  return `${d.toFixed(d >= 10 ? 0 : 1)} of ${size(total)}`;
}

/** Time left for a tile already labelled "Time left": "26 min", "1 h 5 min". */
export function timeLeftShort(secs: number | null): string | null {
  return timeLeft(secs)?.replace(/^about /, "").replace(/ left$/, "").replace("less than a minute", "under 1 min") ?? null;
}
