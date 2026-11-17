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

> **Status: early development.** On macOS the command-line tool works end to
> end for films and has been proven on real discs: it identifies a disc, rips
> it with the audio and subtitle languages you want, files it for Jellyfin and
> opens the tray, and `--watch` keeps going disc after disc. A TV disc is filed
> as episodes when the series, season and episode numbers are certain, and
> kept for review otherwise; that path has only been tested against simulated
> discs. The desktop app builds and uses the same per-disc steps, but has not
> yet been run against a real drive. Windows and Linux are untested. Expect
> rough edges.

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
cargo run -p rox-cli -- run --watch      # the same, disc after disc; Ctrl-C stops
```

A disc whose film or episodes are already in the library is not ripped again:
the tray just opens.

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

When the app cannot decide what a file is, name it yourself:

```sh
cargo run -p rox-cli -- file ~/old-rips/BABE/A1_t00.mkv --movie 9598
cargo run -p rox-cli -- file ep.mkv --series 1668 --season 2 --episode 3
```

The numbers are TMDB ids, shown in the address of a film's or series' page on
themoviedb.org.

Add `--json` for machine-readable output. Close the MakeMKV window first: only
one program can use the drive at a time.

### What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. Extras are not ripped. These are settings.

## Desktop app

### Build it and open it (macOS)

There is no downloadable release yet, so the app is built from this folder.
You need Rust, Node 24 and [pnpm](https://pnpm.io). From the project folder:

```sh
pnpm install                      # once
pnpm app                          # a few minutes the first time, seconds after
open "target/release/bundle/macos/Rox the Ripper.app"
```

The first launch opens Setup, which walks you through MakeMKV, a TMDB key and
your library folders. Nothing touches the drive until you click Start ripping.

To open it again later, run the `open` line above, or double-click
**Rox the Ripper** in `target/release/bundle/macos/` in Finder. To keep it in
the Dock while it is open: right-click its Dock icon, then Options → Keep in
Dock.

### Update it after the code changes

The app only shows changes once it has been rebuilt:

1. Wait until no disc is being ripped. Quitting mid-rip stops the rip, and that
   disc has to be ripped again from the start.
2. Quit the app (⌘Q).
3. From the project folder:

   ```sh
   pnpm app && open "target/release/bundle/macos/Rox the Ripper.app"
   ```

Settings, the job history and your library are kept outside the app, in
`~/Library/Application Support/rox-the-ripper/` and your library folders, so
they carry over to each new build.

Leave the app where the build puts it rather than dragging it into
Applications: a copy there is not updated by a rebuild, so it quietly stays on
the old version. The build is signed for this Mac only; on another Mac macOS
will ask you to approve it in System Settings → Privacy & Security.

### Stop the permission prompts after each rebuild

macOS asks "Rox the Ripper would like to access files on a removable volume"
(and similar) once per app. Without a certificate, each build gets a new
throwaway signature, so macOS takes every rebuild for a new app and asks
again. Signing with your own certificate keeps the app the same app from build
to build. To set it up, once:

1. Open **Keychain Access** (in Applications → Utilities).
2. Menu **Keychain Access → Certificate Assistant → Create a Certificate…**
3. Name: `Rox the Ripper (local)` (exactly). Identity Type: **Self Signed
   Root**. Certificate Type: **Code Signing**. Click **Create**, then **Done**.

From then on `pnpm app` signs with it. macOS asks one last time after the
first signed build; after that, rebuilds keep the permission. The certificate
stays on this Mac and means nothing to any other, so nothing here needs
sharing or keeping secret beyond your own keychain.

### Working on the app

The app is in `src-tauri` (a thin [Tauri](https://tauri.app) shell) and `src`
(the window, in React).

```sh
pnpm install
pnpm tauri dev       # run the app, reloading as you edit
pnpm tauri build     # build the app and installers for this system
pnpm dev             # just the window, in a browser, against scripted data
```

`pnpm dev` needs no drive: open `http://localhost:1420/?scene=ripping` (or
`scanning`, `unsure`, `waiting`, `setup`, `nomakemkv`, `finished`, `paused`,
`nodrive`, `expired`, `empty`) to see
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
