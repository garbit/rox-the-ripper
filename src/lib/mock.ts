// A scripted stand-in for the Rust side. It is used when the frontend is opened
// in a plain browser during development (`pnpm dev`), and it is the whole of
// the demo on the website (`pnpm demo`). It is never part of a built app:
// `loadBackend` imports it only in those two cases.
//
// Pick a starting point with `?scene=`:
//   waiting (default), ripping, scanning, unlocking (a scan stuck on a slow
//   disc's keys), identifying, finished, paused,
//   nodrive, expired, keyexpired (MakeMKV's key ran out and it refused a disc),
//   keylapsed (the key ran out but MakeMKV carries on), trouble, setup, empty,
//   joined (a film's two discs joined into one file), legal (the notice not
//   yet accepted), legalchanged (the notice's wording changed since it was
//   accepted with an older version), naming (a disc it couldn't name,
//   asking which film it is while it copies), episodes (TV episodes it
//   couldn't place, asking for the season and disc number while they copy),
//   extras (a film read as TV by two featurettes, with the film left out),
//   drives (three drives, one ripping), parts (the second disc of a film
//   waiting in review to be joined on; `&mkvtoolnix=no` for it not installed),
//   bluray (a Blu-ray of a film the library has from its DVD: one copying and
//   one in review, each asking which copy to keep), cuts (a film copying whose
//   disc also holds a director's cut and five bonus features, offered to be
//   ticked; what is ticked is copied after the film, then it is filed),
//   drivescuts (the same with two drives, the other ripping too), demo (the
//   website's demo: a disc goes in by itself and is filed in about half a minute),
//   filingdisc, waitingdisc, stoppeddisc, filefailed (a film copied but not
//   filed, still in the drive: being filed, waiting for the library, filing
//   stopped, or filing failed with the copy safe in staging; add `&unnamed` for
//   one with nothing to file it as, which offers no filing button), tvclash (a TV disc
//   in review because two of its episodes are in the library as different files),
//   filmclash (a film's rip in review because the library has a different file
//   under its name; the disc's other cut was set aside when it was named, so
//   Use a different title offers it, and filing it finds it is the library's
//   own file),
//   tvunclear (a TV disc in review whose name fits two series, Blackadder and
//   Black Books, both listed to choose from, and not Black Mirror, which the
//   search found but doesn't fit the name; each title's episode name and
//   whether its length fits follow the series, season and numbers given, the
//   third title's length unknown so it is named but not checked),
//   tvstop (a TV disc placed by itself, copying, four of its six episodes done,
//   to stop and keep them, or say with Not these episodes? that they aren't
//   those episodes, so what is kept waits in Needs review; `&onerun` copies
//   them all in one run, so no count is known; `&doubted` starts with them
//   said not to be those episodes; `&scratched` has the drive in trouble
//   reading it, said beside the episodes that can be kept),
//   scratched (a film copying from a scratched disc: the drive keeps having
//   trouble reading it, the count going up as it retries; `&stuck` has the
//   copy also stopped moving on, said after two minutes while saving; `&next`
//   has it on the second of three titles, being unlocked again after the
//   first one's trouble, which then isn't said),
//   partfiled (History with a film filed before its longer cut failed to go:
//   Discard deletes only the cut in staging and leaves the rip done),
//   offline (set up, with the films and TV folders on a network share that
//   isn't connected and a rip waiting for it: Rip and Library say so, with
//   Reconnect, which brings it back),
//   setupoffline (setup with the films and TV folders on a network share that
//   isn't connected; Reconnect brings it back), setupsplit (the films and TV
//   folders on two shares that aren't connected; Reconnect brings back only the
//   films one, so only the TV folder says it couldn't reconnect), setuptv (setup
//   where the films folder you choose has a TV folder beside it, offered for TV
//   shows; in `setup` a Shows folder is offered instead, made only once
//   confirmed), setupshare (setup where the films folder is a whole share,
//   /Volumes/Movies: no folder beside it is offered, and you're asked to choose
//   your TV folder), setupunmarked (setup where the TV folder in settings is
//   there but hasn't been chosen yet: it is offered as it is, with "Use this
//   folder", not swapped for one beside the films),
//   tmdbrefused (TMDB refused the saved key: two rips wait in review for it and
//   one for a lookup that couldn't reach TMDB; entering a key without "bad" in
//   it in Setup or Settings has them looked up again and filed. A key with
//   "offline" in it can't be checked: "Save it anyway and check later" saves it
//   unchecked, and the rips wait until you look them up again or check it),
//   lookupfailed (two rips that couldn't reach TMDB, to look them all up again),
//   filing (a film being filed, with Pause, Skip and Stop, and Pause filing
//   for the whole queue), filingmany (three rips being copied at once and two
//   waiting their turn, with File next; Skip lets the next go first, Pause
//   keeps a rip listed as Paused with Resume; add `&hold=one` to either for
//   the last one being copied paused by you, or `&hold=all` for all filing
//   paused, with Resume filing),
//   history (History with a TV disc filed, a disc passed over as its film is
//   filed already, a rip whose filing was stopped, and a film that failed to
//   file with it still in staging; add `&view=history`)
// With `cuts` and `drivescuts`, `&also=` sets the offer up, its parts separated
// by commas: `open` shows the list open, numbers tick those items from the
// start (1 is the director's cut, 2 to 6 the bonus features: `&also=1,3`),
// `later` starts with the film copied and two bonus features being copied
// after it, `filed` has the film filed before and the disc back in for the
// bonus features Settings now asks for (only the director's cut is offered),
// and `shut` refuses every tick, as the app does once it is too late.
// Add `&server=plex` to start with files named for Plex and a Plex server
// connected; signing in with Plex in the mock always finds two servers.
// Add `&update=` for the app's own updates: `available` (a newer version is
// out from the start), `none` (checking finds nothing), `noinstall` (one is
// out but this copy cannot install it), `failed` (downloading it fails),
// `busy` (it waits for a rip to finish), or `organising` (it waits for a
// folder being organised). Without it, checking finds one.
// Add `&boot=` for starting up: `slow` (the app takes 20 seconds to start, so
// the start-up screen shows, and after 15 seconds says it is taking long) or
// `fail` (starting fails while the page is under three seconds old, so Try
// again on the screen that says so starts it).
// Add `&library=fail` for the first reading of the library to fail, as when the
// share it is on is away; Read again then reads it.
// Add `&organising=slow` for Organise to take three seconds over each file it
// moves, long enough to leave the screen and watch its sidebar strip, or
// `&organising=elsewhere` for a move to be going on already when the window
// opens, as after a reload, for 12 seconds.
// In development, `&view=history` opens on that screen, and `&throw=history`
// breaks it, to see what is shown in its place.

import { demo, type Backend } from "./backend";
import bunny from "./mock-posters/bunny.jpg";
import cosmos from "./mock-posters/cosmos.jpg";
import elephants from "./mock-posters/elephants.jpg";
import general from "./mock-posters/general.jpg";
import goldrush from "./mock-posters/goldrush.jpg";
import loneranger from "./mock-posters/loneranger.jpg";
import phantom from "./mock-posters/phantom.jpg";
import safety from "./mock-posters/safety.jpg";
import sherlock from "./mock-posters/sherlock.jpg";
import sintel from "./mock-posters/sintel.jpg";
import type {
  Activity,
  AppEvent,
  Details,
  DetailsView,
  DiscItem,
  DriveInfo,
  IfFilmFiled,
  Job,
  MovieCandidate,
  MovieChoice,
  MovieSummary,
  LastOrganise,
  LibraryMove,
  OrganisePlan,
  Preflight,
  Progress,
  Room,
  SeasonGaps,
  Settings,
  ShowEntry,
  Status,
  SubtitleAllowance,
  SubtitleStep,
  UpdateStatus,
} from "./types";

const HOME = "/Users/sam";
const MOVIES = `${HOME}/Movies/RoxTheRipper/Movies`;
const STAGING = `${HOME}/Movies/RoxTheRipper/Staging`;
const NOW = Math.floor(Date.now() / 1000);
const HOUR = 3600;
const DAY = 24 * HOUR;

// Every film here is free to show: Blender's open films and silent films now in
// the public domain, with posters from Wikimedia Commons. `mock-posters/CREDITS.md`
// lists each one's source and licence.
const here = (file: string) => new URL(file, document.baseURI).href;
const posters = {
  bunny: here(bunny),
  cosmos: here(cosmos),
  elephants: here(elephants),
  general: here(general),
  goldrush: here(goldrush),
  loneranger: here(loneranger),
  phantom: here(phantom),
  safety: here(safety),
  sherlock: here(sherlock),
  sintel: here(sintel),
};

function film(
  id: number,
  title: string,
  year: number,
  runtime: number,
  posterPath: string,
  overview = "",
): MovieSummary & { runtime: number } {
  return {
    id,
    title,
    original_title: title,
    year,
    popularity: 50,
    poster_path: posterPath,
    overview,
    runtime,
  };
}

const FILMS = {
  general: film(961, "The General", 1926, 79, posters.general, "A train engineer chases the Union spies who stole his locomotive."),
  cosmos: film(358332, "Cosmos Laundromat", 2015, 12, posters.cosmos, "A suicidal sheep is offered a chance at other lives."),
  sintel: film(45745, "Sintel", 2010, 15, posters.sintel, "A girl searches for the baby dragon she raised."),
  bunny: film(10378, "Big Buck Bunny", 2008, 10, posters.bunny, "A giant rabbit takes revenge on three bullies."),
  elephants: film(9761, "Elephants Dream", 2006, 11, posters.elephants, "Two men explore a strange machine-filled world."),
  phantom: film(964, "The Phantom of the Opera", 1925, 93, posters.phantom, "A masked figure haunts the Paris Opera House."),
  sherlock: film(992, "Sherlock Jr.", 1924, 45, posters.sherlock, "A projectionist dreams himself into the film he is showing."),
  goldrush: film(962, "The Gold Rush", 1925, 95, posters.goldrush, "A lone prospector heads for the Klondike."),
  safety: film(22596, "Safety Last!", 1923, 74, posters.safety, "A shop clerk climbs a department store to win a bet."),
};

type Film = (typeof FILMS)[keyof typeof FILMS];

function candidate(f: Film, score: number, delta: number | null): MovieCandidate {
  return {
    movie: f,
    runtime_mins: f.runtime,
    score,
    title_score: Math.min(1, score + 0.1),
    runtime_delta_mins: delta,
  };
}

function choice(f: Film): MovieChoice {
  return { tmdb_id: f.id, title: f.title, year: f.year, poster_path: f.poster_path };
}

function filedAt(f: Film): string {
  const name = `${f.title} (${f.year}) [tmdbid-${f.id}]`;
  return `${MOVIES}/${name}/${name}.mkv`;
}

/** The note a film is left with once it has been filed over, or beside, another copy. */
function settledNote(how: IfFilmFiled): string {
  return how === "replace"
    ? "Put in the place of the copy that was in the library."
    : "Filed beside the copy already in the library.";
}

/**
 * The room in staging, as the app counts it (`Room::with_free`): `&room=low` for a disk with no room
 * for a Blu-ray, `&room=full` for one with none for a DVD either.
 */
function stagingRoomFor(asked: string | null): Room {
  const free = asked === "full" ? 5_200_000_000 : asked === "low" ? 31_000_000_000 : 182_000_000_000;
  return { free_bytes: free, dvds: Math.floor(free / 8_000_000_000), blurays: Math.floor(free / 40_000_000_000) };
}

function job(id: string, ago: number, partial: Partial<Job>): Job {
  return {
    id,
    created_at: NOW - ago,
    finished_at: null,
    state: "done",
    label: "DVD_VIDEO",
    disc_name: null,
    kind: "movie",
    titles: [],
    main_title: 0,
    candidates: [],
    choice: null,
    review: null,
    error: null,
    staging_dir: `${STAGING}/${id}`,
    target: null,
    note: null,
    ...partial,
  };
}

function ripped(id: string, minutes: number[]): Job["titles"] {
  return minutes.map((m, i) => ({
    title_id: i,
    duration_secs: Math.round(m * 60),
    size_bytes: Math.round(m * 52_000_000),
    file: `${STAGING}/${id}/title_t0${i}.mkv`,
  }));
}

function done(id: string, ago: number, f: Film, extra: Partial<Job> = {}): Job {
  return job(id, ago, {
    label: f.title.toUpperCase().replace(/[^A-Z0-9]+/g, "_"),
    disc_name: f.title,
    choice: choice(f),
    target: filedAt(f),
    // Read and identified in about 4 minutes, copied in about 22.
    rip_started_at: NOW - ago + 250,
    ripped_at: NOW - ago + 1580,
    finished_at: NOW - ago + 1640,
    ...extra,
  });
}

function history(): Job[] {
  return [
    done("h-general", 40 * 60, FILMS.general, {
      label: "DVD_VIDEO",
      discdb: {
        content_hash: "76D0457408AAC02877621AF15F11BD41",
        record: { title: "The General", year: 1926, release: "Restored edition", disc: "Disc 1" },
        used: true,
        skipped: null,
      },
    }),
    job("r-sintel", 2 * HOUR, {
      state: "needs_review",
      review: "not_confident",
      label: "SINTEL_SE",
      disc_name: "Sintel",
      titles: ripped("r-sintel", [116.4]),
      candidates: [
        candidate(FILMS.sintel, 0.74, 0.6),
        candidate(FILMS.bunny, 0.62, 20.6),
        candidate(FILMS.elephants, 0.58, 2.4),
      ],
    }),
    job("r-phantom", 3 * HOUR, {
      state: "needs_review",
      review: "several_features",
      label: "PHANTOM_OPERA",
      disc_name: "The Phantom of the Opera",
      titles: ripped("r-phantom", [117.6, 112.9]),
      candidates: [candidate(FILMS.phantom, 0.93, 0.4)],
      discdb: { content_hash: "6EA135E733DB603765376D13F02A2D9D", record: null, used: false, skipped: null },
      scan_log: `${STAGING}/r-phantom/makemkv-info.txt`,
    }),
    job("r-ranger", 5 * HOUR, {
      state: "needs_review",
      review: "tv",
      kind: "tv",
      main_title: null,
      label: "LONE_RANGER_S2_D1",
      disc_name: "The Lone Ranger",
      disc_hash: "61485B316D32A8ECF5961523172045BF",
      scan_log: `${STAGING}/r-ranger/makemkv-info.txt`,
      tv: {
        // The search found other series by the name, but the guess was clear: only its own is shown.
        candidates: [
          { series: { id: 31179, name: "The Lone Ranger", year: 1949 }, title_score: 1 },
          { series: { id: 2446, name: "The Lone Ranger", year: 1966 }, title_score: 1 },
          { series: { id: 61712, name: "The Legend of the Lone Ranger", year: 1981 }, title_score: 0.71 },
        ],
        season: 2,
        assignments: [0, 1, 2, 3, 4, 5].map((i) => ({
          title_id: i,
          episode: i + 1,
          last_episode: null,
          episode_name: null,
        })),
        doubts: ["start_unknown"],
      },
      titles: ripped("r-ranger", [22.4, 22.1, 22.8, 21.9, 22.5, 22.2]),
    }),
    job("w-goldrush", 6 * HOUR, {
      state: "waiting_for_library",
      label: "GOLD_RUSH",
      disc_name: "The Gold Rush",
      choice: choice(FILMS.goldrush),
      titles: ripped("w-goldrush", [170.2]),
      note: `Waiting for ${MOVIES}`,
    }),
    job("f-dvd", DAY + 2 * HOUR, {
      state: "failed",
      label: "DVD_VIDEO",
      disc_name: "Safety Last!",
      choice: choice(FILMS.safety),
      error:
        "The ripped file runs for 0:41:12 but the disc said 1:35:40, so the rip is incomplete.",
      finished_at: NOW - DAY - HOUR,
    }),
    job("f-stalled", DAY + 3 * HOUR, {
      state: "failed",
      label: "METROPOLIS",
      disc_name: "Metropolis",
      error: "MakeMKV made no progress for 10 minutes, so it was stopped.",
      error_detail: 'during "Saving all titles to MKV files", step "Saving to MKV file" at 41%; MakeMKV last said "Error \'Scsi error - MEDIUM ERROR:L-EC UNCORRECTABLE ERROR\' occurred while reading \'/VIDEO_TS/VTS_02_1.VOB\' at offset \'1077411840\'"',
      finished_at: NOW - DAY - 3 * HOUR,
    }),
    done("h-cosmos", DAY + 4 * HOUR, FILMS.cosmos),
    job("c-stopped", DAY + 5 * HOUR, {
      state: "cancelled",
      label: "TEARS_OF_STEEL",
      disc_name: "Tears of Steel",
      finished_at: NOW - DAY - 5 * HOUR + 400,
    }),
    done("h-sherlock", 3 * DAY, FILMS.sherlock, {
      label: "SHERLOCK_JR",
      note: "An identical file was already in the library.",
    }),
    job("i-cut", 3 * DAY + HOUR, {
      state: "interrupted",
      label: "DISC_2",
      finished_at: NOW - 3 * DAY,
    }),
    job("d-binned", 9 * DAY, {
      state: "discarded",
      label: "HOME_MOVIES",
      finished_at: NOW - 9 * DAY + 4000,
    }),
    done("h-old", 400 * DAY, FILMS.bunny),
  ];
}

