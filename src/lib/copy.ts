// Words for things the Rust side reports as codes.

import { plural, size } from "./format";
import type { Blocker, DiscItem, Job, ReviewReason, Room, TvDoubt } from "./types";

/** `text` ending in one full stop: the app's errors come as sentences, some others don't. */
export function sentence(text: string): string {
  const trimmed = text.trim();
  return /[.!?]$/.test(trimmed) ? trimmed : `${trimmed}.`;
}

export const MAKEMKV_DOWNLOAD = "https://www.makemkv.com/download/";
export const TMDB_KEY_PAGE = "https://www.themoviedb.org/settings/api";
export const TMDB_SIGNUP = "https://www.themoviedb.org/signup";
export const TMDB_LOGIN = "https://www.themoviedb.org/login";
export const MAKEMKV_BETA_KEY = "https://forum.makemkv.com/forum/viewtopic.php?t=1053";
export const MAKEMKV_BUY = "https://www.makemkv.com/buy/";

/** Said wherever MakeMKV's key is shown once MakeMKV has said it expired. */
export const MAKEMKV_KEY_EXPIRED = "MakeMKV's key has expired";
/** While MakeMKV carries on without its key. */
export const MAKEMKV_KEY_EXPIRED_STILL_RIPPING =
  "Discs it reads without a key are still ripped; any it refuses will wait in the drive until you add a new one.";

/** Said wherever the key is shown once TMDB has refused it. */
export const TMDB_REFUSED = "TMDB refused your key";
export const TMDB_REFUSED_DETAIL =
  "Discs are still ripped, but nothing can be looked up, so each one waits in review. Copy the API Read Access Token from TMDB's API page again and enter it here: once TMDB accepts it, every rip that waited is looked up again by itself.";

/** Said once a refused key is replaced by one saved without TMDB checking it. */
export const TMDB_UNCHECKED = "Your new key hasn't been checked yet";
export const TMDB_UNCHECKED_DETAIL =
  "TMDB couldn't be reached to check it, so the rips your old key was refused for still wait in review. Once this computer is online, check the key again, or look the rips up again in Needs review.";

/** Said wherever a library folder's drive or network share isn't connected. */
export function libraryAway(folders: number): string {
  return `Can't read ${folders === 1 ? "this folder" : "these folders"} of your library. Is the drive or network share connected?`;
}

/** Said when Reconnect found a library folder still out of reach. */
export const RECONNECT_FAILED =
  "Couldn't reconnect. Check the drive is plugged in or the NAS is switched on; a share RoxTheRipper hasn't used before has to be connected in Finder first (Go, then Connect to Server).";

/** One line for lists. */
export function reviewHeadline(reason: ReviewReason | null): string {
  switch (reason) {
    case "generic_label":
      return "The disc doesn't say what it is";
    case "no_match":
      return "No film found under this name";
    case "not_confident":
      return "Not sure which film this is";
    case "several_features":
      return "More than one version on the disc";
    case "tv":
      return "TV episodes it couldn't place";
    case "unknown_kind":
      return "Can't tell a film from episodes";
    case "lookup_failed":
      return "Couldn't reach TMDB";
    case "tmdb_refused":
      return "TMDB refused your key";
    case "conflict":
      return "A different file is already there";
    case "next_part":
      return "Next disc of a film that's waiting";
    default:
      return "Needs a look";
  }
}

