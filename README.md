# RoxTheRipper

Feed it DVDs; get a tidy [Jellyfin](https://jellyfin.org) library.

RoxTheRipper opens the drive tray, waits for a disc, rips it with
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

- **MakeMKV**, installed separately. RoxTheRipper does not include it and
  cannot rip without it.
- A free **TMDB API key** (themoviedb.org → Settings → API).
- A DVD drive.

## Command-line tool

The first time it runs, and after each update, `rox-cli` shows the
[legal notice](LEGAL.md) and asks you to type `I accept`. In scripts, accept it
beforehand with `rox-cli legal --accept`.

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

Add `--json` for machine-readable output. `rox-cli` exits with 0 when
everything was done, 1 when it failed, and 2 when only part was done (some
files could not be filed or put back). Close the MakeMKV window first: only
one program can use the drive at a time.

### What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. Extras are not ripped. These are settings.

With extras turned on, a film's bonus features are filed beside it in the
folders Jellyfin uses for each kind (`featurettes`, `deleted scenes`,
`trailers` and so on) when TheDiscDB says what they are, and in `extras`
otherwise. Trailers for other films and "play all" titles are left out.

### TheDiscDB

[TheDiscDB](https://thediscdb.com) is a community record of what each title on
a disc is. With **Look discs up on TheDiscDB** turned on in Settings (or
`"discdb": true` in the settings file, for `rox-cli`), RoxTheRipper reads a fingerprint
of the disc's files, made from their sizes, and asks TheDiscDB about it. It is
off by default, because the fingerprint tells TheDiscDB which disc you have.

A record is only used when TMDB agrees with it: the film must run about as
long as the disc's main title, and episodes must exist with matching names.
It can then name a disc with a useless label, number a season's episodes,
sort bonus features by kind, and file two cuts of a film as versions
(`… [tmdbid-634] - Extended Cut.mkv`). Otherwise the disc is identified as
usual.

The fingerprint is read and kept with every disc even while the lookup is
off (nothing is sent), so when a disc goes to review the Review screen can
offer **Turn on TheDiscDB and look it up** for that very rip.

When a disc goes to review, RoxTheRipper keeps MakeMKV's description of it. Once you
know what it is, the Review screen offers to add it to TheDiscDB, which needs
a free account there.

### Several drives

With more than one drive, the app rips a disc in each at the same time, and
the Rip screen lists every drive with its own progress, Stop and Open tray.
Each drive's tray opens when its disc is done. With a single drive nothing
changes: RoxTheRipper leaves MakeMKV alone with the drive while it reads a disc.
Several drives have so far been tested only against a simulated MakeMKV.

### Jellyfin and notifications

Settings → **Telling other apps** has two optional addresses, also usable by
`rox-cli` through the settings file:

- **Jellyfin server** (`jellyfin_url`, `jellyfin_api_key`): after filing, RoxTheRipper
  asks the server to scan its libraries, so a disc shows up within a minute
  or so. Make the key in Jellyfin under Dashboard → API Keys. The whole
  library is scanned rather than the new folders, because the server often
  sees them under other names (a share that is `/Volumes/Media` here may be
  `/media` there); Jellyfin's scan only reads what changed.
- **Webhook** (`webhook_url`): every notification (a disc filed, needing
  review, failed or waiting for its library) is also sent as JSON:

  ```json
  {"app": "RoxTheRipper", "kind": "done", "title": "Filed: Heat (1995)",
   "body": "Saved in Movies.", "job_id": "1794917861-heat",
   "content": "Filed: Heat (1995): Saved in Movies.", "text": "…the same…"}
  ```

  `content` and `text` carry the message in the fields Discord and Slack read,
  so their webhook addresses work as they are.

## Desktop app

### Build it and open it (macOS)

There is no downloadable release yet, so the app is built from this folder.
You need Rust, Node 24 and [pnpm](https://pnpm.io). From the project folder:

```sh
pnpm install                      # once
pnpm tauri build --bundles app    # a few minutes the first time, seconds after
open "target/release/bundle/macos/RoxTheRipper.app"
```

The first launch, and the first after each update, shows the
[legal notice](LEGAL.md): read it to the end and tick the box to accept it, or
quit. Nothing else starts until you do. Then Setup walks you through MakeMKV, a
TMDB key and your library folders. Nothing touches the drive until you click Start ripping.

To open it again later, run the `open` line above, or double-click
**RoxTheRipper** in `target/release/bundle/macos/` in Finder. To keep it in
the Dock while it is open: right-click its Dock icon, then Options → Keep in
Dock.

### Update it after the code changes

The app only shows changes once it has been rebuilt:

1. Wait until no disc is being ripped. Quitting mid-rip stops the rip (the
   app asks first), and that disc has to be ripped again from the start.
2. Quit the app (⌘Q).
3. From the project folder:

   ```sh
   pnpm tauri build --bundles app && open "target/release/bundle/macos/RoxTheRipper.app"
   ```

Settings, the job history and your library are kept outside the app, in
`~/Library/Application Support/rox-the-ripper/` and your library folders, so
they carry over to each new build.

Leave the app where the build puts it rather than dragging it into
Applications: a copy there is not updated by a rebuild, so it quietly stays on
the old version. The build is signed for this Mac only; on another Mac macOS
will ask you to approve it in System Settings → Privacy & Security.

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

To try the real app while your own copy is open, build the **test copy**:

```sh
pnpm app:test        # target/release/bundle/macos/RoxTheRipper Test.app
```

It has its own name, app ID and program name (`rox-the-ripper-test`), so it
runs alongside the real app, and quitting or stopping it by name cannot reach
the real one. It keeps its own settings and job list too (in a
`rox-the-ripper-test` folder beside the real app's), so it never sees your
rips. Stop a copy you started by its process ID, never by name.

To go further, start either copy with `ROX_CONFIG_DIR=<an empty folder>`
(settings and the job list go there), `ROX_NO_TRAY=1` (never opens the tray)
and `ROX_MAKEMKV_SETTINGS_FILE=none` (leaves MakeMKV's own settings alone).

### If the app closes in the middle of a rip

If the app is closed unexpectedly (a crash, or something stopping it) while
MakeMKV is copying a disc, MakeMKV may carry on by itself. When the app opens
again it waits for that copy to finish, showing its progress, then checks the
file's running time against the disc, as it does after every rip. A complete
file is filed as normal and the disc ejected; a partial one is deleted and the
disc ripped again.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
pnpm build           # type-checks and builds the window
```

All logic lives in `crates/rox-core`, which has no user-interface code, so the
desktop app and `rox-cli` share one implementation.

### Making a release

1. Set the new version in `Cargo.toml` (`[workspace.package]`) and
   `package.json`, and commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0` (a tag such as
   `v0.2.0-rc.1` makes a pre-release).

The Release workflow then builds the downloads on GitHub's macOS, Windows and
Linux machines: a universal DMG, a Windows installer, Linux AppImage, `.deb`
and `.rpm` for x86-64 and ARM, and `rox-cli` for each. Each one is installed
and started on a clean machine before anything is published, and the release
appears only when every platform has passed. A tag that does not match the
version in both files is refused.

To rehearse without publishing, run the workflow by hand (Actions → Release
→ Run workflow); the files are kept on the run's page for a week. The same
steps run locally, for this machine's platform:

```sh
scripts/release/build.sh macos-universal       # or windows-x64, linux-x86_64, linux-aarch64
scripts/release/smoke-test.sh macos-universal
```

macOS builds are signed ad hoc and not notarised, so users approve the app
once in Privacy & Security. To sign and notarise, add these repository
secrets from an Apple Developer account: `APPLE_CERTIFICATE` (the Developer ID
Application certificate as base64 `.p12`), `APPLE_CERTIFICATE_PASSWORD`,
`APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD` (an app-specific
password) and `APPLE_TEAM_ID`. The workflow uses them as soon as they exist,
and its test then also requires Gatekeeper to accept the app.

## Legal

RoxTheRipper is for organising a personal media library: making personal
copies of discs you own, where the law where you live allows it, and filing
video files you already have.

- It contains no code that decrypts discs or circumvents copy protection, and
  no decryption keys. Copying needs MakeMKV, separate software you obtain and
  licence yourself; RoxTheRipper does not include, download or install it.
- It does not share, upload or distribute video, and collects no data about
  you. It sends search terms to TMDB, and only if you turn them on, a disc
  fingerprint to TheDiscDB and messages to your Jellyfin server or webhook.
- Copying discs, even ones you own, is unlawful in some countries (the United
  Kingdom, for example, has no private-copying exception). Checking that your
  use is lawful is your responsibility; nothing here is legal advice.
- The software comes as is, with no warranty, and its authors accept no
  liability for how it is used.

Read the full [legal notice](LEGAL.md) before using it. By installing or
using RoxTheRipper you accept it.

This product uses the TMDB API but is not endorsed or certified by TMDB. RoxTheRipper
the Ripper is not affiliated with MakeMKV, Jellyfin, TMDB, TheDiscDB or any
rights holder.

## Licence

MIT. See [LICENSE](LICENSE).