const DRIVE = { index: 0, name: "ASUS SDRW-08U9M-U", state: "empty_open" as const, disc_label: "" };
/** The disc in the history that failed. */
const FAILED = "f-dvd";
/** What one drive does by itself, as against what stops every drive. */
const FOR_ONE_DRIVE: ReadonlySet<Activity["kind"]> = new Set(["waiting_for_disc", "disc_loading", "working", "disc_finished"]);

export function mockBackend(): Backend {
  const scene = new URLSearchParams(window.location.search).get("scene") ?? (demo ? "demo" : "waiting");
  let legalAccepted = scene !== "legal" && scene !== "legalchanged";
  // `&filed=2,3`: episodes the library has already, whatever the series.
  // The `tvclash` scene starts with its two clashing episodes there.
  const filedAlready = (new URLSearchParams(window.location.search).get("filed") ?? (scene === "tvclash" ? "2,3" : ""))
    .split(",")
    .map(Number)
    .filter((n) => n > 0);
  // The website's demo scene has no unidentified DVD_VIDEO folder, in the
  // library or in an organise scan: it shows a library that Rox filed itself.
  const tidyLibrary = scene === "demo";
  const listeners = new Set<(event: AppEvent) => void>();
  const emit = (event: AppEvent) => listeners.forEach((listener) => listener(event));
  const later = <T>(value: T, ms = 120) =>
    new Promise<T>((resolve) => setTimeout(() => resolve(value), ms));

  const UPDATE_PAGE = "https://github.com/garbit/rox-the-ripper/releases/tag/v0.2.0";
  const updateMode = new URLSearchParams(window.location.search).get("update");
  const updateOffer = (): UpdateStatus => ({
    state: "available",
    version: "0.2.0",
    notes_url: UPDATE_PAGE,
    can_install: updateMode !== "noinstall",
  });
  let updateNow: UpdateStatus =
    updateMode === "available" ||
    updateMode === "noinstall" ||
    updateMode === "failed" ||
    updateMode === "busy" ||
    updateMode === "organising"
      ? updateOffer()
      : { state: "idle", checked_at: null };
  const updateListeners: ((status: UpdateStatus) => void)[] = [];
  const setUpdate = (status: UpdateStatus) => {
    updateNow = status;
    for (const listener of updateListeners) listener(status);
  };

  const plex = new URLSearchParams(window.location.search).get("server") === "plex";
  let plexPolls = 0;
  let settings: Settings = {
    media_server: plex ? "plex" : "jellyfin",
    movies_dir: MOVIES,
    shows_dir: `${HOME}/Movies/RoxTheRipper/Shows`,
    staging_dir: STAGING,
    tmdb_credential: "0123456789abcdef0123456789abcdef",
    language: "en-GB",
    makemkvcon_path: null,
    min_length_secs: 120,
    tracks: { audio: "preferred_plus_original", subtitles: "preferred_only" },
    auto_eject: true,
    open_tray_when_idle: true,
    extras: false,
    other_cuts: false,
    unlock_once: false,
    discdb: false,
    jellyfin_url: null,
    jellyfin_api_key: null,
    plex_url: plex ? "http://192.168.1.10:32400" : null,
    plex_token: plex ? "mock-token" : null,
    webhook_url: null,
    // `?subtitles=off` shows review as it is without a key.
    opensubtitles_api_key:
      new URLSearchParams(window.location.search).get("subtitles") === "off" ? null : "mock-key",
    opensubtitles_username: null,
    opensubtitles_password: null,
    setup_done: true,
    check_for_updates: true,
    prerelease_updates: false,
  };
  let moviesReady = true;
  let showsReady = true;
  let autoplayIgnored = true;
  let makemkvFound = true;

  let lastPlan: OrganisePlan | null = null;
  let libraryDetails: Record<string, Details> = {};
  let libraryShows: ShowEntry[] = [];
  /** What each show is missing, worked out as the backend's `season_gaps` does. */
  const libraryGaps = (): Record<string, SeasonGaps[]> =>
    Object.fromEntries(
      libraryShows.map((show) => {
        const details = show.tmdb_id != null ? libraryDetails[`tv:${show.tmdb_id}`] : undefined;
        const last = details?.last_aired;
        const aired = new Map(
          (details?.season_sizes ?? []).map(([n, listed]): [number, number] => [
            n,
            !last || last[0] === 0 || n < last[0] ? listed : n === last[0] ? last[1] : 0,
          ]),
        );
        const held: SeasonGaps[] = show.seasons
          .filter((s) => s.number > 0)
          .map((s) => {
            const count = aired.get(s.number);
            const has = (n: number) => s.episodes.some((e) => n >= e.episode && n <= Math.max(e.episode, e.last_episode));
            const top = Math.max(count ?? 0, ...s.episodes.map((e) => Math.max(e.episode, e.last_episode)));
            return {
              number: s.number,
              held: true,
              aired: count ?? null,
              missing: count == null ? s.gaps : Array.from({ length: top }, (_, i) => i + 1).filter((n) => !has(n)),
            };
          });
        const absent: SeasonGaps[] = [...aired]
          .filter(([n, count]) => n > 0 && count > 0 && !held.some((g) => g.number === n))
          .map(([number, count]) => ({ number, held: false, aired: count, missing: [] }));
        return [show.folder, [...held, ...absent].sort((a, b) => a.number - b.number)];
      }),
    );
  const detailsView = (missing: number): DetailsView => ({ details: libraryDetails, missing, gaps: libraryGaps() });
  let lastOrganise: LastOrganise | null = null;
  const organisingParam = new URLSearchParams(window.location.search).get("organising");
  // The library move going on now, as the backend's Organise flag says.
  let movingNow: LibraryMove | null = organisingParam === "elsewhere" ? "organise" : null;
  if (movingNow) setTimeout(() => (movingNow = null), 12_000);
  let previewStopped = false;
  // The website's demo should not dwell on a progress bar.
  const quickOrganise = scene === "demo";
  // With `&library=fail`, whether the next reading of the library fails.
  let libraryFails = new URLSearchParams(window.location.search).get("library") === "fail";

  let jobs: Job[] = scene === "empty" || scene.startsWith("setup") ? [] : history();
  // The demo plays these two discs itself, so they are not already in the list.
  if (scene === "parts") {
    jobs = [
      job("r-goldrush2", 20 * 60, {
        state: "needs_review",
        review: "conflict",
        label: "GOLD_RUSH_D2",
        disc_name: "The Gold Rush",
        choice: choice(FILMS.goldrush),
        target: filedAt(FILMS.goldrush),
        titles: ripped("r-goldrush2", [46.5]),
      }),
      job("r-general2", 10 * 60, {
        state: "needs_review",
        review: "not_confident",
        label: "THE_GENERAL_D2",
        disc_name: "The General",
        titles: ripped("r-general2", [38.6]),
        candidates: [candidate(FILMS.general, 0.71, 40.4)],
      }),
      job("p-general1", 50 * 60, {
        state: "awaiting_part",
        label: "THE_GENERAL_D1",
        disc_name: "The General",
        choice: choice(FILMS.general),
        titles: ripped("p-general1", [40.4]),
      }),
      ...jobs.filter((j) => j.id !== "h-general"),
    ];
  }
  if (scene === "bluray") {
    // The Blu-ray of a film filed from its DVD, ripped and waiting to be told which copy to keep.
    jobs = [
      job("r-safety-bd", 25 * 60, {
        state: "needs_review",
        review: "conflict",
        label: "SAFETY_LAST",
        disc_name: "Safety Last!",
        choice: choice(FILMS.safety),
        target: filedAt(FILMS.safety),
        titles: [{ ...ripped("r-safety-bd", [77.1])[0]!, size_bytes: 19_200_000_000 }],
      }),
      ...jobs,
    ];
  }
  if (scene === "tvclash") {
    // A TV disc placed by itself, held when filing found different files for two of its episodes.
    const folder = `${HOME}/Movies/RoxTheRipper/Shows/The Lone Ranger (1949) [tmdbid-31179]/Season 01`;
    jobs = [
      job("c-ranger", 15 * 60, {
        state: "needs_review",
        review: "conflict",
        kind: "tv",
        main_title: null,
        label: "LONE_RANGER_S1_D1",
        disc_name: "The Lone Ranger",
        target: `${folder}/The Lone Ranger (1949) S01E02.mkv`,
        tv: {
          // The search found other series by the name, but the guess was clear: only its own is shown.
        candidates: [
          { series: { id: 31179, name: "The Lone Ranger", year: 1949 }, title_score: 1 },
          { series: { id: 2446, name: "The Lone Ranger", year: 1966 }, title_score: 1 },
          { series: { id: 61712, name: "The Legend of the Lone Ranger", year: 1981 }, title_score: 0.71 },
        ],
          season: 1,
          assignments: [0, 1, 2, 3].map((i) => ({ title_id: i, episode: i + 1, last_episode: null, episode_name: null })),
          doubts: [],
        },
        titles: [
          // Filed before the clash stopped it.
          {
            title_id: 0,
            duration_secs: 22 * 60,
            size_bytes: 1_150_000_000,
            file: null,
            target: `${folder}/The Lone Ranger (1949) S01E01.mkv`,
          },
          ...ripped("c-ranger", [22.4, 22.1, 22.8]).map((t) => ({ ...t, title_id: t.title_id + 1 })),
        ],
      }),
      ...jobs.filter((j) => j.id !== "r-ranger"),
    ];
  }
  if (scene === "filmclash") {
    // The Phantom of the Opera named as its 1h 58 cut; the library's file is the 1h 53 one, kept aside here.
    const [cut, other] = ripped("c-phantom", [117.6, 112.9]);
    jobs = [
      job("c-phantom", 25 * 60, {
        state: "needs_review",
        review: "conflict",
        kind: "movie",
        label: "PHANTOM_OPERA",
        disc_name: "The Phantom of the Opera",
        choice: choice(FILMS.phantom),
        main_title: 0,
        target: filedAt(FILMS.phantom),
        titles: cut ? [cut] : [],
        set_aside: other ? [other] : [],
      }),
      ...jobs.filter((j) => j.id !== "r-phantom"),
    ];
  }
  if (scene === "tvunclear") {
    // A disc called BLACK_S1: two series fit the name, and its 30-minute titles fit Blackadder's lengths.
    jobs = [
      job("u-black", 20 * 60, {
        state: "needs_review",
        review: "tv",
        kind: "tv",
        main_title: null,
        label: "BLACK_S1_D1",
        disc_name: "Black",
        tv: {
          candidates: [
            { series: { id: 7246, name: "Blackadder", year: 1983 }, title_score: 0.62 },
            { series: { id: 1972, name: "Black Books", year: 2000 }, title_score: 0.6 },
            // Found by the search but far from the name: not offered.
            { series: { id: 42009, name: "Black Mirror", year: 2011 }, title_score: 0.38 },
          ],
          season: 1,
          assignments: [0, 1, 2].map((i) => ({ title_id: i, episode: i + 1, last_episode: null, episode_name: null })),
          doubts: ["series_unclear"],
        },
        // The last title's length wasn't read: it is named, but its length isn't checked.
        titles: ripped("u-black", [33.1, 32.8, 31.9]).map((t, i) => (i === 2 ? { ...t, duration_secs: null } : t)),
      }),
      ...jobs.filter((j) => j.id !== "r-ranger"),
    ];
  }
  if (scene === "tmdbrefused" || scene === "lookupfailed") {
    // Rips that waited because TMDB couldn't be asked about them.
    const reason = scene === "tmdbrefused" ? "tmdb_refused" : "lookup_failed";
    jobs = [
      job("k-sherlock", 20 * 60, {
        state: "needs_review",
        review: reason,
        label: "SHERLOCK_JR",
        disc_name: "Sherlock Jr.",
        titles: ripped("k-sherlock", [44.6]),
      }),
      job("k-cosmos", 70 * 60, {
        state: "needs_review",
        review: reason,
        label: "COSMOS_LAUNDROMAT",
        disc_name: "Cosmos Laundromat",
        titles: ripped("k-cosmos", [12.1]),
      }),
      ...(scene === "tmdbrefused"
        ? [
            job("k-bunny", 26 * HOUR, {
              state: "needs_review",
              review: "lookup_failed",
              label: "BIG_BUCK_BUNNY",
              disc_name: "Big Buck Bunny",
              titles: ripped("k-bunny", [9.9]),
            }),
          ]
        : []),
      ...jobs,
    ];
  }
  if (scene === "joined") {
    // A film that came on two discs: the second joined onto the first, then filed.
    jobs = [
      job("j-phantom2", 12 * 60, {
        label: "PHANTOM_D2",
        disc_name: "The Phantom of the Opera",
        choice: choice(FILMS.phantom),
        finished_at: NOW - 6 * 60,
        joined: true,
        joined_onto: "j-phantom1",
        note: "Joined onto the earlier disc of The Phantom of the Opera (1925).",
      }),
      done("j-phantom1", 55 * 60, FILMS.phantom, { label: "PHANTOM_D1", discs: 2 }),
      ...jobs.filter((j) => j.id !== "r-phantom"),
    ];
  }
  if (scene === "history") {
    // History with a TV disc filed, a disc passed over because its film is filed already, and a
    // rip whose filing was stopped, so its counts and Needs action have each kind to show.
    const season = `${settings.shows_dir}/The Lone Ranger (1949) [tmdbid-31179]/Season 02`;
    jobs = [
      job("h-ranger", 30 * 60, {
        state: "done",
        kind: "tv",
        main_title: null,
        label: "LONE_RANGER_S2_D1",
        disc_name: "The Lone Ranger",
        target: `${season}/The Lone Ranger (1949) S02E01.mkv`,
        titles: [1, 2, 3].map((n, i) => ({
          title_id: i,
          duration_secs: 22 * 60,
          size_bytes: 1_150_000_000,
          file: null,
          target: `${season}/The Lone Ranger (1949) S02E0${n}.mkv`,
        })),
        finished_at: NOW - 30 * 60 + 1500,
      }),
      job("h-again", 70 * 60, {
        state: "done",
        label: "COSMOS_LAUNDROMAT",
        disc_name: "Cosmos Laundromat",
        choice: choice(FILMS.cosmos),
        target: filedAt(FILMS.cosmos),
        note: "Already in the library, so this disc was not ripped.",
        finished_at: NOW - 70 * 60 + 90,
      }),
      job("s-elephants", 4 * HOUR, {
        state: "filing_stopped",
        label: "ELEPHANTS_DREAM",
        disc_name: "Elephants Dream",
        choice: choice(FILMS.elephants),
        titles: ripped("s-elephants", [10.9]),
      }),
      // Failed with its film still in staging, so it is in Needs action. The disc that failed to
      // read has nothing in staging and the rip that was cut short nothing to do: they are not.
      job("f-bunny", 8 * HOUR, {
        state: "failed",
        label: "BIG_BUCK_BUNNY",
        disc_name: "Big Buck Bunny",
        choice: choice(FILMS.bunny),
        titles: ripped("f-bunny", [9.9]),
        error: "The film couldn't be copied into your library: there isn't enough space on the disk it is on.",
        finished_at: NOW - 8 * HOUR + 700,
      }),
      ...jobs.filter((j) => j.id !== "r-ranger"),
    ];
  }
  if (scene === "demo") jobs = jobs.filter((j) => j.id !== "h-general" && j.id !== "r-sintel");
  // The disc these two scenes copy is this film's, so it is not also waiting in review.
  if (scene === "cuts" || scene === "drivescuts") jobs = jobs.filter((j) => j.id !== "r-phantom");
  let status: Status = {
    activity: { kind: "waiting_for_disc", tray_open: true },
    paused: false,
    drive: DRIVE,
    tmdb_key_refused: scene === "tmdbrefused",
    // `&makemkvkey=none` for a MakeMKV no key was ever given, `&makemkvkey=unknown` for one whose settings
    // can't be read, as on Windows.
    makemkv_has_key: ((given) => (given === "none" ? false : given === "unknown" ? null : true))(
      new URLSearchParams(window.location.search).get("makemkvkey"),
    ),
  };

  // As the app ranks them: the busiest drive's doings are the status's own.
  const busyness = (activity: Activity) =>
    activity.kind === "working" ? 0 : activity.kind === "disc_loading" ? 1 : activity.kind === "disc_finished" ? 2 : 3;
  const setStatus = (activity: Activity, drive = status.drive) => {
    const slots = status.drives ?? [];
    if (slots.length > 1 && drive && FOR_ONE_DRIVE.has(activity.kind)) {
      // With several drives, one drive's news changes its own row.
      const drives = slots.map((slot) => (slot.drive.index === drive.index ? { drive, activity } : slot));
      const main = [...drives].sort((a, b) => busyness(a.activity) - busyness(b.activity) || a.drive.index - b.drive.index)[0];
      const idle = !drives.some((slot) => slot.activity.kind === "working");
      status =
        status.paused && idle
          ? { ...status, drives, activity: { kind: "paused" }, drive: null }
          : { ...status, drives, activity: main?.activity ?? activity, drive: main?.drive ?? drive };
    } else {
      status = { ...status, activity, drive };
    }
    emit({ type: "status", data: status });
  };
  const putJob = (next: Job) => {
    jobs = [next, ...jobs.filter((j) => j.id !== next.id)].sort(
      (a, b) => b.created_at - a.created_at,
    );
    emit({ type: "job", data: next });
    syncFiling();
  };
  /**
   * The filing queue, as the app runs it: up to three rips copied at once, in queue order (lowest
   * `filing_order`, then oldest), none while all filing is paused, and none that you paused. A copy that
   * stops keeps how far it got; one that starts with nothing to show says it has just begun.
   */
  function syncFiling(tell = true) {
    const moving = jobs.filter((j) => j.state === "moving");
    const held = (id: string) => status.filing_paused || moving.find((j) => j.id === id)?.filing_paused;
    const before = status.filing_now ?? [];
    const now = before.filter((id) => moving.some((j) => j.id === id) && !held(id) && !yielding.has(id));
    yielding.clear();
    if (!status.filing_paused) {
      const inTurn = [...moving]
        .sort((a, b) => (a.filing_order ?? 0) - (b.filing_order ?? 0) || a.created_at - b.created_at)
        .filter((j) => !j.filing_paused && !now.includes(j.id) && !before.includes(j.id));
      // One that just gave way goes after the rest that wait.
      const gaveWay = [...moving]
        .sort((a, b) => (a.filing_order ?? 0) - (b.filing_order ?? 0) || a.created_at - b.created_at)
        .filter((j) => !held(j.id) && !now.includes(j.id) && before.includes(j.id));
      for (const j of [...inTurn, ...gaveWay]) {
        if (now.length >= 3) break;
        now.push(j.id);
        if (!copiedSoFar.has(j.id))
          setTimeout(
            () =>
              emit({
                type: "progress",
                data: { job_id: j.id, stage: "move", task: "", fraction: 0.01, title_index: 1, title_count: 1, eta_secs: 600, bytes_done: 60_000_000, bytes_per_sec: 18_000_000, active_secs: 3 },
              }),
            300,
          );
        copiedSoFar.add(j.id);
      }
    }
    if (now.length === before.length && now.every((id, at) => before[at] === id)) return;
    status = { ...status, filing_now: now };
    if (tell) emit({ type: "status", data: status });
  }
  /** Rips being copied that were asked to let the next one go first. */
  const yielding = new Set<string>();
  /** Rips whose copy has started, so has a figure to show. */
  const copiedSoFar = new Set<string>();
  const patchJob = (id: string, patch: Partial<Job>) => {
    const current = jobs.find((j) => j.id === id);
    if (current) putJob({ ...current, ...patch });
  };

  const inDrive = { ...DRIVE, state: "inserted" as const, disc_label: "DVD_VIDEO" };

  /** A disc going through the motions, faster than life. */
  function playDisc(
    from: "scanning" | "identifying" | "ripping",
    unsure = false,
    f: Film = unsure ? FILMS.sintel : FILMS.general,
    id = "live-disc",
    at: DriveInfo = inDrive,
  ) {
    // The demo runs a whole disc in about half a minute.
    const quick = scene === "demo";
    const seconds = f.runtime * 60 - 11;
    const bytes = f.runtime * 52_000_000;
    const stopped = () => jobs.find((j) => j.id === id)?.state === "cancelled";
    const started = Date.now();
    const elapsed = () => Math.round((Date.now() - started) / 1000) + (from === "ripping" ? 260 : 0);
    putJob({
      ...job(id, 0, { state: "scanning", label: unsure ? "SINTEL_SE" : "DVD_VIDEO", titles: [], drive: at.index }),
      created_at: Math.floor(Date.now() / 1000),
    });
    setStatus({ kind: "working", job_id: id }, { ...at, state: "inserted" });
    const progress = (patch: Partial<Progress>) =>
      emit({
        type: "progress",
        data: {
          job_id: id,
          stage: "rip",
          task: "",
          fraction: null,
          title_index: 1,
          title_count: 1,
          eta_secs: null,
          elapsed_secs: elapsed(),
          active_secs: null,
          phase_fraction: null,
          phase_number: 1,
          ...patch,
        },
      });

    const identify = () => {
      if (stopped()) return;
      patchJob(id, {
        state: "identifying",
        disc_name: f.title,
        titles: [{ title_id: 0, duration_secs: seconds, size_bytes: bytes, file: null }],
      });
      setTimeout(rip, from === "identifying" ? 600_000 : quick ? 2600 : 1800);
    };
    const rip = () => {
      if (stopped()) return;
      patchJob(
        id,
        unsure
          ? {
              state: "ripping",
              kind: "movie",
              main_title: 0,
              choice: null,
              candidates: [candidate(f, 0.82, 1.2), candidate(FILMS.bunny, 0.74, 3.5), candidate(FILMS.goldrush, 0.31, 40)],
            }
          : {
              state: "ripping",
              kind: "movie",
              main_title: 0,
              choice: choice(f),
              candidates: [candidate(f, 0.97, 0.7)],
              titles: [{ title_id: 0, duration_secs: seconds, size_bytes: bytes, file: null, target: filedAt(f) }],
            },
      );
      progress({ task: "Opening DVD disc", phase_fraction: 0.4, phase_number: 2 });
      let fraction = from === "ripping" ? 0.37 : 0;
      const total = 26 * 60;
      const tick = setInterval(() => {
        fraction += quick ? 0.02 : 0.004;
        if (stopped()) {
          clearInterval(tick);
          return;
        }
        if (fraction >= 1) {
          clearInterval(tick);
          finish();
          return;
        }
        progress({
          task: "Saving to MKV file",
          fraction,
          eta_secs: Math.round(total * (1 - fraction)),
          active_secs: Math.round(fraction * total),
          phase_fraction: fraction,
          phase_number: 3,
        });
      }, 400);
    };
    const finish = () => {
      const done = jobs.find((j) => j.id === id);
      const picked = done?.choice ?? null;
      setStatus({ kind: "waiting_for_disc", tray_open: true }, { ...at, state: "empty_open", disc_label: "" });
      const file = `${STAGING}/${id}/title_t00.mkv`;
      // Named as the first disc of a longer film: it waits here for the next.
      if (unsure && picked && done?.keep_for_next_disc) {
        patchJob(id, {
          state: "awaiting_part",
          titles: [{ title_id: 0, duration_secs: seconds, size_bytes: bytes, file }],
        });
        return;
      }
      // Another copy of the film is filed and nobody said which to keep: it waits to be told.
      if (done?.in_the_way && !done.if_filed && !done.doubted) {
        patchJob(id, {
          state: "needs_review",
          review: "conflict",
          target: done.in_the_way.path,
          titles: [{ title_id: 0, duration_secs: seconds, size_bytes: done.in_the_way.rip.size_bytes, file }],
        });
        return;
      }
      // Nobody said which film it is (or the match was called wrong), so it is kept for review, not guessed.
      if ((unsure && !picked) || done?.doubted) {
        patchJob(id, {
          state: "needs_review",
          review: "not_confident",
          titles: [{ title_id: 0, duration_secs: seconds, size_bytes: bytes, file }],
        });
        return;
      }
      patchJob(id, { state: "moving" });
      setTimeout(() => {
        const name = picked
          ? `${picked.title}${picked.year ? ` (${picked.year})` : ""} [tmdbid-${picked.tmdb_id}]`
          : null;
        const beside = done?.if_filed === "keep_both" ? " - 1080p" : "";
        patchJob(id, {
          state: "done",
          target: name ? `${MOVIES}/${name}/${name}${beside}.mkv` : filedAt(f),
          finished_at: Math.floor(Date.now() / 1000),
          ...(done?.if_filed ? { note: settledNote(done.if_filed) } : {}),
        });
        emit({
          type: "notice",
          data: {
            kind: "done",
            title: `Filed: ${picked?.title ?? f.title} (${picked?.year ?? f.year})`,
            body: "Saved in Movies.",
            job_id: id,
          },
        });
      }, 2500);
    };

    if (from === "ripping") {
      patchJob(id, {
        disc_name: f.title,
        titles: [{ title_id: 0, duration_secs: seconds, size_bytes: bytes, file: null }],
      });
      rip();
    } else if (from === "identifying") {
      identify();
    } else {
      const phases = ["Scanning CD-ROM devices", "Processing title sets", "Scanning contents", "Processing titles", "Decrypting data"];
      let step = 0;
      const tick = setInterval(() => {
        step += 1;
        const phase = Math.min(phases.length - 1, Math.floor(step / 12));
        emit({
          type: "progress",
          data: {
            job_id: id,
            stage: "scan",
            task: phases[phase] ?? "",
            fraction: null,
            title_index: 1,
            title_count: 1,
            eta_secs: null,
            elapsed_secs: elapsed(),
            active_secs: null,
            phase_fraction: (step % 12) / 12,
            phase_number: phase + 1,
          },
        });
      }, quick ? 80 : 700);
      setTimeout(() => {
        clearInterval(tick);
        identify();
      }, quick ? 4800 : 600_000);
    }
  }

  // `&also=`: how the `cuts` scenes' offer starts out.
  const also = (new URLSearchParams(window.location.search).get("also") ?? "").split(",");
  /** Jobs whose copying after the film a person has stopped. */
  const stoppedAfterFilm = new Set<string>();

  /**
   * A Blu-ray of a film whose disc holds more: only the film is copied, and its other cut and
   * bonus features are offered meanwhile. What is ticked is copied after the film, in a pass of
   * its own that starts the progress again, and then the film is filed as usual.
   */
  function playCuts(id: string, at: DriveInfo) {
    const f = FILMS.phantom;
    const film = { title_id: 0, duration_secs: f.runtime * 60 - 11, size_bytes: 22_600_000_000 };
    const startsLater = also.includes("later");
    // The film was filed before, and the bonus features are what this rip copies.
    const filedBefore = also.includes("filed");
    const ticked = also.map(Number).filter((n) => n > 0);
    const extra = (title_id: number, name: string, group: string | null, secs: number, bytes: number): DiscItem => ({
      title_id,
      kind: "extra",
      name,
      group,
      duration_secs: secs,
      size_bytes: bytes,
      state: ticked.includes(title_id) ? "wanted" : "offered",
    });
    let inventory: DiscItem[] = [
      { ...extra(1, "Director's Cut", null, 107 * 60 + 12, 25_300_000_000), kind: "cut" },
      extra(2, "Behind the Mask", "Featurette", 28 * 60 + 40, 4_180_000_000),
      extra(3, "Restoring the Colour", "Featurette", 12 * 60 + 5, 1_760_000_000),
      extra(4, "The Unmasking, Alternate Take", "Deleted scene", 4 * 60 + 31, 655_000_000),
      extra(5, "Theatrical Trailer", "Trailer", 2 * 60 + 8, 318_000_000),
      // One TheDiscDB has no name for.
      extra(6, "Extra 1", null, 6 * 60 + 17, 905_000_000),
    ];
    const extrasFolder = filedAt(f).replace(/\/[^/]*$/, "/extras");
    const wantedFromStart = filedBefore ? inventory.filter((item) => item.kind === "extra") : [];
    if (filedBefore) inventory = inventory.filter((item) => item.kind === "cut");
    if (startsLater) {
      // Every state at once: one copied, two being copied, one that could not be.
      const states: Record<number, DiscItem["state"]> = { 1: "copied", 2: "copying", 3: "copying", 5: "failed" };
      inventory = inventory.map((item) => ({ ...item, state: states[item.title_id] ?? item.state }));
    }
    const staged = (titleId: number) => `${STAGING}/${id}/title_t0${titleId}.mkv`;
    const items = () => jobs.find((j) => j.id === id)?.also_on_disc ?? [];
    const stopped = () => jobs.find((j) => j.id === id)?.state === "cancelled";
    const started = Date.now();
    // A Blu-ray drive at its usual pace. The bar moves faster than that: this is a mock.
    const rate = 19_400_000;

    putJob({
      ...job(id, 0, {
        state: "ripping",
        kind: "movie",
        label: "PHANTOM_OPERA",
        disc_name: f.title,
        main_title: 0,
        choice: choice(f),
        candidates: [candidate(f, 0.97, 0.2)],
        titles: filedBefore
          ? wantedFromStart.map((item) => ({
              title_id: item.title_id,
              duration_secs: item.duration_secs,
              size_bytes: item.size_bytes,
              file: null,
              target: `${extrasFolder}/${item.name}.mkv`,
            }))
          : [
          { ...film, file: startsLater ? staged(0) : null, target: filedAt(f) },
          ...inventory
            .filter((item) => item.state === "copied")
            .map((item) => ({
              title_id: item.title_id,
              duration_secs: item.duration_secs,
              size_bytes: item.size_bytes,
              file: staged(item.title_id),
            })),
        ],
        drive: at.index,
        discdb: {
          content_hash: "6EA135E733DB603765376D13F02A2D9D",
          record: { title: f.title, year: f.year, release: "Blu-ray", disc: "Disc 1" },
          used: true,
          skipped: null,
        },
        also_on_disc: inventory,
      }),
      created_at: Math.floor(Date.now() / 1000),
    });
    setStatus({ kind: "working", job_id: id }, { ...at, state: "inserted" });

    /** One run of copying: `bytes` in all, in `runs` runs of MakeMKV, starting part-way when `from` says so. */
    const pass = (bytes: number, runs: number, from: number, step: number, then: (finished: boolean) => void) => {
      let fraction = from;
      let ticks = 0;
      const say = (patch: Partial<Progress>) =>
        emit({
          type: "progress",
          data: {
            job_id: id,
            stage: "rip",
            task: "Saving to MKV file",
            fraction: null,
            title_index: 1,
            title_count: runs,
            eta_secs: null,
            elapsed_secs: Math.round((Date.now() - started) / 1000) + 260,
            active_secs: null,
            phase_fraction: null,
            phase_number: 3,
            // As MakeMKV takes on a Blu-ray before it copies anything.
            setup_secs: 82,
            ...patch,
          },
        });
      const figures = () => {
        // The speed wanders a little, as a drive's does.
        const speed = Math.round(rate * (1 + 0.04 * Math.sin(ticks / 3)));
        say({
          fraction,
          title_index: Math.min(runs, Math.floor(fraction * runs) + 1),
          eta_secs: Math.round(((1 - fraction) * bytes) / speed),
          active_secs: Math.round((fraction * bytes) / rate),
          phase_fraction: fraction,
          bytes_per_sec: speed,
          bytes_done: Math.round(fraction * bytes),
          bytes_total: bytes,
        });
      };
      // MakeMKV opens the disc afresh for each pass before any figure comes.
      if (from > 0) figures();
      else say({ task: "Opening Blu-ray disc", phase_fraction: 0.4, phase_number: 2 });
      const tick = setInterval(() => {
        ticks += 1;
        fraction += step;
        if (stopped() || stoppedAfterFilm.has(id) || fraction >= 1) {
          clearInterval(tick);
          if (!stopped()) then(fraction >= 1);
          return;
        }
        figures();
      }, 400);
    };

    /** What was ticked while the last pass ran is copied now; with nothing ticked, the disc is done. */
    const next = () => {
      const batch = items().filter((item) => item.state === "wanted");
      // Said to be the wrong film: nothing more is copied, and what was ticked is on offer again.
      if (jobs.find((j) => j.id === id)?.doubted) {
        patchJob(id, {
          also_on_disc: items().map((item) => (item.state === "wanted" ? { ...item, state: "offered" } : item)),
        });
        return finish();
      }
      if (batch.length === 0 || stoppedAfterFilm.has(id)) return finish();
      patchJob(id, {
        also_on_disc: items().map((item) => (item.state === "wanted" ? { ...item, state: "copying" } : item)),
      });
      after(batch, 0);
    };
    const after = (batch: DiscItem[], from: number) => {
      const bytes = batch.reduce((sum, item) => sum + (item.size_bytes ?? 0), 0);
      pass(bytes, batch.length, from, 0.03, (finished) => {
        const now = jobs.find((j) => j.id === id);
        if (!now) return;
        patchJob(id, {
          // Stopped by a person: what was being copied is on offer again, and the film is filed.
          also_on_disc: items().map((item) =>
            item.state === "copying" ? { ...item, state: finished ? "copied" : "offered" } : item,
          ),
          titles: finished
            ? [
                ...now.titles,
                ...batch.map((item) => ({
                  title_id: item.title_id,
                  duration_secs: item.duration_secs,
                  size_bytes: item.size_bytes,
                  file: staged(item.title_id),
                })),
              ]
            : now.titles,
        });
        next();
      });
    };
    const finish = () => {
      const done = jobs.find((j) => j.id === id);
      setStatus({ kind: "waiting_for_disc", tray_open: true }, { ...at, state: "empty_open", disc_label: "" });
      // The match was called wrong while it copied: it waits to be named.
      if (done?.doubted) {
        patchJob(id, { state: "needs_review", review: "not_confident" });
        return;
      }
      patchJob(id, { state: "moving", ripped_at: Math.floor(Date.now() / 1000) });
      setTimeout(() => {
        patchJob(id, { state: "done", target: filedAt(f), finished_at: Math.floor(Date.now() / 1000) });
        emit({
          type: "notice",
          data: { kind: "done", title: `Filed: ${f.title} (${f.year})`, body: "Saved in Movies.", job_id: id },
        });
      }, 2500);
    };

    if (startsLater) {
      after(
        items().filter((item) => item.state === "copying"),
        0.42,
      );
    } else if (filedBefore) {
      const bytes = wantedFromStart.reduce((sum, item) => sum + (item.size_bytes ?? 0), 0);
      pass(bytes, wantedFromStart.length, 0.3, 0.01, () => {
        const now = jobs.find((j) => j.id === id);
        patchJob(id, {
          titles: [
            ...(now?.titles ?? []).map((t) => ({ ...t, file: staged(t.title_id) })),
            // The film, where it was filed before.
            { ...film, file: null, target: filedAt(f) },
          ],
        });
        next();
      });
    } else {
      pass(film.size_bytes, 1, 0.37, 0.004, () => {
        patchJob(id, { titles: [{ ...film, file: staged(0), target: filedAt(f) }] });
        next();
      });
    }
  }

  // The demo's discs, in the order they go in: one named with confidence, one
  // that asks which film it is while it copies, then a short one.
  let demoDiscs = 0;
  function nextDemoDisc() {
    if (status.activity.kind === "working") return;
    const turn = demoDiscs % 3;
    demoDiscs += 1;
    const f = [FILMS.general, FILMS.sintel, FILMS.elephants][turn] ?? FILMS.general;
    playDisc("scanning", turn === 1, f, `demo-${demoDiscs}`);
  }

  /** The last key TMDB accepted when checked before saving. */
  let testedKey: string | null = null;
  /** TMDB took the key saved: the refusal is over, and what missed its lookup is looked up again. */
  function keyAccepted() {
    status = { ...status, tmdb_key_refused: false, tmdb_key_unchecked: false };
    emit({ type: "status", data: status });
    setTimeout(() => void lookUpMissed(), 800);
  }

  /** Look up again the rips that missed their lookup (or just `only`): Sherlock Jr. and Cosmos Laundromat are filed, any other still wants a look. */
  function lookUpMissed(only?: string[]) {
    const known: Record<string, Film> = { "k-sherlock": FILMS.sherlock, "k-cosmos": FILMS.cosmos };
    const done = { filed: 0, waiting: 0, missed: 0, left: 0, unfinished: 0, first_error: null };
    for (const j of jobs) {
      if (j.state !== "needs_review" || (j.review !== "lookup_failed" && j.review !== "tmdb_refused")) continue;
      if (only && !only.includes(j.id)) continue;
      const f = known[j.id];
      if (f) {
        patchJob(j.id, { state: "moving", review: null, choice: choice(f), target: filedAt(f) });
        setTimeout(() => patchJob(j.id, { state: "done", finished_at: Math.round(Date.now() / 1000) }), 1200);
        done.filed += 1;
      } else {
        patchJob(j.id, { review: "no_match" });
        done.waiting += 1;
      }
    }
    return done;
  }

  switch (scene) {
    case "demo":
      setTimeout(nextDemoDisc, 2500);
      break;
    case "ripping":
    case "scanning":
    case "identifying":
      setTimeout(() => playDisc(scene), 0);
      break;
    case "bluray":
      // The Blu-ray of a film already filed from its DVD, copying while it asks which to keep.
      setTimeout(() => {
        playDisc("ripping", false, FILMS.goldrush);
        patchJob("live-disc", {
          label: "THE_GOLD_RUSH",
          in_the_way: {
            path: filedAt(FILMS.goldrush),
            filed: { height: 576, size_bytes: 4_600_000_000, duration_secs: 91 * 60 },
            rip: { height: 1080, size_bytes: 21_400_000_000, duration_secs: 95 * 60 },
          },
        });
      }, 0);
      break;
    case "cuts":
      // A film copying whose disc also holds another cut and bonus features, offered meanwhile.
      setTimeout(() => playCuts("live-disc", { ...inDrive, disc_label: "PHANTOM_OPERA" }), 0);
      break;
    case "drivescuts": {
      // The same with two drives, each ripping: the offer opens inside its drive's row.
      const lg = { index: 1, name: "LG WH16NS40", state: "empty_open" as const, disc_label: "" };
      status.drives = [
        { drive: { ...inDrive, index: 0 }, activity: { kind: "waiting_for_disc", tray_open: true } },
        { drive: lg, activity: { kind: "waiting_for_disc", tray_open: true } },
      ];
      setTimeout(() => {
        playCuts("live-disc", { ...inDrive, index: 0, disc_label: "PHANTOM_OPERA" });
        playDisc("ripping", false, FILMS.goldrush, "live-disc-2", { ...lg, state: "inserted", disc_label: "THE_GOLD_RUSH" });
      }, 0);
      break;
    }
    case "naming":
      // A disc RoxTheRipper couldn't name, copying while it asks.
      setTimeout(() => playDisc("ripping", true), 0);
      break;
    case "episodes":
    case "extras": {
      // Episodes it couldn't place, copying: the season and disc number can be given now.
      // Or what it took for episodes: a film's two featurettes, the film itself left out.
      const extras = scene === "extras";
      setTimeout(() => {
        putJob({
          ...job("episodes", 0, {
            state: "ripping",
            kind: "tv",
            main_title: null,
            label: extras ? "THE_GENERAL" : "LONE_RANGER",
            disc_name: extras ? "The General" : "The Lone Ranger",
            titles: (extras ? [2, 6] : [0, 1, 2, 3]).map((i) => ({
              title_id: i,
              duration_secs: (extras ? 2500 : 1500) + i * 7,
              size_bytes: 1_300_000_000,
              file: null,
            })),
            left_behind_secs: extras ? 79 * 60 : null,
            tv: {
              candidates: extras ? [] : [{ series: { id: 31179, name: "The Lone Ranger", year: 1949 }, title_score: 1 }],
              season: null,
              assignments: [],
              doubts: [extras ? "no_series" : "season_unknown"],
            },
          }),
          created_at: NOW,
        });
        setStatus({ kind: "working", job_id: "episodes" }, inDrive);
        emit({
          type: "progress",
          data: {
            job_id: "episodes",
            stage: "rip",
            task: "Saving to MKV file",
            fraction: 0.37,
            title_index: extras ? 1 : 2,
            title_count: extras ? 2 : 4,
            eta_secs: 1100,
            elapsed_secs: 640,
            phase_fraction: 0.37,
            phase_number: 3,
          },
        });
      }, 0);
      break;
    }
    case "tvstop": {
      // A TV disc placed by itself, copying its fifth of six episodes: stopping can keep the four done.
      const folder = `${settings.shows_dir}/The Lone Ranger (1949) [tmdbid-31179]/Season 01`;
      // `&onerun`: all six copied in one run, which counts none as copied until it ends.
      const oneRun = new URLSearchParams(window.location.search).has("onerun");
      setTimeout(() => {
        putJob({
          ...job("tvstop", 0, {
            state: "ripping",
            kind: "tv",
            main_title: null,
            doubted: new URLSearchParams(window.location.search).has("doubted"),
            label: "LONE_RANGER_S1_D1",
            disc_name: "The Lone Ranger",
            note: "The Lone Ranger (1949), season 1",
            titles: [0, 1, 2, 3, 4, 5].map((i) => ({
              title_id: i,
              duration_secs: 1340 + i * 11,
              size_bytes: 1_150_000_000,
              file: null,
              target: `${folder}/The Lone Ranger (1949) S01E0${i + 1}.mkv`,
            })),
            tv: {
              // The search found other series by the name, but the guess was clear: only its own is shown.
        candidates: [
          { series: { id: 31179, name: "The Lone Ranger", year: 1949 }, title_score: 1 },
          { series: { id: 2446, name: "The Lone Ranger", year: 1966 }, title_score: 1 },
          { series: { id: 61712, name: "The Legend of the Lone Ranger", year: 1981 }, title_score: 0.71 },
        ],
              season: 1,
              assignments: [0, 1, 2, 3, 4, 5].map((i) => ({ title_id: i, episode: i + 1, last_episode: null, episode_name: null })),
              doubts: [],
            },
          }),
          created_at: NOW,
        });
        setStatus({ kind: "working", job_id: "tvstop" }, { ...inDrive, disc_label: "LONE_RANGER_S1_D1" });
        emit({
          type: "progress",
          data: {
            job_id: "tvstop",
            stage: "rip",
            task: "Saving to MKV file",
            fraction: 0.71,
            title_index: oneRun ? 1 : 5,
            title_count: oneRun ? 1 : 6,
            eta_secs: 620,
            elapsed_secs: 1510,
            phase_fraction: 0.42,
            phase_number: 3,
            titles_copied: oneRun ? 0 : 4,
            copying_all: oneRun,
            read_errors: new URLSearchParams(window.location.search).has("scratched") ? 7 : 0,
          },
        });
      }, 0);
      break;
    }
    case "scratched": {
      // A film copying from a scratched disc: the count of read errors goes up while it retries.
      const stuck = new URLSearchParams(window.location.search).has("stuck");
      // `&next`: the first of three titles is copied, and MakeMKV is unlocking the disc for the second.
      const next = new URLSearchParams(window.location.search).has("next");
      const f = FILMS.sherlock;
      setTimeout(() => {
        putJob({
          ...job("scratched", 0, {
            state: "ripping",
            label: "SHERLOCK_JR",
            disc_name: f.title,
            choice: choice(f),
            target: filedAt(f),
            titles: [{ title_id: 0, duration_secs: f.runtime * 60, size_bytes: 2_300_000_000, file: null, target: filedAt(f) }],
          }),
          created_at: NOW,
        });
        setStatus({ kind: "working", job_id: "scratched" }, { ...inDrive, disc_label: "SHERLOCK_JR" });
        let errors = 6;
        const tell = () =>
          emit({
            type: "progress",
            data: {
              job_id: "scratched",
              stage: "rip",
              task: next ? "Decrypting data" : "Saving to MKV file",
              fraction: next ? null : 0.23,
              title_index: next ? 2 : 1,
              title_count: next ? 3 : 1,
              eta_secs: stuck || next ? null : 1900,
              elapsed_secs: 610,
              active_secs: 420,
              phase_fraction: 0.23,
              phase_number: 3,
              bytes_per_sec: stuck ? null : 410_000,
              bytes_done: 529_000_000,
              bytes_total: 2_300_000_000,
              read_errors: errors,
              no_progress_secs: stuck && !next ? 120 : null,
            },
          });
        tell();
        if (next) return;
        setInterval(() => {
          errors += 1;
          tell();
        }, 1500);
      }, 0);
      break;
    }
    case "unlocking":
      // A disc whose keys take MakeMKV minutes to work out: it stays here.
      setTimeout(() => {
        putJob({ ...job("unlocking", 0, { state: "scanning", label: "DODGEBALL", titles: [] }), created_at: NOW });
        setStatus({ kind: "working", job_id: "unlocking" }, inDrive);
        emit({
          type: "progress",
          data: {
            job_id: "unlocking",
            stage: "scan",
            task: "Decrypting data",
            fraction: null,
            title_index: 1,
            title_count: 1,
            eta_secs: null,
            elapsed_secs: 45,
            phase_fraction: 1,
            phase_number: 2,
          },
        });
      }, 0);
      break;
    case "wholedisc":
      // "Unlock each DVD once": the whole disc being copied before it is read.
      setTimeout(() => {
        putJob({ ...job("wholedisc", 0, { state: "scanning", label: "DODGEBALL", titles: [] }), created_at: NOW });
        setStatus({ kind: "working", job_id: "wholedisc" }, inDrive);
        emit({
          type: "progress",
          data: {
            job_id: "wholedisc",
            stage: "rip",
            task: "Saving to backup",
            fraction: 0.38,
            title_index: 1,
            title_count: 1,
            eta_secs: 1260,
            elapsed_secs: 1380,
            active_secs: 780,
            bytes_per_sec: 3_300_000,
            bytes_done: 2_640_000_000,
            bytes_total: 6_950_000_000,
          },
        });
      }, 0);
      break;
    case "unsure":
      setTimeout(() => playDisc("ripping", true), 0);
      break;
    case "drives":
      status.drives = [
        { drive: { ...inDrive, index: 0 }, activity: { kind: "working", job_id: "live-disc" } },
        {
          drive: { index: 1, name: "LG WH16NS40", state: "inserted", disc_label: "THE_GENERAL" },
          activity: { kind: "disc_finished", job_id: "h-general" },
        },
        {
          drive: { index: 2, name: "Pioneer BDR-XD08", state: "empty_open", disc_label: "" },
          activity: { kind: "waiting_for_disc", tray_open: true },
        },
      ];
      jobs = jobs.map((j) => (j.id === "h-general" ? { ...j, drive: 1 } : j));
      setTimeout(() => playDisc("ripping", false, FILMS.goldrush), 0);
      break;
    case "drives2":
    case "drives4":
    case "drivessame":
    case "drivespaused":
    case "drivesnaming": {
      // Several drives in other mixes: two, four, two of one model, all paused,
      // and one whose disc needs naming while it copies.
      const lg = { index: 1, name: scene === "drivessame" ? DRIVE.name : "LG WH16NS40", state: "empty_open" as const, disc_label: "" };
      const pioneer = { index: 2, name: "Pioneer BDR-XD08", state: "inserted" as const, disc_label: "SAFETY_LAST" };
      const hp = { index: 3, name: "hp DVD-RAM GH80N", state: "empty_closed" as const, disc_label: "" };
      jobs = jobs.map((j) => (j.id === "h-general" ? { ...j, drive: 1 } : j.id === FAILED ? { ...j, drive: 2, created_at: NOW - 9 * 60 } : j));
      status.drives = [
        { drive: { ...inDrive, index: 0 }, activity: { kind: "waiting_for_disc", tray_open: true } },
        { drive: lg, activity: { kind: "waiting_for_disc", tray_open: true } },
        ...(scene === "drives4"
          ? [
              { drive: pioneer, activity: { kind: "disc_finished" as const, job_id: FAILED } },
              { drive: hp, activity: { kind: "waiting_for_disc" as const, tray_open: false } },
            ]
          : []),
      ];
      if (scene === "drivespaused") {
        status.drives = status.drives.map((slot, at) =>
          at === 0 ? { ...slot, drive: { ...slot.drive, state: "inserted", disc_label: "THE_GENERAL" } } : slot,
        );
        status.paused = true;
        status.activity = { kind: "paused" };
        status.drive = null;
        break;
      }
      setTimeout(() => {
        playDisc("ripping", scene === "drivesnaming", undefined, "live-disc", { ...inDrive, index: 0 });
        if (scene !== "drivesnaming") playDisc("scanning", false, FILMS.elephants, "live-disc-2", { ...lg, state: "inserted", disc_label: "ELEPHANTS_DREAM" });
      }, 0);
      break;
    }
    case "failed":
      // A disc that could not be ripped, still in the drive.
      jobs = jobs.map((j) => (j.id === FAILED ? { ...j, created_at: NOW - 4 * 60 } : j));
      status.activity = { kind: "disc_finished", job_id: FAILED };
      status.drive = inDrive;
      break;
    case "reviewin":
      // A disc ripped but not named, still in the drive.
      status.activity = { kind: "disc_finished", job_id: "r-sintel" };
      status.drive = inDrive;
      break;
    case "chosenmakemkv":
      // The copy chosen in Settings was on a disk that has gone.
      makemkvFound = false;
      settings = { ...settings, makemkvcon_path: "/Volumes/Tools/MakeMKV.app/Contents/MacOS/makemkvcon" };
      status.activity = { kind: "blocked", blocker: "makemkv_chosen_unusable" };
      status.drive = null;
      break;
    case "chosenmakemkvbroken":
      // The copy chosen in Settings is still there, but an update broke it and it won't start:
      // only the drive loop's try finds that out. Setup and Settings say what the Rip screen says.
      settings = { ...settings, makemkvcon_path: "/Applications/MakeMKV.app/Contents/MacOS/makemkvcon" };
      status.activity = { kind: "blocked", blocker: "makemkv_chosen_unusable" };
      status.drive = null;
      break;
    case "nomakemkv":
      makemkvFound = false;
      settings = { ...settings, setup_done: false, tmdb_credential: null };
      status.activity = { kind: "blocked", blocker: "makemkv_missing" };
      status.drive = null;
      break;
    case "finished":
      status.activity = { kind: "disc_finished", job_id: "h-general" };
      status.drive = inDrive;
      break;
    case "partfiled": {
      // The film went into the library, then its longer cut failed to follow it.
      const film = filedAt(FILMS.goldrush);
      jobs = jobs.map((j) =>
        j.id === "w-goldrush"
          ? {
              ...j,
              state: "failed",
              note: null,
              error: `Couldn't copy into ${MOVIES}: there isn't enough free space on that disk.`,
              finished_at: NOW - 6 * HOUR + 1800,
              titles: [
                { title_id: 0, duration_secs: 170 * 60, size_bytes: 8_800_000_000, file: null, target: film },
                {
                  title_id: 1,
                  duration_secs: 182 * 60,
                  size_bytes: 9_400_000_000,
                  file: `${STAGING}/w-goldrush/title_t01.mkv`,
                  target: film.replace(/\.mkv$/, " - Longer Cut.mkv"),
                },
              ],
            }
          : j,
      );
      break;
    }
    case "filingdisc":
    case "waitingdisc":
    case "stoppeddisc":
    case "filefailed": {
      // A disc copied but not filed, still in the drive: being filed, waiting
      // for the library, filing stopped, or filing failed with the copy safe.
      const state = ({ filingdisc: "moving", waitingdisc: "waiting_for_library", stoppeddisc: "filing_stopped", filefailed: "failed" } as const)[scene];
      // `&unnamed`: its film was never named, so there is nothing to file it as yet.
      const unnamed = new URLSearchParams(window.location.search).has("unnamed");
      jobs = jobs.map((j) =>
        j.id === "w-goldrush"
          ? {
              ...j,
              state,
              choice: unnamed ? null : j.choice,
              created_at: NOW - 30 * 60,
              note: state === "waiting_for_library" ? j.note : null,
              error: state === "failed" ? `Couldn't copy into ${MOVIES}: there isn't enough free space on that disk.` : null,
              finished_at: state === "failed" ? NOW - 60 : null,
            }
          : j,
      );
      status.activity = { kind: "disc_finished", job_id: "w-goldrush" };
      status.drive = inDrive;
      copiedSoFar.add("w-goldrush");
      if (state === "moving")
        setTimeout(
          () =>
            emit({
              type: "progress",
              data: { job_id: "w-goldrush", stage: "move", task: "", fraction: 0.42, title_index: 1, title_count: 1, eta_secs: 95, bytes_done: 2_480_000_000, bytes_per_sec: 36_000_000, active_secs: 69 },
            }),
          300,
        );
      break;
    }
    case "filing":
      // A film part-way into the library, to show it can be paused, skipped or stopped.
      jobs = jobs.map((j) => (j.id === "w-goldrush" ? { ...j, state: "moving", note: null } : j));
      status.filing_now = ["w-goldrush"];
      copiedSoFar.add("w-goldrush");
      setTimeout(
        () =>
          emit({
            type: "progress",
            data: {
              job_id: "w-goldrush",
              stage: "move",
              task: "",
              fraction: 0.42,
              title_index: 1,
              title_count: 1,
              // Copied over the network, so the speed and time left show.
              eta_secs: 95,
              bytes_done: 2_480_000_000,
              bytes_per_sec: 36_000_000,
              active_secs: 69,
            },
          }),
        300,
      );
      break;
    case "filingmany": {
      // Several rips going into the library at once, and two still queued.
      // Oldest first, as they go: the three oldest are being copied.
      const ids = ["f-dvd", "w-goldrush", "r-phantom", "r-sintel", "h-general"];
      jobs = jobs.map((j) =>
        ids.includes(j.id)
          ? {
              ...j,
              state: "moving",
              review: null,
              note: null,
              error: null,
              finished_at: null,
              choice: j.choice ?? choice(j.id === "r-phantom" ? FILMS.phantom : FILMS.sintel),
            }
          : j,
      );
      status.filing_now = ids.slice(0, 3);
      ids.slice(0, 3).forEach((id) => copiedSoFar.add(id));
      setTimeout(
        () =>
          [0.71, 0.34, 0.08].forEach((fraction, at) =>
            emit({
              type: "progress",
              data: {
                job_id: ids[at]!,
                stage: "move",
                task: "",
                fraction,
                title_index: 1,
                title_count: 1,
                eta_secs: [40, 160, 410][at]!,
                bytes_done: Math.round(fraction * 5_900_000_000),
                bytes_per_sec: [31_000_000, 22_000_000, 12_500_000][at]!,
                active_secs: [130, 90, 40][at]!,
              },
            }),
          ),
        300,
      );
      break;
    }
    case "paused":
      status.paused = true;
      status.activity = { kind: "paused" };
      status.drive = null;
      break;
    case "nodrive":
      status.activity = { kind: "no_drive" };
      status.drive = null;
      break;
    case "closed":
      status.activity = { kind: "waiting_for_disc", tray_open: false };
      status.drive = { ...DRIVE, state: "empty_closed" };
      break;
    case "loading":
      status.activity = { kind: "disc_loading" };
      status.drive = { ...DRIVE, state: "loading" };
      break;
    case "expired":
      status.activity = { kind: "blocked", blocker: "makemkv_expired" };
      status.drive = null;
      break;
    case "keyexpired":
      status.activity = { kind: "blocked", blocker: "makemkv_key_expired" };
      status.makemkv_key_expired = true;
      status.drive = null;
      break;
    case "keylapsed":
      status.makemkv_key_expired = true;
      break;
    case "trouble":
      status.activity = {
        kind: "trouble",
        // As the app words it now: a sentence, ending in a full stop.
        message: "MakeMKV made no progress for 1 minute, so it was stopped.",
      };
      status.drive = null;
      break;
    case "offline":
      settings = { ...settings, movies_dir: "/Volumes/media/films", shows_dir: "/Volumes/media/tv-shows" };
      moviesReady = showsReady = false;
      break;
    case "setup":
    case "setuptv":
    case "setupoffline":
    case "setupsplit":
    case "setupshare":
    case "setupunmarked":
      settings = { ...settings, setup_done: false, tmdb_credential: null };
      if (scene === "setupoffline") {
        settings = { ...settings, movies_dir: "/Volumes/media/films", shows_dir: "/Volumes/media/tv-shows" };
      }
      if (scene === "setupsplit") {
        settings = { ...settings, movies_dir: "/Volumes/media/films", shows_dir: "/Volumes/backup/tv" };
      }
      if (scene === "setupshare") {
        settings = { ...settings, movies_dir: "/Volumes/Movies", shows_dir: "/Users/me/Movies/Shows" };
      }
      if (scene === "setupunmarked") {
        settings = { ...settings, movies_dir: "/Users/me/Media/Films", shows_dir: "/Users/me/Media/Television" };
      }
      moviesReady = scene === "setupshare" || scene === "setupunmarked";
      showsReady = false;
      autoplayIgnored = false;
      status.activity = { kind: "blocked", blocker: "setup_incomplete" };
      status.drive = null;
      break;
  }

  // `&hold=one` with `filing` or `filingmany`: the last rip being copied was paused by you, keeping how far
  // it got. `&hold=all`: all filing is paused.
  const hold = new URLSearchParams(window.location.search).get("hold");
  if ((scene === "filing" || scene === "filingmany") && hold) {
    if (hold === "all") status.filing_paused = true;
    const last = status.filing_now?.at(-1);
    if (hold === "one" && last) jobs = jobs.map((j) => (j.id === last ? { ...j, filing_paused: true } : j));
  }
  syncFiling(false);

  // In `setupoffline` and `setupsplit`, the shares the library folders are on,
  // until Reconnect brings them back: in `setupsplit`, only the films one comes back.
  const awayShares = scene === "setupoffline" || scene === "offline" ? ["/Volumes/media/"] : scene === "setupsplit" ? ["/Volumes/media/", "/Volumes/backup/"] : [];
  const sharesBack = new Set<string>();
  const notConnected = (path: string) => awayShares.some((share) => path.startsWith(share) && !sharesBack.has(share));
  // In `setupunmarked`, the TV folder in settings is there, but wasn't chosen in the app.
  const showsCode = () =>
    notConnected(settings.shows_dir)
      ? "not_connected"
      : scene === "setupunmarked" && settings.shows_dir === "/Users/me/Media/Television"
        ? "unmarked"
        : "not_found";
  const preflight = (): Preflight => {
    const hasKey = Boolean(settings.tmdb_credential);
    const checks: Preflight["checks"] = [
      {
        id: "makemkv",
        status: makemkvFound ? "ok" : "action",
        code: makemkvFound ? "found" : "not_found",
        path: settings.makemkvcon_path ?? (makemkvFound ? "/Applications/MakeMKV.app/Contents/MacOS/makemkvcon" : null),
        required: true,
      },
      {
        id: "tmdb",
        status: hasKey ? "ok" : "action",
        code: hasKey ? "set" : "not_set",
        path: null,
        required: true,
      },
      {
        id: "movies",
        status: moviesReady ? "ok" : "action",
        code: moviesReady ? "ready" : notConnected(settings.movies_dir) ? "not_connected" : "not_found",
        path: settings.movies_dir,
        required: true,
      },
      {
        id: "shows",
        status: showsReady ? "ok" : "action",
        code: showsReady ? "ready" : showsCode(),
        path: settings.shows_dir,
        required: true,
      },
      {
        id: "staging",
        status: "ok",
        code: "will_create",
        path: settings.staging_dir,
        required: true,
        room: stagingRoomFor(new URLSearchParams(window.location.search).get("room")),
      },
      {
        id: "autoplay",
        status: autoplayIgnored ? "ok" : "warning",
        code: autoplayIgnored ? "ignored" : "not_ignored",
        path: null,
        required: false,
      },
    ];
    return { checks, ready: checks.every((c) => !c.required || c.status === "ok") };
  };

  const afterSettings = () => {
    const blocked = status.activity.kind === "blocked";
    if (settings.setup_done && blocked) {
      setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
    }
  };

  const organise = (dir: string): OrganisePlan => {
    const row = (
      source: string,
      proposalStatus: OrganisePlan["proposals"][number]["status"],
      f: Film | null,
      note: string | null = null,
    ) => ({
      source: `${dir}/${source}`,
      target: f ? filedAt(f) : null,
      status: proposalStatus,
      candidates: f ? [candidate(f, 0.9, 1)] : [],
      note,
      size_bytes: f ? 5_100_000_000 : 380_000_000,
      duration_secs: f ? f.runtime * 60 - 220 : 1290,
      embedded_title: null,
    });
    const ranger = (n: number) => ({
      ...row(`LONE_RANGER_S2_D1/title_t0${n - 1}.mkv`, "ready" as const, null),
      target: `${settings.shows_dir}/The Lone Ranger (1949) [tmdbid-31179]/Season 02/The Lone Ranger (1949) S02E0${n}.mkv`,
      tv: {
        series: { id: 31179, name: "The Lone Ranger", year: 1949, poster_path: posters.loneranger },
        season: 2,
        episode: n,
        last_episode: null,
        doubts: [],
      },
    });
    return {
      root: dir,
      movies_root: settings.movies_dir,
      shows_root: settings.shows_dir,
      proposals: [
        row("GOLD_RUSH/title_t00.mkv", "ready", FILMS.goldrush),
        row("Sherlock Jr (1924).mkv", "ready", FILMS.sherlock),
        row("SAFETY_LAST/title_t00.mkv", "ready", FILMS.safety),
        row("SINTEL_SE/title_t00.mkv", "needs_choice", FILMS.sintel, "not certain enough to file without a check"),
        row("PHANTOM_OPERA/title_t00.mkv", "needs_choice", FILMS.phantom, "this folder holds 2 feature-length titles, usually two cuts of the film: say yes to the one to file; the others stay where they are"),
        row("PHANTOM_OPERA/title_t01.mkv", "needs_choice", null, "another feature-length title from the same disc; it stays where it is unless you say what it is"),
        row("Cosmos Laundromat.mkv", "conflict", FILMS.cosmos, "a file is already at the destination"),
        ranger(1),
        ranger(2),
        ...(tidyLibrary
          ? []
          : [
              // An episode the library already has: renaming it keeps S02E03, so it stays in the way.
              { ...ranger(3), status: "conflict" as const, note: "a file is already at the destination" },
              // Another file here going to the same episode, with nothing in the library: a new name clears it.
              {
                ...ranger(2),
                source: row("LONE_RANGER_S2_D2/title_t00.mkv", "ready", null).source,
                status: "conflict" as const,
                note: "another file in this folder is already going there",
              },
              // A TV disc with nothing to go on: name one episode and the rest can be numbered on from it.
              ...[0, 1, 2].map((n) =>
                row(`DISC_3/title_t0${n}.mkv`, "unmatched", null, "the name says nothing about the content"),
              ),
              row("DVD_VIDEO/title_t00.mkv", "unmatched", null, "the name says nothing about the content"),
            ]),
        row("holiday-2009.mkv", "unmatched", null, "34 minutes long: too short to be a film, so it may be an episode or an extra"),
        row("GOLD_RUSH/title_t01.mkv", "skipped", null, "bonus material; left in place"),
        row("GOLD_RUSH/title_t02.mkv", "skipped", null, "bonus material; left in place"),
        row("half-a-rip/title_t00.mkv", "unreadable", null, "no running time is recorded; the rip was probably interrupted"),
        row("Movies/The General (1926)/The General (1926).mkv", "organised", null),
        row("Movies/Big Buck Bunny (2008)/Big Buck Bunny (2008).mkv", "organised", null),
      ],
    };
  };

  return {
    subscribe(onEvent) {
      const boot = new URLSearchParams(window.location.search).get("boot");
      if (boot === "fail" && performance.now() < 3000) {
        return Promise.reject(new Error("The app's list of rips couldn't be read (a test failure from ?boot=fail)."));
      }
      listeners.add(onEvent);
      return later({ status, jobs }, boot === "slow" ? 20_000 : 120);
    },
    getSettings: () => later(settings),
    saveSettings(patch) {
      const next = { ...settings, ...patch } as Settings;
      const newKey = next.tmdb_credential?.trim() || null;
      const keyChanged = newKey !== settings.tmdb_credential;
      settings = { ...next, tmdb_credential: newKey };
      afterSettings();
      if (keyChanged && newKey === testedKey) keyAccepted();
      else if (keyChanged && newKey == null) {
        // No key, so no refusal to speak of.
        status = { ...status, tmdb_key_refused: false, tmdb_key_unchecked: false };
        emit({ type: "status", data: status });
      } else if (keyChanged && status.tmdb_key_refused) {
        // Saved without TMDB checking it: what the old key was refused for still waits.
        status = { ...status, tmdb_key_refused: false, tmdb_key_unchecked: true };
        emit({ type: "status", data: status });
      }
      return later(settings);
    },
    preflight: () => later(preflight()),
    testTmdb(credential) {
      if (credential.includes("bad")) return new Promise((_, reject) => setTimeout(() => reject("TMDB rejected the API key"), 500));
      if (credential.includes("offline"))
        return new Promise((_, reject) => setTimeout(() => reject("could not reach TMDB: no connection"), 500));
      testedKey = credential.trim();
      if (testedKey === settings.tmdb_credential) keyAccepted();
      return later(undefined, 500);
    },
    testJellyfin(url, apiKey) {
      return !/^https?:\/\//.test(url.trim())
        ? Promise.reject("the address must start with http:// or https://")
        : apiKey.includes("bad")
          ? new Promise((_, reject) => setTimeout(() => reject("the server refused the key"), 500))
          : later("Living Room", 500);
    },
    testPlex: () => later("Attic", 500),
    plexSignIn() {
      plexPolls = 0;
      return later({ pin_id: 1, url: "https://app.plex.tv/auth#?clientID=mock&code=mock" }, 300);
    },
    // Approved on the third ask, as if the user took a few seconds.
    plexSignInResult() {
      plexPolls += 1;
      return later(
        plexPolls < 3
          ? null
          : [
              { name: "Attic", url: "http://192.168.1.10:32400", token: "mock-token" },
              { name: "Holiday cottage", url: null, token: "mock-token-2" },
            ],
        300,
      );
    },
    testWebhook(url) {
      return /^https?:\/\//.test(url.trim())
        ? later(undefined, 400)
        : Promise.reject("the address must start with http:// or https://");
    },
    useShowsFolder(path) {
      if (notConnected(path)) return Promise.reject("the disk or network share this folder is on (/Volumes/media) isn't connected; connect it and try again");
      showsReady = true;
      settings = { ...settings, shows_dir: path };
      return later(settings);
    },
    useMakemkv(path) {
      if (path == null) {
        settings = { ...settings, makemkvcon_path: null };
        makemkvFound = true;
      } else {
        const inside = path.endsWith(".app") ? `${path}/Contents/MacOS/makemkvcon` : path;
        if (!/\/makemkvcon(64\.exe|\.exe)?$/i.test(inside)) {
          return Promise.reject("That isn't MakeMKV. Choose MakeMKV.app, or the makemkvcon program inside it.");
        }
        settings = { ...settings, makemkvcon_path: inside };
        makemkvFound = true;
      }
      if (status.activity.kind === "blocked" && status.activity.blocker.startsWith("makemkv_")) {
        setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
      }
      return later(settings);
    },
    useMoviesFolder(path) {
      if (notConnected(path)) return Promise.reject("the disk or network share this folder is on (/Volumes/media) isn't connected; connect it and try again");
      moviesReady = true;
      // As the app does: the shows folder is left alone, and offered separately.
      settings = { ...settings, movies_dir: path };
      return later(settings);
    },
    suggestShowsFolder(path) {
      const parent = path.replace(/\/[^/]*$/, "");
      if (notConnected(parent + "/")) return later(null);
      // A films folder that is a whole share: nothing beside it is a folder.
      if (["/Volumes", "/mnt", "/media"].includes(parent)) return later({ kind: "choose" as const });
      return later(
        scene === "setuptv"
          ? { kind: "folder" as const, path: `${parent}/TV`, exists: true }
          : { kind: "folder" as const, path: `${parent}/Shows`, exists: false },
      );
    },
    disableAutoplay() {
      autoplayIgnored = true;
      return later(undefined, 400);
    },
    async installMakemkv(onStep) {
      onStep({ step: "finding_release" });
      await later(undefined, 700);
      const total = 43_904_499;
      for (let done = 0; done < total; done += 2_500_000) {
        onStep({ step: "downloading", done, total });
        await later(undefined, 120);
      }
      onStep({ step: "checking" });
      await later(undefined, 600);
      onStep({ step: "installing" });
      await later(undefined, 1200);
      makemkvFound = true;
      const path = "/Applications/MakeMKV.app/Contents/MacOS/makemkvcon";
      onStep({ step: "done", path, version: "2.0.0" });
      return path;
    },
    registerMakemkv(key) {
      if (key.includes("bad")) {
        return new Promise((_, reject) => setTimeout(() => reject("MakeMKV did not accept the key. MakeMKV said: Key not found or invalid."), 600));
      }
      return later(undefined, 600).then(() => {
        status = { ...status, makemkv_key_expired: false, makemkv_has_key: true };
        if (status.activity.kind === "blocked" && status.activity.blocker.startsWith("makemkv_")) {
          setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
        } else {
          emit({ type: "status", data: status });
        }
      });
    },
    doubtMatch(jobId, doubted) {
      patchJob(jobId, { doubted });
      return later(undefined);
    },
    chooseDuringRip(jobId, picked, keepForNextDisc) {
      patchJob(jobId, {
        choice: picked,
        chosen_during_rip: picked != null,
        keep_for_next_disc: picked != null && keepForNextDisc,
        ...(picked ? { on_the_box: null } : {}),
      });
      return later(undefined);
    },
    setPaused(paused) {
      status = { ...status, paused };
      const slots = status.drives ?? [];
      if (slots.length > 1) {
        // Each drive keeps its row; what changes is whether anything holds them all.
        const busy = slots.find((slot) => slot.activity.kind === "working");
        status = busy
          ? { ...status, activity: busy.activity, drive: busy.drive }
          : paused
            ? { ...status, activity: { kind: "paused" }, drive: null }
            : { ...status, activity: slots[0]!.activity, drive: slots[0]!.drive };
        emit({ type: "status", data: status });
      } else if (status.activity.kind !== "working") {
        setStatus(
          paused ? { kind: "paused" } : { kind: "waiting_for_disc", tray_open: true },
          paused ? null : DRIVE,
        );
      } else {
        emit({ type: "status", data: status });
      }
      return later(undefined);
    },
    cancelRip(jobId) {
      const { activity } = status;
      const id = jobId ?? (activity.kind === "working" ? activity.job_id : undefined);
      const slot = status.drives?.find((s) => s.activity.kind === "working" && s.activity.job_id === id);
      const mine = slot != null || (activity.kind === "working" && activity.job_id === id);
      if (id == null || !mine) return later(undefined);
      // The film is copied and something else is being copied after it: only that stops.
      if (jobs.find((j) => j.id === id)?.also_on_disc?.some((item) => item.state === "copying")) {
        stoppedAfterFilm.add(id);
        return later(undefined);
      }
      patchJob(id, { state: "cancelled", finished_at: NOW });
      setStatus(
        { kind: "waiting_for_disc", tray_open: true },
        slot ? { ...slot.drive, state: "empty_open", disc_label: "" } : DRIVE,
      );
      return later(undefined);
    },
    stopAndKeep(jobId) {
      const current = jobs.find((j) => j.id === jobId);
      if (current?.state !== "ripping" || current.kind !== "tv") return Promise.reject("that rip can't keep what it copied");
      // The mock's TV disc has four of its six episodes copied.
      const copied = current.titles.slice(0, 4);
      const rest = current.titles.slice(4);
      const stem = (t: Job["titles"][number]) => t.target?.replace(/^.*\//, "").replace(/\.mkv$/, "") ?? `title ${t.title_id}`;
      if (current.doubted) {
        // Said to be the wrong episodes while it copied: the kept ones wait in review, unplaced.
        patchJob(jobId, {
          state: "needs_review",
          review: "tv",
          titles: copied.map((t) => ({
            ...t,
            target: null,
            file: `${STAGING}/${jobId}/t0${t.title_id}/title_t0${t.title_id}.mkv`,
          })),
          missing: `You stopped the copy after ${copied.length} of ${current.titles.length} episodes. Not copied: ${rest.map(stem).join(", ")}.`,
          ripped_at: NOW,
        });
        setStatus({ kind: "disc_finished", job_id: jobId }, status.drive);
        return later(undefined);
      }
      patchJob(jobId, {
        state: "moving",
        titles: copied.map((t) => ({ ...t, file: `${STAGING}/${jobId}/t0${t.title_id}/title_t0${t.title_id}.mkv` })),
        missing: `You stopped the copy after ${copied.length} of ${current.titles.length} episodes. Not copied: ${rest.map(stem).join(", ")}.`,
        ripped_at: NOW,
      });
      setStatus({ kind: "disc_finished", job_id: jobId }, status.drive);
      setTimeout(
        () =>
          patchJob(jobId, {
            state: "done",
            target: copied[0]?.target ?? null,
            finished_at: NOW,
            titles: copied.map((t) => ({ ...t, file: null })),
          }),
        2500,
      );
      return later(undefined);
    },
    alsoCopy(jobId, titleIds) {
      const held = jobs.find((j) => j.id === jobId);
      if (!held) return Promise.reject("that disc is no longer in the list");
      if (held.state !== "ripping" || !held.also_on_disc?.length || held.doubted || also.includes("shut")) {
        return later(undefined).then(() =>
          Promise.reject("this disc's copying is over, so nothing more can be added to it"),
        );
      }
      patchJob(jobId, {
        // Only what is still to be decided changes; the rest is under way or done.
        also_on_disc: held.also_on_disc.map((item) =>
          item.state === "offered" || item.state === "wanted"
            ? { ...item, state: titleIds.includes(item.title_id) ? "wanted" : "offered" }
            : item,
        ),
      });
      return later(undefined);
    },
    openTray(drive) {
      const slot = status.drives?.find((s) => s.drive.index === drive);
      const opened = { ...(slot?.drive ?? DRIVE), state: "empty_open" as const, disc_label: "" };
      if (status.paused) {
        // Paused stays paused: the tray opens and nothing else changes.
        if (slot) {
          status = { ...status, drives: status.drives?.map((s) => (s === slot ? { ...s, drive: opened, activity: { kind: "waiting_for_disc", tray_open: true } } : s)) };
          emit({ type: "status", data: status });
        }
        return later(undefined);
      }
      setStatus({ kind: "waiting_for_disc", tray_open: true }, opened);
      return later(undefined);
    },
    ripAgain(drive) {
      const slot = status.drives?.find((s) => s.drive.index === drive);
      if (scene === "demo") nextDemoDisc();
      else if (slot) playDisc("scanning", false, FILMS.sherlock, `live-disc-${Date.now()}`, slot.drive);
      else playDisc("scanning");
      return later(undefined);
    },
    checkAgain() {
      makemkvFound = true;
      return later(undefined);
    },
    identifyAllAgain() {
      if (status.tmdb_key_refused) return new Promise((_, reject) => setTimeout(() => reject("TMDB refused your key; enter a new one in Settings"), 600));
      return new Promise((resolve) =>
        setTimeout(() => {
          // TMDB answered the key not checked before: it works.
          if (status.tmdb_key_unchecked) {
            status = { ...status, tmdb_key_unchecked: false };
            emit({ type: "status", data: status });
          }
          resolve(lookUpMissed());
        }, 900),
      );
    },
    identifyAgain(jobId) {
      const job = jobs.find((j) => j.id === jobId);
      if (job && (job.review === "lookup_failed" || job.review === "tmdb_refused")) {
        if (status.tmdb_key_refused) {
          patchJob(jobId, { review: "tmdb_refused" });
          return new Promise((_, reject) => setTimeout(() => reject("TMDB refused your key; enter a new one in Settings"), 600));
        }
        return later(lookUpMissed([jobId]).filed > 0, 600);
      }
      if (job?.kind !== "tv") return later(false, 600);
      patchJob(jobId, {
        state: "moving",
        review: null,
        note: "The Lone Ranger (1949), season 2",
      });
      setTimeout(() => patchJob(jobId, { state: "done", finished_at: Math.round(Date.now() / 1000) }), 1200);
      return later(true, 600);
    },
    sayWhatTheBoxSays(jobId, said) {
      const job = jobs.find((j) => j.id === jobId);
      if (!job) return Promise.reject("that disc is no longer in the list");
      patchJob(jobId, { on_the_box: said });
      if (job.state === "ripping") patchJob(jobId, { choice: null, chosen_during_rip: false, keep_for_next_disc: false });
      // A disc still ripping is placed when the copy ends; one in review, only as disc 1.
      if (job.state !== "needs_review" || said.disc !== 1) return later(false, 600);
      const series = job.tv?.candidates[0]?.series;
      patchJob(jobId, {
        state: "moving",
        review: null,
        kind: "tv",
        note: `${series?.name ?? "Series"}${series?.year ? ` (${series.year})` : ""}, season ${said.season}`,
      });
      setTimeout(() => patchJob(jobId, { state: "done", finished_at: Math.round(Date.now() / 1000) }), 1200);
      return later(true, 600);
    },
    // `?subtitles=spent` shows the day's downloads used up.
    subtitleAllowance() {
      const spent = new URLSearchParams(window.location.search).get("subtitles") === "spent";
      const allowance: SubtitleAllowance = {
        remaining: spent ? 0 : 3,
        resets_at: Math.round(Date.now() / 1000) + 5 * 3600,
      };
      return later(allowance);
    },
    checkSubtitleAccount() {
      return this.subtitleAllowance();
    },
    // `?subtitles=fail` shows it stopping short.
    placeBySubtitles(jobId, _seriesId, season) {
      const job = jobs.find((j) => j.id === jobId);
      if (!job) return Promise.reject("that disc is no longer in the list");
      const series = job.tv?.candidates[0]?.series;
      const fails = new URLSearchParams(window.location.search).get("subtitles") === "fail";
      const in_season = season ?? 1;
      const count = job.titles.filter((t) => t.file != null).length;
      const steps: SubtitleStep[] = [
        { kind: "reading", title: 1 },
        ...[1, 2, 3, 4].map(
          (episode): SubtitleStep => ({ kind: "comparing", season: in_season, episode, checked: episode, of: 24 }),
        ),
        { kind: "reading", title: count },
        { kind: "checking", season: in_season, episode: 3 + count },
        fails
          ? { kind: "failed", message: `the first title is season ${in_season} episode 4, but the last is not episode ${3 + count}, so the disc is not in order; give each title its episode` }
          : { kind: "filing", season: in_season, first_episode: 4, last_episode: 3 + count },
      ];
      return new Promise<[number, number, number]>((resolve, reject) => {
        steps.forEach((step, index) =>
          setTimeout(() => emit({ type: "subtitles", data: { job_id: jobId, step } }), index * 1100),
        );
        setTimeout(() => {
          if (fails) return reject("the disc is not in order");
          patchJob(jobId, {
            state: "moving",
            review: null,
            kind: "tv",
            note: `${series?.name ?? "Series"}${series?.year ? ` (${series.year})` : ""}, season ${in_season}`,
          });
          setTimeout(() => patchJob(jobId, { state: "done", finished_at: Math.round(Date.now() / 1000) }), 1200);
          resolve([in_season, 4, 3 + count]);
        }, steps.length * 1100);
      });
    },
    resolveReview(jobId, titleId, picked) {
      const current = jobs.find((j) => j.id === jobId);
      if (!current) return Promise.reject("that disc is no longer in the list");
      // As the app does: the titles not chosen are set aside until the film is filed.
      const all = [...current.titles, ...(current.set_aside ?? [])].filter((t) => t.file != null);
      patchJob(jobId, {
        state: "moving",
        review: null,
        kind: "movie",
        choice: picked,
        main_title: titleId,
        titles: all.filter((t) => t.title_id === titleId),
        set_aside: all.filter((t) => t.title_id !== titleId),
      });
      setTimeout(() => {
        const name = `${picked.title}${picked.year ? ` (${picked.year})` : ""} [tmdbid-${picked.tmdb_id}]`;
        patchJob(jobId, {
          state: "done",
          target: `${settings.movies_dir}/${name}/${name}.mkv`,
          finished_at: NOW,
          titles: [],
          set_aside: [],
          // The cut the library had all along.
          ...(scene === "filmclash" && titleId === 1 ? { note: "An identical file was already in the library." } : {}),
        });
      }, 2000);
      return later(undefined);
    },
    episodesAlreadyFiled(_seriesId, season, episodes) {
      return later(
        episodes
          .filter((e) => filedAlready.includes(e.episode))
          .map((e) => ({
            title_id: e.title_id,
            episode: e.episode,
            path: `${settings.shows_dir}/Series/Season ${String(season).padStart(2, "0")}/Series S${String(season).padStart(2, "0")}E${String(e.episode).padStart(2, "0")}.mkv`,
          })),
        300,
      );
    },
    resolveReviewTv(jobId, _seriesId, season, answers, ifFiled) {
      const current = jobs.find((j) => j.id === jobId);
      if (!current) return Promise.reject("that disc is no longer in the list");
      const there = answers.filter((e) => filedAlready.includes(e.episode));
      if (there[0] && !ifFiled) {
        return Promise.reject(`episode ${there[0].episode} is already in the library; nothing was replaced`);
      }
      const episodes = ifFiled === "keep" ? answers.filter((e) => !there.includes(e)) : answers;
      const kept = new Set(episodes.map((e) => e.title_id));
      const series = current.tv?.candidates[0]?.series;
      const name = series ? `${series.name}${series.year ? ` (${series.year})` : ""}` : (current.disc_name ?? "Series");
      patchJob(jobId, {
        state: "moving",
        review: null,
        kind: "tv",
        titles: current.titles.filter((t) => kept.has(t.title_id)),
        note: `${name}, season ${season}`,
      });
      setTimeout(
        () =>
          patchJob(jobId, {
            state: "done",
            target: `${settings.shows_dir}/${name}/Season ${String(season).padStart(2, "0")}`,
            finished_at: NOW,
            titles: [],
          }),
        2000,
      );
      return later(undefined);
    },
    holdForNextDisc(jobId, titleId, picked) {
      const current = jobs.find((j) => j.id === jobId);
      if (!current) return Promise.reject("that disc is no longer in the list");
      patchJob(jobId, {
        state: "awaiting_part",
        review: null,
        kind: "movie",
        choice: picked,
        main_title: titleId,
        titles: current.titles.filter((t) => t.title_id === titleId),
        set_aside: current.titles.filter((t) => t.title_id !== titleId && t.file != null),
      });
      return later(undefined);
    },
    canJoin() {
      return later(new URLSearchParams(window.location.search).get("mkvtoolnix") !== "no");
    },
    joinHeld(jobId, titleId, heldId, fileNow) {
      const part = jobs.find((j) => j.id === jobId)?.titles.find((t) => t.title_id === titleId);
      const held = jobs.find((j) => j.id === heldId);
      if (!part || !held) return Promise.reject("that disc is no longer in the list");
      return new Promise((resolve) =>
        setTimeout(() => {
          patchJob(jobId, {
            state: "done",
            review: null,
            choice: held.choice,
            finished_at: NOW,
            titles: [],
            set_aside: [],
            joined: true,
            joined_onto: heldId,
            note: `Joined onto the earlier disc of ${held.choice?.title ?? "the film"}.`,
          });
          patchJob(heldId, {
            state: fileNow ? "moving" : "awaiting_part",
            discs: Math.max(held.discs ?? 1, 1) + 1,
            // Joined from more than one disc, it can't be filed from another title: those set aside go.
            set_aside: [],
            titles: held.titles.map((t) => ({
              ...t,
              duration_secs: (t.duration_secs ?? 0) + (part.duration_secs ?? 0),
              size_bytes: (t.size_bytes ?? 0) + (part.size_bytes ?? 0),
            })),
          });
          if (fileNow) {
            setTimeout(
              () => patchJob(heldId, { state: "done", finished_at: NOW, titles: [], target: held.choice ? filedAt(FILMS.general) : null }),
              2000,
            );
          }
          resolve(undefined);
        }, 2500),
      );
    },
    inTheWay(jobId) {
      const held = jobs.find((j) => j.id === jobId);
      if (!held || held.kind !== "movie") return later(null);
      if (held.state === "ripping") return later(held.in_the_way ?? null);
      if (held.review !== "conflict" || !held.target) return later(null);
      const rip = held.titles[0];
      // In the `bluray` scene the rip is the sharper copy; elsewhere it is another disc of a DVD set.
      const sharper = scene === "bluray";
      return later({
        path: held.target,
        filed: {
          height: 576,
          size_bytes: sharper ? 4_100_000_000 : 2_500_000_000,
          duration_secs: sharper ? 74 * 60 : 48 * 60 + 30,
        },
        rip: {
          height: sharper ? 1080 : 576,
          size_bytes: rip?.size_bytes ?? null,
          duration_secs: rip?.duration_secs ?? null,
        },
      });
    },
    setIfFiled(jobId, how) {
      const held = jobs.find((j) => j.id === jobId);
      if (!held) return Promise.reject("that disc is no longer in the list");
      if (held.state === "ripping") {
        patchJob(jobId, { if_filed: how });
        return later(undefined);
      }
      if (!how) return Promise.reject("say which copy to keep");
      patchJob(jobId, { state: "moving", review: null, if_filed: how });
      setTimeout(() => {
        const target = held.target ?? "";
        patchJob(jobId, {
          state: "done",
          finished_at: Math.round(Date.now() / 1000),
          titles: held.titles.map((t) => ({ ...t, file: null })),
          target: how === "keep_both" ? target.replace(/\.mkv$/, " - 1080p.mkv") : target,
          note: settledNote(how),
        });
      }, 2500);
      return later(undefined);
    },
    ripAnyway() {
      return later(undefined);
    },
    joinOffer(jobId) {
      const waiting = jobs.find((j) => j.id === jobId);
      if (waiting?.review !== "conflict" || waiting.kind !== "movie" || waiting.titles.length !== 1) {
        return later(null);
      }
      return later({
        film_secs: scene === "bluray" ? 74 * 60 : 48 * 60 + 30,
        part_secs: waiting.titles[0]?.duration_secs ?? null,
        mkvmerge: new URLSearchParams(window.location.search).get("mkvtoolnix") !== "no",
      });
    },
    joinPart(jobId) {
      const waiting = jobs.find((j) => j.id === jobId);
      return new Promise((resolve) =>
        setTimeout(() => {
          patchJob(jobId, {
            state: "done",
            review: null,
            finished_at: NOW,
            titles: [],
            // As the app does: the titles set aside when it was named go with the join.
            set_aside: [],
            joined: true,
            note: "Joined onto the end of the film already in the library.",
            target: waiting?.target ?? null,
          });
          resolve(undefined);
        }, 3000),
      );
    },
    discardJob(jobId) {
      const was = jobs.find((j) => j.id === jobId);
      // As the app does: what is already in the library stays, and the rip is done.
      const filed = was?.titles.find((t) => t.file == null && t.target != null);
      if (was && filed && was.titles.some((t) => t.file != null)) {
        const film = was.kind !== "tv" && filed.title_id === was.main_title;
        patchJob(jobId, {
          state: "done",
          review: null,
          error: null,
          finished_at: NOW,
          target: filed.target,
          titles: was.titles.map((t) => ({ ...t, file: null })),
          set_aside: [],
          note: film
            ? "The film is filed. What else was copied from its disc was discarded."
            : "What was filed stays in your library. The rest of what was copied was discarded.",
        });
        return later(undefined);
      }
      patchJob(jobId, { state: "discarded", review: null, finished_at: NOW, titles: [], set_aside: [] });
      return later(undefined);
    },
    retryJob(jobId) {
      const stopped = jobs.find((j) => j.id === jobId)?.state === "filing_stopped";
      patchJob(jobId, { state: "moving", error: null });
      if (!stopped) setTimeout(() => patchJob(jobId, { state: "waiting_for_library" }), 1500);
      return later(undefined);
    },
    reconnectLibraries() {
      // The share comes back with the folders chosen before on it; in
      // `setupsplit`, the TV folder's share stays away.
      if (scene === "setupoffline" || scene === "offline") moviesReady = showsReady = true;
      if (scene === "setupsplit") moviesReady = true;
      sharesBack.add("/Volumes/media/");
      return later(
        {
          movies: moviesReady && !notConnected(settings.movies_dir),
          shows: showsReady && !notConnected(settings.shows_dir),
        },
        1200,
      );
    },
    stopFiling(jobId) {
      // Anything copied for it is thrown away.
      copiedSoFar.delete(jobId);
      patchJob(jobId, { state: "filing_stopped", filing_paused: false, filing_order: 0 });
      return later(undefined);
    },
    pauseFiling(jobId) {
      const job = jobs.find((j) => j.id === jobId);
      if (job?.state !== "moving" || job.filing_paused) return Promise.reject("that disc has moved on, so nothing was changed");
      patchJob(jobId, { filing_paused: true });
      return later(undefined);
    },
    resumeFiling(jobId) {
      const job = jobs.find((j) => j.id === jobId);
      if (job?.state !== "moving" || !job.filing_paused) return Promise.reject("that disc has moved on, so nothing was changed");
      patchJob(jobId, { filing_paused: false });
      return later(undefined);
    },
    skipFiling(jobId) {
      const moving = jobs.filter((j) => j.state === "moving");
      const job = moving.find((j) => j.id === jobId);
      if (!job || job.filing_paused) return Promise.reject("that disc has moved on, so nothing was changed");
      if (status.filing_now?.includes(jobId)) yielding.add(jobId);
      patchJob(jobId, { filing_order: Math.max(0, ...moving.map((j) => j.filing_order ?? 0)) + 1 });
      return later(undefined);
    },
    fileNext(jobId) {
      const moving = jobs.filter((j) => j.state === "moving");
      if (!moving.some((j) => j.id === jobId) || status.filing_now?.includes(jobId))
        return Promise.reject("that disc has moved on, so nothing was changed");
      patchJob(jobId, { filing_order: Math.min(0, ...moving.map((j) => j.filing_order ?? 0)) - 1 });
      return later(undefined);
    },
    setFilingPaused(paused) {
      status = { ...status, filing_paused: paused };
      emit({ type: "status", data: status });
      syncFiling();
      return later(undefined);
    },
    searchMovies(query) {
      // As the app reads it (`read_film_query`): a pasted TMDB film page, or a title with a year after it.
      const typed = query.trim();
      const withLength = (f: Film) => ({ ...f, runtime_mins: f.runtime });
      const link = /themoviedb\.org\/movie\/(\d+)/.exec(typed);
      if (link) {
        const film = Object.values(FILMS).find((f) => f.id === Number(link[1]));
        return film ? later([withLength(film)], 500) : Promise.reject("could not look it up: TMDB said 404");
      }
      const dated = /^(.+?)[\s,]+[([]?(\d{4})[)\]]?$/.exec(typed);
      const year = dated && Number(dated[2]) >= 1888 && Number(dated[2]) <= 2100 ? Number(dated[2]) : null;
      const q = (year && dated?.[1] ? dated[1] : typed).toLowerCase();
      if (q === "nothing") return later([], 500);
      const found = Object.values(FILMS).filter((f) => f.title.toLowerCase().includes(q) && (year == null || f.year === year));
      return later((found.length > 0 ? found : Object.values(FILMS).slice(0, 4)).map(withLength), 500);
    },
    searchSeries(query) {
      const shows = [
        { id: 7246, name: "Blackadder", year: 1983 },
        { id: 31179, name: "The Lone Ranger", year: 1949 },
        { id: 1972, name: "Black Books", year: 2000 },
      ].map((s) => ({ ...s, original_name: null, popularity: 1, vote_count: 0, poster_path: null, original_language: "en" }));
      const q = query.trim().toLowerCase();
      return later(shows.filter((s) => s.name.toLowerCase().includes(q)), 400);
    },
    seasonEpisodes(seriesId, season, titles) {
      // Blackadder's first series runs 33 minutes an episode, The Lone Ranger's 22, the rest 25; Black Books has three series.
      const listed = (seriesId === 1972 ? season <= 3 : season <= 4) ? 6 : 0;
      const mins = seriesId === 7246 && season === 1 ? 33 : seriesId === 31179 ? 22 : 25;
      const names: Record<number, string[]> = {
        7246: ["The Foretelling", "Born to Be King", "The Archbishop", "The Queen of Spain's Beard", "Witchsmeller Pursuivant", "The Black Seal"],
        1972: ["Cooking the Books", "Manny's First Day", "The Grapes of Wrath", "The Big Lockout", "He's Leaving Home", "Blood"],
      };
      return later(
        titles.map((t) => {
          const numbers = Array.from({ length: (t.last_episode ?? t.episode) - t.episode + 1 }, (_, i) => t.episode + i);
          const inSeason = numbers.filter((n) => n <= listed);
          const listedMins = inSeason.length === numbers.length ? mins * numbers.length : null;
          return {
            title_id: t.title_id,
            names: inSeason.map((n) => names[seriesId]?.[n - 1] ?? `Episode ${n}`),
            listed_mins: listedMins,
            fits:
              listedMins == null || t.duration_secs == null
                ? null
                : Math.abs(t.duration_secs / 60 - listedMins) <= Math.max(3, listedMins * 0.12),
            past_end: inSeason.length < numbers.length,
          };
        }),
        250,
      );
    },
    refileFilm(folder, choice, file) {
      const name = `${choice.title}${choice.year ? ` (${choice.year})` : ""} [tmdbid-${choice.tmdb_id}]`;
      const to = `${settings.movies_dir}/${name}`;
      // A film already in the library has its folder there: a loose copy of it goes in beside it.
      const into_existing = !!file && Object.values(FILMS).some((f) => f.id === choice.tmdb_id);
      return later(
        {
          new_folder: to,
          moved: [{ from: file ?? folder, to: file ? `${to}/${name}.mkv` : to }],
          left: [],
          into_existing,
        },
        700,
      );
    },
    refileShow(folders) {
      return later({ new_folder: folders[0] ?? "", moved: [], left: [], into_existing: false }, 700);
    },
    movieTarget(picked) {
      const name = `${picked.title}${picked.year ? ` (${picked.year})` : ""} [tmdbid-${picked.tmdb_id}]`;
      return later(`${settings.movies_dir}/${name}/${name}.mkv`, 30);
    },
    organisePreview(dir, onStep) {
      const plan = organise(dir);
      const names = plan.proposals.map((p) => p.source);
      previewStopped = false;
      // Opening each file, then asking TMDB about each, a few at a time.
      return new Promise((resolve) => {
        let tick = 0;
        const total = names.length;
        const timer = setInterval(() => {
          if (previewStopped) {
            clearInterval(timer);
            resolve(null);
            return;
          }
          const half = Math.floor(tick / 2);
          if (tick >= total * 2) {
            clearInterval(timer);
            lastPlan = plan;
            resolve(plan);
            return;
          }
          onStep({
            stage: tick < total ? "reading" : "looking_up",
            done: tick < total ? tick : tick - total,
            total,
            name: names[tick < total ? tick : tick - total] ?? names[half] ?? dir,
          });
          tick += 1;
        }, quickOrganise ? 20 : 90);
      });
    },
    organiseCancel() {
      previewStopped = true;
      return later(undefined, 0);
    },
    organiseApply(onStep) {
      const plan = lastPlan;
      if (!plan) return Promise.reject("Read the folder again first: the preview is out of date.");
      const ready = plan.proposals.filter((p) => p.status === "ready");
      lastPlan = null;
      movingNow = "organise";
      // The last one fails, to show what that looks like, unless it is the only one.
      const fails = ready.length > 1 ? ready[ready.length - 1] : undefined;
      const moved = ready.filter((p) => p !== fails);
      const remaining = plan.proposals
        .filter((p) => !moved.includes(p))
        .map((p) => (p === fails ? { ...p, note: "could not be moved: the library folder is not available" } : p));
      return new Promise((resolve) => {
        let done = 0;
        const timer = setInterval(() => {
          const file = ready[done];
          if (!file) {
            clearInterval(timer);
            movingNow = null;
            lastPlan = { ...plan, proposals: remaining };
            if (moved.length > 0) lastOrganise = { files: moved.length, created_unix: Math.round(Date.now() / 1000), root: plan.root };
            resolve({
              journal: `${HOME}/Library/Application Support/rox-the-ripper/journals/1.json`,
              files: ready.map((p) => ({
                source: p.source,
                target: p.target ?? "",
                result:
                  p === fails
                    ? { result: "failed" as const, reason: "the library folder is not available" }
                    : { result: "moved" as const },
              })),
              remaining,
            });
            return;
          }
          const size = file.size_bytes ?? 1;
          onStep({ stage: "moving", done, total: ready.length, name: file.source, bytes_done: size / 2, bytes_total: size });
          done += 1;
        }, organisingParam === "slow" ? 3000 : 350);
      });
    },
    organiseLast: () => later(lastOrganise, 50),
    organiseCorrect(source, correction) {
      const plan = lastPlan;
      const at = plan?.proposals.findIndex((p) => p.source === source) ?? -1;
      if (!plan || at < 0) return Promise.reject("Read the folder again first: the preview is out of date.");
      const row = { ...plan.proposals[at]! };
      const ext = source.match(/\.[^./]+$/)?.[0] ?? "";
      if (correction.kind === "leave") {
        Object.assign(row, { status: "skipped", target: null, note: "you chose to leave this where it is" });
      } else if (correction.kind === "film") {
        const { choice } = correction;
        const name = `${choice.title}${choice.year ? ` (${choice.year})` : ""} [tmdbid-${choice.tmdb_id}]`;
        const known = row.candidates.find((c) => c.movie.id === choice.tmdb_id);
        const movie = {
          id: choice.tmdb_id, title: choice.title, original_title: null, original_language: null,
          year: choice.year, popularity: 0, vote_count: 0, poster_path: choice.poster_path, overview: null,
        };
        Object.assign(row, {
          target: `${settings.movies_dir}/${name}/${name}${ext}`,
          candidates: [known ?? { movie, runtime_mins: null, score: 1, title_score: 1, runtime_delta_mins: null }],
          tv: null,
        });
      } else if (correction.kind === "episode") {
        const series = [
          { id: 7246, name: "Blackadder", year: 1983, poster_path: null },
          { id: 31179, name: "The Lone Ranger", year: 1949, poster_path: posters.loneranger },
          { id: 1972, name: "Black Books", year: 2000, poster_path: null },
        ].find((s) => s.id === correction.series_id);
        if (!series) return Promise.reject("TMDB has no such series");
        if (correction.episode > 12) {
          return Promise.reject(`season ${correction.season} has no episode ${correction.episode} on TMDB`);
        }
        const pad = (n: number) => String(n).padStart(2, "0");
        const last = correction.last_episode && correction.last_episode > correction.episode ? correction.last_episode : null;
        const folder = `${series.name} (${series.year}) [tmdbid-${series.id}]`;
        Object.assign(row, {
          target: `${settings.shows_dir}/${folder}/Season ${pad(correction.season)}/${series.name} (${series.year}) S${pad(correction.season)}E${pad(correction.episode)}${last ? `-E${pad(last)}` : ""}${ext}`,
          candidates: [],
          tv: { series, season: correction.season, episode: correction.episode, last_episode: last, doubts: [] },
        });
      } else {
        const name = correction.name.trim().replace(new RegExp(`${ext.replace(".", "\\.")}$`), "").trim();
        if (!row.target) return Promise.reject("choose what the file is before renaming it");
        if (!name.replace(/[. ]/g, "")) return Promise.reject("type a name for the file");
        row.target = row.target.replace(/[^/]+$/, `${name.replace(/[/\\:]/g, "-")}${ext}`);
      }
      if (correction.kind !== "leave") {
        const taken = plan.proposals.some((p, i) => i !== at && p.status === "ready" && p.target === row.target);
        // What the mock library already holds: Cosmos Laundromat, and The Lone Ranger's S02E03 under any name.
        const filed =
          row.target === filedAt(FILMS.cosmos) ||
          (row.tv?.series?.id === 31179 && row.tv.season === 2 && row.tv.episode === 3);
        Object.assign(
          row,
          filed
            ? { status: "conflict", note: "a file is already at the destination" }
            : taken
              ? { status: "conflict", note: "another file in this folder is already going there" }
              : { status: "ready", note: null },
        );
      }
      plan.proposals[at] = row;
      return later(row, correction.kind === "episode" ? 500 : 250);
    },
    organiseUndo() {
      if (!lastOrganise) return later(null, 300);
      const restored = lastOrganise.files;
      lastOrganise = null;
      movingNow = "undo";
      return later({ restored, left: [] }, organisingParam === "slow" ? 6000 : 800).finally(() => (movingNow = null));
    },
    organiseUnderWay: () => later(movingNow, 50),
    libraryRemembered() {
      return later(null, 50);
    },
    libraryCatalogue() {
      if (libraryFails) {
        libraryFails = false;
        return Promise.reject("the films folder (/Volumes/media/movies) couldn't be read; is the share it is on connected?");
      }
      const films = Object.values(FILMS);
      const file = (name: string, mins: number, daysAgo: number, height: number | null = 576) => ({
        path: name,
        size_bytes: Math.round(mins * (height === 1080 ? 190_000_000 : 45_000_000)),
        duration_secs: Math.round(mins * 60 * 0.96),
        added_unix: NOW - daysAgo * DAY,
        height,
      });
      const entries = films.map((f, i) => {
        const name = `${f.title} (${f.year}) [tmdbid-${f.id}]`;
        return {
          folder: `${settings.movies_dir}/${name}`,
          title: f.title,
          year: f.year,
          tmdb_id: f.id,
          // Every third film is from a Blu-ray; the rest are DVDs.
          files: [file(`${settings.movies_dir}/${name}/${name}.mkv`, f.runtime, i * 3, i % 3 === 0 ? 1080 : 576)],
          extras: i === 1 ? 2 : 0,
        };
      });
      if (!tidyLibrary) {
        entries.push({
          folder: `${settings.movies_dir}/DVD_VIDEO`,
          title: "DVD_VIDEO",
          year: null as unknown as number,
          tmdb_id: null as unknown as number,
          // No height: a file the library could not read one from.
          files: [file(`${settings.movies_dir}/DVD_VIDEO/title_t00.mkv`, 104, 1, null)],
          extras: 0,
        });
        // A film loose at the top of the films folder, with no folder of its own.
        entries.push({
          folder: settings.movies_dir,
          title: "nosferatu",
          year: null as unknown as number,
          tmdb_id: null as unknown as number,
          files: [file(`${settings.movies_dir}/nosferatu.mkv`, 94, 12)],
          extras: 0,
        });
      }
      const rangerFolder = `${settings.shows_dir}/The Lone Ranger (1949) [tmdbid-31179]`;
      const oldRanger = `${settings.shows_dir}/The Lone Ranger Series 4`;
      const ep = (n: number) => ({
        episode: n,
        last_episode: n,
        file: file(`${rangerFolder}/Season 02/The Lone Ranger (1949) S02E0${n}.mkv`, 22, 2),
        ...(n === 3 ? { copies: [file(`${oldRanger}/The Lone Ranger 2x03.mkv`, 22, 40)] } : {}),
      });
      const ep4 = (n: number) => ({
        episode: n,
        last_episode: n,
        file: file(`${oldRanger}/The Lone Ranger S04E0${n}.mkv`, 22, 40),
      });
      libraryDetails = Object.fromEntries(
        films.slice(0, 4).map((f) => [
          `movie:${f.id}`,
          {
            title: f.title,
            year: f.year,
            poster_path: f.poster_path,
            overview: f.overview || "A film from the mock library.",
            runtime_mins: f.runtime,
            season_sizes: [],
          },
        ]),
      );
      libraryShows = [
            {
              folder: rangerFolder,
              title: "The Lone Ranger",
              year: 1949,
              tmdb_id: 31179,
              folders: [rangerFolder, oldRanger],
              seasons: [
                { number: 2, episodes: [1, 2, 3, 5].map(ep), gaps: [4] },
                { number: 4, episodes: [1, 2].map(ep4), gaps: [] },
              ],
              unrecognised: 1,
              unrecognised_height: 576,
            },
          ];
      return later(
        {
          films: entries,
          shows: libraryShows,
          unavailable: [settings.movies_dir, settings.shows_dir].filter(notConnected),
          details: libraryDetails,
          missing: films.length - 4 + 1,
          gaps: libraryGaps(),
        },
        500,
      );
    },
    libraryFillDetails() {
      for (const f of Object.values(FILMS)) {
        libraryDetails[`movie:${f.id}`] ??= {
          title: f.title,
          year: f.year,
          poster_path: f.poster_path,
          overview: f.overview || "A film from the mock library.",
          runtime_mins: f.runtime,
          season_sizes: [],
        };
      }
      libraryDetails["tv:31179"] = {
        title: "The Lone Ranger",
        year: 1949,
        poster_path: posters.loneranger,
        overview: "A masked former Texas Ranger rights wrongs with his friend Tonto.",
        runtime_mins: null,
        season_sizes: [[1, 24], [2, 24], [3, 25], [4, 24]],
        last_aired: [4, 24],
      };
      return later(detailsView(0), 1500);
    },
    libraryRefreshDetails(key) {
      const known = libraryDetails[key];
      if (!known) return Promise.reject("TMDB no longer lists this title under its id, so its details can't be refreshed.");
      libraryDetails = { ...libraryDetails, [key]: { ...known, fetched_unix: Math.floor(Date.now() / 1000) } };
      return later(detailsView(0), 900);
    },
    pickFolder: (title) => later(`${HOME}/${title.includes("rips") ? "Old rips" : "Films"}`),
    pickFile: () => later("/opt/makemkv/bin/makemkvcon"),
    reveal: (path) => later(console.info("reveal", path)),
    openUrl: (url) => later(console.info("open", url)),
    notify: (title, body) => later(console.info("notify", title, body)),
    appVersion: () => later("0.1.0"),
    subscribeUpdates: (onChange) => {
      updateListeners.push(onChange);
      return later(updateNow);
    },
    checkForUpdates: async () => {
      setUpdate({ state: "checking" });
      await later(undefined, 900);
      setUpdate(
        updateMode === "none"
          ? { state: "idle", checked_at: Math.floor(Date.now() / 1000) }
          : updateOffer(),
      );
    },
    installUpdate: async () => {
      if (updateNow.state !== "available" && updateNow.state !== "failed") return;
      const version = "0.2.0";
      const total = 18_400_000;
      for (let downloaded = 0; downloaded <= total; downloaded += total / 10) {
        setUpdate({ state: "downloading", version, downloaded, total });
        await later(undefined, 300);
        if (updateMode === "failed" && downloaded > total / 2) {
          setUpdate({
            state: "failed",
            message: `Could not download version ${version}: the connection was closed.`,
            version,
            notes_url: UPDATE_PAGE,
          });
          return;
        }
      }
      if (updateMode === "busy" || updateMode === "organising") {
        setUpdate({ state: "waiting", version, disc: updateMode === "busy", organising: updateMode === "organising" });
        return;
      }
      setUpdate({ state: "installing", version });
    },
    cancelUpdate: async () => {
      if (updateNow.state === "waiting") setUpdate(updateOffer());
    },
    // The website's demo has no file to show.
    licencesFile: () =>
      later(demo ? null : "/Applications/RoxTheRipper.app/Contents/Resources/THIRD-PARTY-LICENSES.txt"),
    legalStatus: async () => ({
      accepted: legalAccepted,
      accepted_at: legalAccepted ? NOW - 3 * DAY : null,
      // Accepted with an older version: an update that keeps the wording does not ask again.
      accepted_version: legalAccepted ? "0.0.9" : null,
      notice_changed: !legalAccepted && scene === "legalchanged",
      version: "0.1.0",
      notice: (await import("../../LEGAL.md?raw")).default,
    }),
    async acceptLegal() {
      legalAccepted = true;
      await later(undefined);
    },
    declineLegal: () => later(console.info("declined the legal notice; the app would close")),
  };
}
