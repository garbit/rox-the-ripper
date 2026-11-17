// A scripted stand-in for the Rust side, used only when the frontend is opened
// in a plain browser during development (`pnpm dev`). It is never part of a
// built app: `loadBackend` imports it only when `import.meta.env.DEV` is set.
//
// Pick a starting point with `?scene=`:
//   waiting (default), ripping, scanning, identifying, finished, paused,
//   nodrive, expired, trouble, setup, empty, legal (the notice not yet accepted),
//   drives (three drives, one ripping)
// Add `&server=plex` to start with files named for Plex and a Plex server
// connected; signing in with Plex in the mock always finds two servers.

import type { Backend } from "./backend";
import type {
  Activity,
  AppEvent,
  Details,
  Job,
  MovieCandidate,
  MovieChoice,
  MovieSummary,
  OrganisePlan,
  Preflight,
  Progress,
  Settings,
  Status,
} from "./types";

const HOME = "/Users/sam";
const MOVIES = `${HOME}/Movies/RoxTheRipper/Movies`;
const STAGING = `${HOME}/Movies/RoxTheRipper/Staging`;
const NOW = Math.floor(Date.now() / 1000);
const HOUR = 3600;
const DAY = 24 * HOUR;

/** A flat-colour poster so screens have something poster-shaped to show. */
function poster(title: string, hue: number): string {
  const words = title.split(" ");
  const lines: string[] = [];
  for (const word of words) {
    const last = lines[lines.length - 1];
    if (last !== undefined && (last + " " + word).length <= 11) {
      lines[lines.length - 1] = `${last} ${word}`;
    } else {
      lines.push(word);
    }
  }
  const text = lines
    .map((line, i) => `<text x="24" y="${250 - (lines.length - 1 - i) * 30}">${line}</text>`)
    .join("");
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 300">
    <defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="hsl(${hue} 55% 42%)"/>
      <stop offset="1" stop-color="hsl(${(hue + 40) % 360} 60% 18%)"/>
    </linearGradient></defs>
    <rect width="200" height="300" fill="url(#g)"/>
    <circle cx="150" cy="70" r="46" fill="hsl(${hue} 70% 70% / 0.25)"/>
    <g font-family="Helvetica, Arial, sans-serif" font-weight="700" font-size="25" fill="#fff">${text}</g>
  </svg>`;
  return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}

function film(
  id: number,
  title: string,
  year: number,
  runtime: number,
  hue: number,
  overview = "",
): MovieSummary & { runtime: number } {
  return {
    id,
    title,
    original_title: title,
    year,
    popularity: 50,
    poster_path: poster(title, hue),
    overview,
    runtime,
  };
}

const FILMS = {
  fisherKing: film(177, "The Fisher King", 1991, 138, 28, "A radio DJ and a homeless man."),
  bridget: film(634, "Bridget Jones's Diary", 2001, 97, 340),
  alien: film(348, "Alien", 1979, 117, 190, "The crew of a commercial spacecraft."),
  aliens: film(679, "Aliens", 1986, 137, 215),
  alien3: film(8077, "Alien³", 1992, 114, 160),
  bladeRunner: film(78, "Blade Runner", 1982, 118, 265),
  amelie: film(194, "Amélie", 2001, 122, 5),
  heat: film(949, "Heat", 1995, 170, 210),
  paddington: film(116149, "Paddington", 2014, 96, 350),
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
    finished_at: NOW - ago + 1500,
    ...extra,
  });
}

function history(): Job[] {
  return [
    done("h-fisher", 40 * 60, FILMS.fisherKing, {
      label: "DVD_VIDEO",
      discdb: {
        content_hash: "76D0457408AAC02877621AF15F11BD41",
        record: { title: "The Fisher King", year: 1991, release: "Criterion DVD", disc: "Disc 1" },
        used: true,
        skipped: null,
      },
    }),
    job("r-alien", 2 * HOUR, {
      state: "needs_review",
      review: "not_confident",
      label: "ALIEN_SE",
      disc_name: "Alien",
      titles: ripped("r-alien", [116.4]),
      candidates: [
        candidate(FILMS.alien, 0.74, 0.6),
        candidate(FILMS.aliens, 0.62, 20.6),
        candidate(FILMS.alien3, 0.58, 2.4),
      ],
    }),
    job("r-blade", 3 * HOUR, {
      state: "needs_review",
      review: "several_features",
      label: "BLADE_RUNNER",
      disc_name: "Blade Runner",
      titles: ripped("r-blade", [117.6, 112.9]),
      candidates: [candidate(FILMS.bladeRunner, 0.93, 0.4)],
      discdb: { content_hash: "6EA135E733DB603765376D13F02A2D9D", record: null, used: false, skipped: null },
      scan_log: `${STAGING}/r-blade/makemkv-info.txt`,
    }),
    job("r-friends", 5 * HOUR, {
      state: "needs_review",
      review: "tv",
      kind: "tv",
      main_title: null,
      label: "FRIENDS_S2_D1",
      disc_name: "Friends",
      disc_hash: "61485B316D32A8ECF5961523172045BF",
      scan_log: `${STAGING}/r-friends/makemkv-info.txt`,
      tv: {
        candidates: [{ series: { id: 1668, name: "Friends", year: 1994 }, title_score: 1 }],
        season: 2,
        assignments: [0, 1, 2, 3, 4, 5].map((i) => ({
          title_id: i,
          episode: i + 1,
          last_episode: null,
          episode_name: null,
        })),
        doubts: ["start_unknown"],
      },
      titles: ripped("r-friends", [22.4, 22.1, 22.8, 21.9, 22.5, 22.2]),
    }),
    job("w-heat", 6 * HOUR, {
      state: "waiting_for_library",
      label: "HEAT",
      disc_name: "Heat",
      choice: choice(FILMS.heat),
      titles: ripped("w-heat", [170.2]),
      note: `Waiting for ${MOVIES}`,
    }),
    job("f-dvd", DAY + 2 * HOUR, {
      state: "failed",
      label: "DVD_VIDEO",
      disc_name: "Paddington",
      choice: choice(FILMS.paddington),
      error:
        "The ripped file runs for 0:41:12 but the disc said 1:35:40, so the rip is incomplete.",
      finished_at: NOW - DAY - HOUR,
    }),
    done("h-bridget", DAY + 4 * HOUR, FILMS.bridget),
    job("c-stopped", DAY + 5 * HOUR, {
      state: "cancelled",
      label: "THE_MATRIX",
      disc_name: "The Matrix",
      finished_at: NOW - DAY - 5 * HOUR + 400,
    }),
    done("h-amelie", 3 * DAY, FILMS.amelie, {
      label: "AMELIE",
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
    done("h-old", 400 * DAY, FILMS.aliens),
  ];
}

const DRIVE = { index: 0, name: "ASUS SDRW-08U9M-U", state: "empty_open" as const, disc_label: "" };

export function mockBackend(): Backend {
  const scene = new URLSearchParams(window.location.search).get("scene") ?? "waiting";
  let legalAccepted = scene !== "legal";
  const listeners = new Set<(event: AppEvent) => void>();
  const emit = (event: AppEvent) => listeners.forEach((listener) => listener(event));
  const later = <T>(value: T, ms = 120) =>
    new Promise<T>((resolve) => setTimeout(() => resolve(value), ms));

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
    discdb: false,
    jellyfin_url: null,
    jellyfin_api_key: null,
    plex_url: plex ? "http://192.168.1.10:32400" : null,
    plex_token: plex ? "mock-token" : null,
    webhook_url: null,
    setup_done: true,
  };
  let moviesReady = true;
  let autoplayIgnored = true;
  let makemkvFound = true;

  let lastPlan: OrganisePlan | null = null;
  let libraryDetails: Record<string, Details> = {};
  let undoable = 0;

  let jobs: Job[] = scene === "empty" || scene === "setup" ? [] : history();
  let status: Status = {
    activity: { kind: "waiting_for_disc", tray_open: true },
    paused: false,
    drive: DRIVE,
  };

  const setStatus = (activity: Activity, drive = status.drive) => {
    status = { ...status, activity, drive };
    emit({ type: "status", data: status });
  };
  const putJob = (next: Job) => {
    jobs = [next, ...jobs.filter((j) => j.id !== next.id)].sort(
      (a, b) => b.created_at - a.created_at,
    );
    emit({ type: "job", data: next });
  };
  const patchJob = (id: string, patch: Partial<Job>) => {
    const current = jobs.find((j) => j.id === id);
    if (current) putJob({ ...current, ...patch });
  };

  const inDrive = { ...DRIVE, state: "inserted" as const, disc_label: "DVD_VIDEO" };

  /** A disc going through the motions, faster than life. */
  function playDisc(from: "scanning" | "identifying" | "ripping", unsure = false) {
    const id = "live-disc";
    const f = unsure ? FILMS.alien : FILMS.fisherKing;
    const started = Date.now();
    const elapsed = () => Math.round((Date.now() - started) / 1000) + (from === "ripping" ? 260 : 0);
    putJob(job(id, 0, { state: "scanning", label: unsure ? "ALIEN_SE" : "DVD_VIDEO", titles: [] }));
    setStatus({ kind: "working", job_id: id }, inDrive);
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
      patchJob(id, {
        state: "identifying",
        disc_name: f.title,
        titles: [{ title_id: 0, duration_secs: 7909, size_bytes: 7_051_618_304, file: null }],
      });
      setTimeout(rip, from === "identifying" ? 600_000 : 1800);
    };
    const rip = () => {
      patchJob(
        id,
        unsure
          ? {
              state: "ripping",
              kind: "movie",
              main_title: 0,
              choice: null,
              candidates: [candidate(f, 0.82, 1.2), candidate(FILMS.aliens, 0.74, 3.5), candidate(FILMS.heat, 0.31, 40)],
            }
          : {
              state: "ripping",
              kind: "movie",
              main_title: 0,
              choice: choice(f),
              candidates: [candidate(f, 0.97, 0.7)],
              titles: [{ title_id: 0, duration_secs: 7909, size_bytes: 7_051_618_304, file: null, target: filedAt(f) }],
            },
      );
      progress({ task: "Opening DVD disc", phase_fraction: 0.4, phase_number: 2 });
      let fraction = from === "ripping" ? 0.37 : 0;
      const total = 26 * 60;
      const tick = setInterval(() => {
        fraction += 0.004;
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
      patchJob(id, { state: "moving" });
      setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
      setTimeout(() => {
        patchJob(id, { state: "done", target: filedAt(f), finished_at: NOW + 60 });
        emit({
          type: "notice",
          data: {
            kind: "done",
            title: `Filed: ${f.title} (${f.year})`,
            body: "Saved in Movies.",
            job_id: id,
          },
        });
      }, 2500);
    };

    if (from === "ripping") {
      patchJob(id, {
        disc_name: f.title,
        titles: [{ title_id: 0, duration_secs: 7909, size_bytes: 7_051_618_304, file: null }],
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
      }, 700);
      setTimeout(() => {
        clearInterval(tick);
        identify();
      }, 600_000);
    }
  }

  switch (scene) {
    case "ripping":
    case "scanning":
    case "identifying":
      setTimeout(() => playDisc(scene), 0);
      break;
    case "unsure":
      setTimeout(() => playDisc("ripping", true), 0);
      break;
    case "drives":
      status.drives = [
        { drive: { ...inDrive, index: 0 }, activity: { kind: "working", job_id: "live-disc" } },
        {
          drive: { index: 1, name: "LG WH16NS40", state: "inserted", disc_label: "FISHER_KING" },
          activity: { kind: "disc_finished", job_id: "h-fisher" },
        },
        {
          drive: { index: 2, name: "Pioneer BDR-XD08", state: "empty_open", disc_label: "" },
          activity: { kind: "waiting_for_disc", tray_open: true },
        },
      ];
      setTimeout(() => playDisc("ripping"), 0);
      break;
    case "nomakemkv":
      makemkvFound = false;
      settings = { ...settings, setup_done: false, tmdb_credential: null };
      status.activity = { kind: "blocked", blocker: "makemkv_missing" };
      status.drive = null;
      break;
    case "finished":
      status.activity = { kind: "disc_finished", job_id: "h-fisher" };
      status.drive = inDrive;
      break;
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
    case "trouble":
      status.activity = {
        kind: "trouble",
        message: "makemkvcon produced no output for 60 seconds and was stopped",
      };
      status.drive = null;
      break;
    case "setup":
      settings = { ...settings, setup_done: false, tmdb_credential: null };
      moviesReady = false;
      autoplayIgnored = false;
      status.activity = { kind: "blocked", blocker: "setup_incomplete" };
      status.drive = null;
      break;
  }

  const preflight = (): Preflight => {
    const hasKey = Boolean(settings.tmdb_credential);
    const checks: Preflight["checks"] = [
      {
        id: "makemkv",
        status: makemkvFound ? "ok" : "action",
        code: makemkvFound ? "found" : "not_found",
        path: makemkvFound ? "/Applications/MakeMKV.app/Contents/MacOS/makemkvcon" : null,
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
        code: moviesReady ? "ready" : "not_found",
        path: settings.movies_dir,
        required: true,
      },
      {
        id: "staging",
        status: "ok",
        code: "will_create",
        path: settings.staging_dir,
        required: true,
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
    const friends = (n: number) => ({
      ...row(`FRIENDS_S2_D1/title_t0${n - 1}.mkv`, "ready" as const, null),
      target: `${settings.shows_dir}/Friends (1994) [tmdbid-1668]/Season 02/Friends (1994) S02E0${n}.mkv`,
      tv: {
        series: { id: 1668, name: "Friends", year: 1994, poster_path: poster("Friends", 40) },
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
        row("HEAT/title_t00.mkv", "ready", FILMS.heat),
        row("Amelie (2001).mkv", "ready", FILMS.amelie),
        row("PADDINGTON/title_t00.mkv", "ready", FILMS.paddington),
        row("ALIEN_SE/title_t00.mkv", "needs_choice", FILMS.alien, "not certain enough to file without a check"),
        row("BLADE_RUNNER/title_t00.mkv", "needs_choice", FILMS.bladeRunner, "this folder holds 2 feature-length titles; choose which to keep"),
        row("BLADE_RUNNER/title_t01.mkv", "needs_choice", null, "another feature-length title from the same disc"),
        row("Bridget Jones's Diary.mkv", "conflict", FILMS.bridget, "a file is already at the destination"),
        friends(1),
        friends(2),
        row("DVD_VIDEO/title_t00.mkv", "unmatched", null, "the name says nothing about the content"),
        row("holiday-2009.mkv", "unmatched", null, "34 minutes long: too short to be a film, so it may be an episode or an extra"),
        row("HEAT/title_t01.mkv", "skipped", null, "bonus material; left in place"),
        row("HEAT/title_t02.mkv", "skipped", null, "bonus material; left in place"),
        row("half-a-rip/title_t00.mkv", "unreadable", null, "no running time is recorded; the rip was probably interrupted"),
        row("Movies/The Fisher King (1991)/The Fisher King (1991).mkv", "organised", null),
        row("Movies/Aliens (1986)/Aliens (1986).mkv", "organised", null),
      ],
    };
  };

  return {
    subscribe(onEvent) {
      listeners.add(onEvent);
      return later({ status, jobs });
    },
    getSettings: () => later(settings),
    saveSettings(patch) {
      const next = { ...settings, ...patch } as Settings;
      settings = { ...next, tmdb_credential: next.tmdb_credential?.trim() || null };
      afterSettings();
      return later(settings);
    },
    preflight: () => later(preflight()),
    testTmdb(credential) {
      return credential.includes("bad")
        ? new Promise((_, reject) => setTimeout(() => reject("TMDB rejected the API key"), 500))
        : later(undefined, 500);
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
      settings = { ...settings, shows_dir: path };
      return later(settings);
    },
    useMoviesFolder(path) {
      moviesReady = true;
      settings = { ...settings, movies_dir: path };
      return later(settings);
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
      return key.includes("bad")
        ? new Promise((_, reject) => setTimeout(() => reject("Key not found or invalid"), 600))
        : later(undefined, 600);
    },
    chooseDuringRip(jobId, picked) {
      patchJob(jobId, { choice: picked, chosen_during_rip: picked != null });
      return later(undefined);
    },
    setPaused(paused) {
      status = { ...status, paused };
      if (status.activity.kind !== "working") {
        setStatus(
          paused ? { kind: "paused" } : { kind: "waiting_for_disc", tray_open: true },
          paused ? null : DRIVE,
        );
      } else {
        emit({ type: "status", data: status });
      }
      return later(undefined);
    },
    cancelRip() {
      const { activity } = status;
      if (activity.kind === "working") {
        patchJob(activity.job_id, { state: "cancelled", finished_at: NOW });
        setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
      }
      return later(undefined);
    },
    openTray() {
      setStatus({ kind: "waiting_for_disc", tray_open: true }, DRIVE);
      return later(undefined);
    },
    ripAgain() {
      playDisc("scanning");
      return later(undefined);
    },
    checkAgain() {
      makemkvFound = true;
      return later(undefined);
    },
    identifyAgain(jobId) {
      const job = jobs.find((j) => j.id === jobId);
      if (job?.kind !== "tv") return later(false, 600);
      patchJob(jobId, {
        state: "moving",
        review: null,
        note: "Friends (1994), season 2",
      });
      setTimeout(() => patchJob(jobId, { state: "done", finished_at: Math.round(Date.now() / 1000) }), 1200);
      return later(true, 600);
    },
    resolveReview(jobId, titleId, picked) {
      const current = jobs.find((j) => j.id === jobId);
      if (!current) return Promise.reject("that disc is no longer in the list");
      patchJob(jobId, {
        state: "moving",
        review: null,
        kind: "movie",
        choice: picked,
        main_title: titleId,
        titles: current.titles.filter((t) => t.title_id === titleId),
      });
      setTimeout(() => {
        const name = `${picked.title}${picked.year ? ` (${picked.year})` : ""} [tmdbid-${picked.tmdb_id}]`;
        patchJob(jobId, {
          state: "done",
          target: `${settings.movies_dir}/${name}/${name}.mkv`,
          finished_at: NOW,
          titles: [],
        });
      }, 2000);
      return later(undefined);
    },
    discardJob(jobId) {
      patchJob(jobId, { state: "discarded", review: null, finished_at: NOW, titles: [] });
      return later(undefined);
    },
    retryJob(jobId) {
      patchJob(jobId, { state: "moving", error: null });
      setTimeout(() => patchJob(jobId, { state: "waiting_for_library" }), 1500);
      return later(undefined);
    },
    searchMovies(query) {
      const q = query.trim().toLowerCase();
      if (q === "nothing") return later([], 500);
      const found = Object.values(FILMS).filter((f) => f.title.toLowerCase().includes(q));
      return later(found.length > 0 ? found : Object.values(FILMS).slice(0, 4), 500);
    },
    searchSeries(query) {
      const shows = [
        { id: 7246, name: "Blackadder", year: 1983 },
        { id: 1668, name: "Friends", year: 1994 },
        { id: 1972, name: "Black Books", year: 2000 },
      ].map((s) => ({ ...s, original_name: null, popularity: 1, vote_count: 0, poster_path: null, original_language: "en" }));
      const q = query.trim().toLowerCase();
      return later(shows.filter((s) => s.name.toLowerCase().includes(q)), 400);
    },
    refileFilm(folder, choice) {
      const name = `${choice.title}${choice.year ? ` (${choice.year})` : ""} [tmdbid-${choice.tmdb_id}]`;
      return later({ new_folder: `${settings.movies_dir}/${name}`, moved: [{ from: folder, to: name }], left: [] }, 700);
    },
    refileShow(folders) {
      return later({ new_folder: folders[0] ?? "", moved: [], left: [] }, 700);
    },
    movieTarget(picked) {
      const name = `${picked.title}${picked.year ? ` (${picked.year})` : ""} [tmdbid-${picked.tmdb_id}]`;
      return later(`${settings.movies_dir}/${name}/${name}.mkv`, 30);
    },
    organisePreview(dir) {
      lastPlan = organise(dir);
      return later(lastPlan, 1400);
    },
    organiseApply() {
      if (!lastPlan) return Promise.reject("Read the folder again first: the preview is out of date.");
      const ready = lastPlan.proposals.filter((p) => p.status === "ready");
      lastPlan = null;
      undoable = ready.length - 1;
      return later(
        {
          journal: `${HOME}/Library/Application Support/rox-the-ripper/journals/1.json`,
          files: ready.map((p, i) => ({
            source: p.source,
            target: p.target ?? "",
            result:
              i === ready.length - 1
                ? { result: "failed" as const, reason: "the library folder is not available" }
                : { result: "moved" as const },
          })),
        },
        1200,
      );
    },
    organiseUndo() {
      if (undoable === 0) return later(null, 300);
      const restored = undoable;
      undoable = 0;
      return later({ restored, left: [] }, 800);
    },
    libraryCatalogue() {
      const films = Object.values(FILMS);
      const file = (name: string, mins: number, daysAgo: number) => ({
        path: name,
        size_bytes: Math.round(mins * 45_000_000),
        duration_secs: Math.round(mins * 60 * 0.96),
        added_unix: NOW - daysAgo * DAY,
      });
      const entries = films.map((f, i) => {
        const name = `${f.title} (${f.year}) [tmdbid-${f.id}]`;
        return {
          folder: `${settings.movies_dir}/${name}`,
          title: f.title,
          year: f.year,
          tmdb_id: f.id,
          files: [file(`${settings.movies_dir}/${name}/${name}.mkv`, f.runtime, i * 3)],
          extras: i === 1 ? 2 : 0,
        };
      });
      entries.push({
        folder: `${settings.movies_dir}/DVD_VIDEO`,
        title: "DVD_VIDEO",
        year: null as unknown as number,
        tmdb_id: null as unknown as number,
        files: [file(`${settings.movies_dir}/DVD_VIDEO/title_t00.mkv`, 104, 1)],
        extras: 0,
      });
      const friendsFolder = `${settings.shows_dir}/Friends (1994) [tmdbid-1668]`;
      const oldFriends = `${settings.shows_dir}/Friends Series 4`;
      const ep = (n: number) => ({
        episode: n,
        last_episode: n,
        file: file(`${friendsFolder}/Season 02/Friends (1994) S02E0${n}.mkv`, 22, 2),
        ...(n === 3 ? { copies: [file(`${oldFriends}/Friends 2x03.mkv`, 22, 40)] } : {}),
      });
      const ep4 = (n: number) => ({
        episode: n,
        last_episode: n,
        file: file(`${oldFriends}/Friends S04E0${n}.mkv`, 22, 40),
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
      return later(
        {
          films: entries,
          shows: [
            {
              folder: friendsFolder,
              title: "Friends",
              year: 1994,
              tmdb_id: 1668,
              folders: [friendsFolder, oldFriends],
              seasons: [
                { number: 2, episodes: [1, 2, 3, 5].map(ep), gaps: [4] },
                { number: 4, episodes: [1, 2].map(ep4), gaps: [] },
              ],
              unrecognised: 1,
            },
          ],
          unavailable: [],
          details: libraryDetails,
          missing: films.length - 4 + 1,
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
      libraryDetails["tv:1668"] = {
        title: "Friends",
        year: 1994,
        poster_path: poster("Friends", 40),
        overview: "Six friends in New York.",
        runtime_mins: null,
        season_sizes: [[1, 24], [2, 24], [3, 25], [4, 24]],
      };
      return later([libraryDetails, 0] as [Record<string, Details>, number], 1500);
    },
    pickFolder: (title) => later(`${HOME}/${title.includes("rips") ? "Old rips" : "Films"}`),
    pickFile: () => later("/opt/makemkv/bin/makemkvcon"),
    reveal: (path) => later(console.info("reveal", path)),
    openUrl: (url) => later(console.info("open", url)),
    notify: (title, body) => later(console.info("notify", title, body)),
    appVersion: () => later("0.1.0"),
    legalStatus: async () => ({
      accepted: legalAccepted,
      accepted_at: legalAccepted ? NOW - 3 * DAY : null,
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