/** A sentence or two for the review screen. */
export function reviewExplanation(job: Job): string {
  const count = job.titles.length;
  // Said wrong while it copied: that, and not the app's doubt, is why it's here.
  if (job.doubted && job.review === "tv") {
    return "You said while it copied that these aren't the episodes RoxTheRipper took them for, so nothing was filed. Check its guess below against the box, put right what's wrong, and file them.";
  }
  if (job.doubted && job.review === "not_confident") {
    return "You said while it copied that this isn't the film RoxTheRipper took it for, so nothing was filed. Pick the right one.";
  }
  switch (job.review) {
    case "generic_label":
      return `The disc is labelled “${job.label}”, which says nothing about what's on it, so there was nothing to look up. Search for the film below.`;
    case "no_match":
      return "TMDB had nothing under the disc's name. Search for the film by its real title below.";
    case "not_confident":
      return "TMDB had films with a similar name, but none matched closely enough on name and running time to file without asking. Pick the right one.";
    case "several_features":
      return `This disc has ${count} feature-length titles. Usually they're two cuts of the film, or widescreen and fullscreen copies. All were ripped. Choose the one to keep; the other${count > 2 ? "s are" : " is"} kept until the one you choose is filed, then deleted. If they're episodes of a series, switch to “TV episodes”.`;
    case "tv":
      return `This is a TV disc (${plural(count, "title")} of similar length), but RoxTheRipper couldn't be sure of the series, the season or which episodes these are, so nothing was filed. Check its best guess below, put right what's wrong, and file them. If it's really a film, switch to “A film”.`;
    case "unknown_kind":
      return `RoxTheRipper couldn't tell whether this disc is a film or a set of episodes, so it ripped ${count === 1 ? "the title" : `the ${count} longest titles`}. Say which it is below, then name it.`;
    case "lookup_failed":
      return "The disc was ripped, but TMDB couldn't be reached to look it up. Once this computer is online, look it up again, or search for the film below.";
    case "tmdb_refused":
      return "The disc was ripped, but TMDB refused your key, so it couldn't be looked up. Enter a new key in Settings: once TMDB accepts it, every rip like this is looked up again by itself.";
    case "next_part":
      return "This disc was named as a film whose earlier disc is waiting here for its next one, so it wasn't filed as a film of its own. Join it on below. If it's really something else, pick the film it is.";
    case "conflict":
      return job.kind === "movie"
        ? `The library already has a file under this film's name, and it isn't the same as this rip. Nothing was replaced. If this is a better copy of the same film, put it in the other's place or keep both below. If it's the next disc of a film that came on several, join it on.${canUseAnotherTitle(job) ? " If you chose the wrong title on the disc, use a different one below." : ""} Otherwise change the film, or discard this rip.`
        : job.kind === "tv"
          ? "Your library already has a different file for at least one of these episodes, so the episodes below weren't filed. Nothing was replaced. Check the episode numbers below, then keep the library's copies and file only the new episodes, or put this rip's copies in their place. Or discard this rip."
          : "The library already has a file under this name, and it isn't the same as this rip. Nothing was replaced. Change what it is, or discard this rip.";
    default:
      return "This rip needs you to say what it is.";
  }
}

/** The copy of MakeMKV chosen in Settings has gone or won't run: said the same everywhere. */
export const MAKEMKV_CHOSEN_UNUSABLE = "The MakeMKV you chose can't be used";
export const MAKEMKV_CHOSEN_UNUSABLE_WHY = "It may have been moved, deleted or broken by an update.";
export const MAKEMKV_CHOSEN_UNUSABLE_DETAIL = `${MAKEMKV_CHOSEN_UNUSABLE_WHY} Find it for me looks for MakeMKV in the usual places, or choose a copy yourself with Locate… in Settings.`;

/** The room in staging, in a sentence, and whether the next rip may be refused for lack of it. */
export function stagingRoom(room: Room): { text: string; short: boolean } {
  const free = `${size(room.free_bytes)} free`;
  if (room.dvds === 0) {
    return {
      text: `Only ${free}: the next disc will probably be refused for lack of room. Make some room, or choose a staging folder on a bigger disk.`,
      short: true,
    };
  }
  if (room.blurays === 0) {
    return {
      text: `${free}: room for about ${plural(room.dvds, "DVD")}, but probably not a Blu-ray.`,
      short: true,
    };
  }
  return {
    text: `${free}: room for about ${plural(room.dvds, "DVD")} or ${plural(room.blurays, "Blu-ray")}.`,
    short: false,
  };
}

export interface BlockerCopy {
  headline: string;
  detail: string;
}

export function blockerCopy(blocker: Blocker): BlockerCopy {
  switch (blocker) {
    case "setup_incomplete":
      return {
        headline: "Finish setup to start ripping",
        detail: "Three things need doing once: MakeMKV, a TMDB key, and folders for your films and TV shows.",
      };
    case "makemkv_missing":
      return {
        headline: "MakeMKV isn't installed",
        detail: "RoxTheRipper reads discs with your own copy of MakeMKV, and can't find one.",
      };
    case "makemkv_chosen_unusable":
      return {
        headline: MAKEMKV_CHOSEN_UNUSABLE,
        detail: MAKEMKV_CHOSEN_UNUSABLE_DETAIL,
      };
    case "makemkv_expired":
      return {
        headline: "MakeMKV's trial has run out",
        detail:
          "Now its evaluation period is over, MakeMKV won't read this disc without a key: the free beta key from MakeMKV's forum, or one you've bought. A disc left in the drive is ripped as soon as the key is in.",
      };
    case "makemkv_key_expired":
      return {
        headline: MAKEMKV_KEY_EXPIRED,
        detail:
          "MakeMKV's free beta key lasts a month or two, and this one has run out. A disc left in the drive is ripped as soon as MakeMKV has the current key.",
      };
    case "makemkv_too_old":
      return {
        headline: "MakeMKV needs updating",
        detail: "This copy of MakeMKV is too old to run. Install the current version, then check again.",
      };
    case "tmdb_key_missing":
      return {
        headline: "A TMDB key is needed",
        detail: "RoxTheRipper looks films up on TMDB to name them. Add your free key in setup.",
      };
  }
}

