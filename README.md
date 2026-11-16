# Rox the Ripper

Feed it DVDs; get a tidy [Jellyfin](https://jellyfin.org) library.

Rox the Ripper opens the drive tray, waits for a disc, rips it with
[MakeMKV](https://www.makemkv.com), works out what the disc is using
[TMDB](https://www.themoviedb.org), and files the result under the name Jellyfin
expects, for example:

```
Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv
```

Then the tray opens again for the next disc. Discs it cannot identify with
confidence are still ripped and wait in a review queue, so a stack of discs
never stalls on one awkward label.

> **Status: early development.** The command-line tool works end to end for
> films on macOS: it identifies a disc, rips it with the audio and subtitle
> languages you want, files it for Jellyfin and opens the tray. It can also
> preview and apply the filing of a folder of earlier rips, films and TV, with
> undo. TV discs are ripped but not yet filed automatically. The desktop app is
> being built. Windows and Linux are untested. Expect rough edges.

## Planned

- Desktop app for macOS, Windows and Linux (macOS first).
- Movies and TV series.
- Organise a folder of files you ripped earlier, with a preview before anything moves.
- Optional compression after ripping.

## What you need

- **MakeMKV**, installed separately. Rox the Ripper does not include it and
  cannot rip without it.
- A free **TMDB API key** (themoviedb.org → Settings → API).
- A DVD drive.

## Command-line tool

Set it up once:

```sh
export ROX_TMDB_KEY=<your TMDB key>      # or put it in the settings file
cargo run -p rox-cli -- library init     # creates and marks the library folders
```

Then, with a disc in the drive:

```sh
cargo run -p rox-cli -- run              # identify, rip, file, open the tray
```

The steps are also available one at a time:

```sh
cargo run -p rox-cli -- drives                 # list drives and loaded discs
cargo run -p rox-cli -- scan                   # show a disc's titles
cargo run -p rox-cli -- identify               # what is this disc, and where would it go?
cargo run -p rox-cli -- rip --title 0 --out ./out
cargo run -p rox-cli -- eject                  # open the tray
```

To file a folder of rips you already have:

```sh
cargo run -p rox-cli -- organise ~/old-rips            # preview; changes nothing
cargo run -p rox-cli -- organise ~/old-rips --apply    # file the rows marked ready
cargo run -p rox-cli -- organise --undo                # put them back
```

Add `--json` for machine-readable output. Close the MakeMKV window first: only
one program can use the drive at a time.

### What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. Extras are not ripped. These are settings.

## Desktop app

The app is in `src-tauri` (a thin [Tauri](https://tauri.app) shell) and `src`
(the window, in React). It needs Node 24 and [pnpm](https://pnpm.io) as well as
Rust.

```sh
pnpm install
pnpm tauri dev       # run the app, reloading as you edit
pnpm tauri build     # build an installer for this system
pnpm dev             # just the window, in a browser, against scripted data
```

`pnpm dev` needs no drive: open `http://localhost:1420/?scene=ripping` (or
`waiting`, `setup`, `finished`, `paused`, `nodrive`, `expired`, `empty`) to see
a screen in that state, and add `&theme=light` to see it in light mode.

To try the real app without touching your settings or your drive, start it with
`ROX_CONFIG_DIR=<an empty folder>` (settings and the job list go there),
`ROX_NO_TRAY=1` (never opens the tray) and `ROX_MAKEMKV_SETTINGS_FILE=none`
(leaves MakeMKV's own settings alone).

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
pnpm build           # type-checks and builds the window
```

All logic lives in `crates/rox-core`, which has no user-interface code, so the
desktop app and `rox-cli` share one implementation.

## Legal

Rox the Ripper contains no decryption code. It drives your own copy of MakeMKV.
Whether you may copy a disc you own depends on where you live; that is your
responsibility to check.

This product uses the TMDB API but is not endorsed or certified by TMDB.

## Licence

MIT. See [LICENSE](LICENSE).