/** Why a TV disc could not be placed, one doubt at a time. */
/**
 * A film rip held by a clash in the library that can be filed from another of its disc's titles:
 * one set aside when it was named. Not a film joined from several discs, whose file is the join.
 */
export function canUseAnotherTitle(job: Job): boolean {
  return (
    job.review === "conflict" &&
    job.kind === "movie" &&
    (job.discs ?? 0) <= 1 &&
    (job.set_aside ?? []).some((t) => t.file != null)
  );
}

export function tvDoubtCopy(doubt: TvDoubt): string {
  switch (doubt) {
    case "no_series":
      return "No series on TMDB matched the disc's name.";
    case "series_unclear":
      return "More than one series could be it.";
    case "season_unknown":
      return "The disc doesn't say which season, and the episodes' lengths fit more than one.";
    case "start_unknown":
      return "It isn't the first disc of the season, and the earlier episodes aren't in the library yet.";
    case "past_end_of_season":
      return "There are more titles than episodes left in the season.";
    case "runtime_mismatch":
      return "Some titles' lengths don't match the episodes they'd be.";
    case "runtimes_unknown":
      return "TMDB lists no running times for these episodes, so the match couldn't be checked.";
  }
}

/** Words of a cut's name that are written small in the middle of a sentence; any other keeps its capital. */
const CUT_WORDS = new Set(
  (
    "cut version edition release director's directors theatrical extended unrated uncut final special " +
    "longer shorter original international ultimate alternate alternative restored remastered"
  ).split(" "),
);

/** One other cut as it reads in a sentence: "a director's cut", "an extended edition", "another version". */
function aCut(name: string): string {
  const words = name
    .trim()
    .split(/\s+/)
    .map((word) => (CUT_WORDS.has(word.toLowerCase().replace("’", "'")) ? word.toLowerCase() : word));
  // Only a name that is already a thing ("Director's Cut") is said as it stands: "an Unrated" is not English.
  if (!/^(cut|version|edition|release)$/.test(words[words.length - 1] ?? "")) return "another cut";
  // "The Final Cut" has its article already.
  if (words[0]?.toLowerCase() === "the") return ["the", ...words.slice(1)].join(" ");
  if (words[0]?.toLowerCase() === "other") return ["another", ...words.slice(1)].join(" ");
  const first = words[0] ?? "";
  const an = /^[aeiou]/i.test(first) && !/^(uni|use|usu|eu|one)/i.test(first);
  return `${an ? "an" : "a"} ${words.join(" ")}`;
}

/**
 * The episodes of a rip already in the library, for a TV rip whose other
 * episodes wait below: "Episode 1 is already filed, so it isn't below."
 */
export function filedAlreadyCopy(episodes: number[]): string | null {
  const sorted = [...new Set(episodes)].sort((a, b) => a - b);
  if (sorted.length === 0) return null;
  if (sorted.length === 1) return `Episode ${sorted[0]} is already filed, so it isn't below.`;
  const first = sorted[0]!;
  const last = sorted[sorted.length - 1]!;
  const named =
    last - first + 1 === sorted.length
      ? `${first}–${last}`
      : `${sorted.slice(0, -1).join(", ")} and ${last}`;
  return `Episodes ${named} are already filed, so they aren't below.`;
}

/** What else a film's disc holds, for a sentence: "a director's cut and 3 bonus features". */
export function alsoOnDiscWords(items: DiscItem[]): string {
  const cuts = items.filter((item) => item.kind === "cut");
  const extras = items.length - cuts.length;
  const parts = [
    cuts.length === 1 ? aCut(cuts[0]!.name) : cuts.length > 1 ? `${cuts.length} other cuts` : null,
    extras > 0 ? plural(extras, "bonus feature") : null,
  ];
  return parts.filter(Boolean).join(" and ");
}
