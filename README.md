# RoxTheRipper

Feed it DVDs; get a tidy [Jellyfin](https://jellyfin.org) or
[Plex](https://www.plex.tv) library.

RoxTheRipper opens the drive tray, waits for a disc, rips it with
[MakeMKV](https://www.makemkv.com), works out what the disc is using
[TMDB](https://www.themoviedb.org), and files the result under the name your
media server expects. For Jellyfin:

```
Movies/Bridget Jones's Diary (2001) [tmdbid-634]/Bridget Jones's Diary (2001) [tmdbid-634].mkv
```

and for Plex:

```
Movies/Bridget Jones's Diary (2001) {tmdb-634}/Bridget Jones's Diary (2001) {tmdb-634}.mkv
```

Then the tray opens again for the next disc. Discs it cannot identify with
confidence are still ripped and wait in a review queue, so a stack of discs
never stalls on one awkward label.

![A disc goes in; RoxTheRipper reads it, identifies it as The General (1926), copies it and files it, and the film appears in the Library](docs/img/demo.gif)

That recording is sped up: a real DVD takes about half an hour. You can click
around the same thing in the
[demo in your browser](https://garbit.github.io/rox-the-ripper/demo/), which
is scripted and touches no drive or files. The example films are Blender's
open films and public-domain silents;
[their posters are credited here](src/lib/mock-posters/CREDITS.md).

> **Status: early development, macOS first.** The desktop app and the
> command-line tool are in daily use on a Mac with USB drives, ripping and
> filing films from DVD and Blu-ray. TV series on DVD, two drives at once and
> replacing a DVD copy with a Blu-ray have been used on real discs, but are
> newer. TheDiscDB fingerprints, Jellyfin refresh and everything to do with
> Plex have only been tested against simulated discs and servers (no Plex
> server was available to test against). 4K Ultra HD discs have not been
> tried. Windows and Linux build but are untested. Expect rough edges.

## Install

Download the latest version from the
[Releases page](https://github.com/garbit/rox-the-ripper/releases/latest):

| System | File |
|---|---|
| macOS (Apple silicon and Intel) | `RoxTheRipper_<version>_macos-universal.dmg` |
| Windows 10 and 11 (64-bit) | `RoxTheRipper_<version>_windows-x64-setup.exe` |
| Ubuntu, Debian, Mint | `RoxTheRipper_<version>_linux-amd64.deb` (`arm64` for ARM) |
| Fedora, openSUSE | `RoxTheRipper_<version>_linux-x86_64.rpm` (`aarch64` for ARM) |
| Any other Linux | `RoxTheRipper_<version>_linux-x86_64.AppImage` (`aarch64` for ARM) |

- **macOS**: open the DMG and drag RoxTheRipper into Applications. The app is
  not notarised by Apple yet, so the first time you open it macOS says it
  cannot check it. Click **Done**, then open **System Settings → Privacy &
  Security**, scroll down and click **Open Anyway** next to RoxTheRipper. You
  only do this once.
- **Windows**: run the installer. It is not signed yet, so Windows may show
  "Windows protected your PC": click **More info**, then **Run anyway**.
- **Linux**: install the `.deb` or `.rpm` with your package manager, or make
  the AppImage executable (`chmod +x`) and run it.

Windows and Linux are untested so far. `SHA256SUMS` on the Releases page
lists each file's checksum.

### First run

The app walks you through everything else:

1. **Legal notice.** Read it to the end and tick the box to accept it, or
   quit. It appears again after any update that changes it.
2. **Setup**, three things to do once:
   - **MakeMKV**, the free program that reads discs. On a Mac, **Install
     MakeMKV for me** downloads it from makemkv.com, checks it against the
     checksum MakeMKV publishes and puts it in Applications; on Windows and
     Linux the app opens MakeMKV's download page. Installing it means
     accepting MakeMKV's own licence. MakeMKV is free while in beta, using
     the key MakeMKV posts on its forum (the app links to it), or you can buy
     a licence. The beta key runs out every month or two. When it does,
     RoxTheRipper tells you (and your webhook), keeps ripping the discs
     MakeMKV still reads without a key, and holds any disc MakeMKV refuses in
     the drive until you paste the new key into Setup.
   - **A TMDB key**, which RoxTheRipper uses to name discs. Make a free
     account at [themoviedb.org](https://www.themoviedb.org/signup), then
     Settings → API → request an API key, and paste it in. About five minutes.
   - **Your library folders**: where films and series are filed (point these
     at your Jellyfin or Plex libraries; an external drive or network share
     is fine), whether to name files for Jellyfin or for Plex,
     and a staging folder on a disk inside the computer where rips land first
     (allow 5 to 8 GB per DVD, or 20 to 40 GB per Blu-ray).

   On a Mac, Setup also offers to stop DVD Player opening by itself when a
   disc goes in, so nothing competes for the drive.
3. Click **Start ripping** and put a disc in. Nothing touches the drive before
   this.

Only one program can use the drive at a time, so close MakeMKV's own window
while RoxTheRipper is running.

### Update

RoxTheRipper does not update itself yet. To move to a new version:

1. Wait until no disc is being ripped. Quitting mid-rip stops the rip (the app
   asks first), and that disc has to be ripped again from the start.
2. Quit the app.
3. Download the new version from the
   [Releases page](https://github.com/garbit/rox-the-ripper/releases/latest)
   and install it over the old one (on a Mac, drag it into Applications and
   choose **Replace**).

Settings, the job history and your library are kept outside the app, so they
carry over. Settings live in a `rox-the-ripper` folder in
`~/Library/Application Support/` on macOS, `%APPDATA%` on Windows and
`~/.config/` on Linux.

### Build from source

Only needed to try changes that are not in a release yet.

On a Mac, install Apple's command-line tools (`xcode-select --install`),
[Rust](https://rustup.rs) and [Node.js 24 or later](https://nodejs.org), run
`corepack enable` to turn on pnpm, then from this folder:

```sh
scripts/install-macos.sh
```

It checks those tools, builds the app, replaces the copy in Applications
(including a downloaded one) and opens it. It refuses to run while the app is
open, so it cannot cut a rip short. Run it again after pulling new code.

On Windows and Linux (on Linux, also install the
[Tauri system packages](https://tauri.app/start/prerequisites/)), run
`pnpm install` and `pnpm tauri build`; the installers are written to
`target/release/bundle/`.

## Using it

### What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. Extras are not ripped. These are settings.

A disc whose film or episodes are already in the library is not ripped again:
the tray just opens.

### A better copy of a film you have

A disc with a sharper picture than the copy in the library, such as the
Blu-ray of a film filed from its DVD, is ripped. The Rip screen (while it
copies) and Needs review show both copies' picture size, file size and
length, and you choose: replace the library's copy, or keep both, with the
new one filed beside it as a second version. The old copy is deleted only
once the new one is in its place. A disc that was passed over can be ripped
anyway. The Library page can show only what came from Blu-ray, or only from
DVD.

With extras turned on, a film's bonus features are filed beside it in the
folders your media server uses for each kind (`featurettes`, `deleted scenes`,
`trailers` and so on; `Featurettes`, `Deleted Scenes`, `Trailers` for Plex) when TheDiscDB says what they are, and in `extras`
otherwise. Trailers for other films and "play all" titles are left out.

### Discs it is not sure about

A disc RoxTheRipper cannot name with confidence is still ripped and waits
under **Needs review**, where you pick the right film and it is filed. For a
TV disc you choose the series and season and give each title its episode
number (or number them in order with one click). A rip whose files you delete
yourself drops out of the list.

A disc read as a film that is really TV, or the other way round, can be
switched in Needs review or while it copies.

### TV box sets

The discs of a box set often share one label, and episodes of one length
could sit anywhere in a series, so such discs cannot be placed one at a time.
RoxTheRipper lays the discs of one series that are waiting in review end to
end against TMDB's episode list, and files them all when they fit in exactly
one way. When they do not, give the season and disc number printed on the
disc, on the Rip screen while it copies or in Needs review: disc 1 starts its
season, and a later disc follows the one before it or carries on from the
library. A pilot or finale longer than the other episodes is kept as an
episode. When a rip finds episodes that are already filed, Needs review asks
whether to keep the library's files or replace them.

As a last resort, **Work it out from the subtitles** in Needs review reads
the subtitles off a DVD's first and last titles, turns them into text on your
computer, and compares what is said with published subtitles from
[OpenSubtitles](https://www.opensubtitles.com) to find the episodes. It is
optional: the button appears only once your own OpenSubtitles API key,
username and password are in Settings, and nothing is sent until you press
it. A free account allows about 20 episodes a day. Blu-ray subtitles are not
read yet.

### Films on several discs

A long film split over two or more discs can be joined into one file. Name
the first disc's rip in Needs review and choose to keep it for the next disc;
when that disc is ripped it is joined onto the end and the whole film is
filed once. The picture and sound are copied as they are, not re-encoded, and
the joined file's length is checked before it is filed. Joining needs
[MKVToolNix](https://mkvtoolnix.download), installed separately
(`brew install mkvtoolnix` on a Mac).

### Files you ripped earlier

**Organise a folder** files a folder of existing rips. It shows a preview
first and changes nothing until you approve it, and the move can be undone.
Any row of the preview can be put right by hand: choose the film or episode,
rename the file, or leave it where it is. Files that are ready can be moved
while the rest wait for an answer.

### TheDiscDB

[TheDiscDB](https://thediscdb.com) is a community record of what each title on
a disc is. With **Look discs up on TheDiscDB** turned on in Settings (or
`"discdb": true` in the settings file, for `rox-cli`), RoxTheRipper reads a
fingerprint of the disc's files, made from their sizes, and asks TheDiscDB
about it. It is off by default, because the fingerprint tells TheDiscDB which
disc you have.

A record is only used when TMDB agrees with it: the film must run about as
long as the disc's main title, and episodes must exist with matching names.
It can then name a disc with a useless label, number a season's episodes,
sort bonus features by kind, and file two cuts of a film as versions
(`… [tmdbid-634] - Extended Cut.mkv`). Otherwise the disc is identified as
usual.

The fingerprint is read and kept with every disc even while the lookup is
off (nothing is sent), so when a disc goes to review the Review screen can
offer **Turn on TheDiscDB and look it up** for that very rip.

When a disc goes to review, RoxTheRipper keeps MakeMKV's description of it.
Once you know what it is, the Review screen offers to add it to TheDiscDB,
which needs a free account there.

### Several drives

With more than one drive, the app rips a disc in each at the same time, and
the Rip screen has a row for every drive with its own progress, Stop and Open
tray, marking the drive that needs you (a disc to take out, or one to name).
Each drive's tray opens when its disc is done. With a single drive nothing
changes: RoxTheRipper leaves MakeMKV alone with the drive while it reads a
disc. Two drives at once have been used on real discs; more than two have
so far been tested only against a simulated MakeMKV.

If another program (MakeMKV's own window, or a second copy of RoxTheRipper)
is holding the drive, the app says so rather than failing to open the disc.

### Jellyfin or Plex

Settings → **Media server** (or `"media_server": "plex"` in the settings
file, or `rox-cli library init --server plex`) chooses whose naming is used:

| | Jellyfin | Plex |
|---|---|---|
| Film or series folder | `Heat (1995) [tmdbid-949]` | `Heat (1995) {tmdb-949}` |
| A second cut of a film | `… [tmdbid-949] - Extended Cut.mkv` | `… {tmdb-949} {edition-Extended Cut}.mkv` |
| Bonus features | `featurettes`, `extras`, … | `Featurettes`, `Other`, … |

Episodes are named the same for both (`Season 02/Friends (1994) S02E03.mkv`).

Changing the setting affects what is filed from then on. Nothing already in
the library is renamed, and a film or series that already has a folder, under
either kind of tag, keeps using it, so nothing is filed twice.

For Plex:

- Set the Plex library to use the **Plex Movie** / **Plex TV Series** agent,
  which reads the `{tmdb-…}` tag. For a series, choose **The Movie Database**
  for episode ordering in the show's settings if its episodes come out in a
  different order from the discs.
- Plex shows each cut of a film as a separate edition only with Plex Pass.
  Without it the cuts are still kept together under the one film.
- A folder with no id tag in its name (`Heat (1995)`) is not recognised as
  the same film, so a library named by hand may gain a second, tagged folder
  for a film it already has.

### Telling your server, and notifications

Settings → **Telling other apps** has two optional addresses, also usable by
`rox-cli` through the settings file:

- **Jellyfin server** (`jellyfin_url`, `jellyfin_api_key`): after filing,
  RoxTheRipper asks the server to scan its libraries, so a disc shows up
  within a minute or so. Make the key in Jellyfin under Dashboard → API Keys.
  The whole library is scanned rather than the new folders, because the
  server often sees them under other names (a share that is `/Volumes/Media`
  here may be `/media` there); Jellyfin's scan only reads what changed.
- **Plex server**: click **Sign in with Plex**. Your browser opens plex.tv,
  you approve RoxTheRipper there, and it finds your server; with several, you
  choose one. Your Plex password never passes through RoxTheRipper, and only
  the chosen server's own token is kept (`plex_url`, `plex_token`). From a
  terminal, `rox-cli plex` does the same and `rox-cli plex --sign-out`
  forgets the server. After filing, every library on the server is scanned,
  for the same reason as with Jellyfin.
- **Webhook** (`webhook_url`): every notification (a disc filed, needing
  review, failed or waiting for its library) is also sent as JSON:

  ```json
  {"app": "RoxTheRipper", "kind": "done", "title": "Filed: Heat (1995)",
   "body": "Saved in Movies.", "job_id": "1794917861-heat",
   "content": "Filed: Heat (1995): Saved in Movies.", "text": "…the same…"}
  ```

  `content` and `text` carry the message in the fields Discord and Slack read,
  so their webhook addresses work as they are.

### If the app closes in the middle of a rip

If the app is closed unexpectedly (a crash, or something stopping it) while
MakeMKV is copying a disc, MakeMKV may carry on by itself. When the app opens
again it waits for that copy to finish, showing its progress, then checks the
file's running time against the disc, as it does after every rip. A complete
file is filed as normal and the disc ejected; a partial one is deleted and the
disc ripped again.

### Still to come

- Optional compression after ripping (the setting exists but does nothing
  yet).
- Updating itself, and signed, notarised downloads.
- Renaming a whole library from one media server's style to the other's.
- Testing on Windows and Linux.

## Command-line tool

`rox-cli` does what the app does, from a terminal. It shares the app's
settings file, so if you have set up the app it is ready to go.

To install it, download the `rox-cli_<version>_<system>` archive for your
system from the
[Releases page](https://github.com/garbit/rox-the-ripper/releases/latest),
unpack it and put `rox-cli` somewhere on your `PATH` (such as
`/usr/local/bin`). On a Mac, the first run is blocked because it is not
notarised; allow it once with `xattr -d com.apple.quarantine rox-cli`. To
build it from source instead, install Rust and run
`cargo install --path crates/rox-cli` from this folder.

The first time it runs, and after each update, it shows the
[legal notice](LEGAL.md) and asks you to type `I accept`. In scripts, accept it
beforehand with `rox-cli legal --accept`.

Without the app, set it up once:

```sh
rox-cli install-makemkv             # macOS: download, check and install MakeMKV
export ROX_TMDB_KEY=<your TMDB key> # or "tmdb_credential" in the settings file
rox-cli library init                # create and mark the library folders
rox-cli library show                # check which folders are in use
rox-cli plex                        # optional: sign in with Plex, so it scans after each disc
```

`library init` takes `--movies`, `--shows` and `--staging` to choose the
folders, and `--server plex` to name files for Plex instead of Jellyfin. The settings file is `settings.json` in
`~/Library/Application Support/rox-the-ripper/` on macOS,
`~/.config/rox-the-ripper/` on Linux and `%APPDATA%\rox-the-ripper\` on
Windows; `--settings <file>` uses another.

Then, with a disc in the drive:

```sh
rox-cli run              # identify, rip, file, open the tray
rox-cli run --watch      # the same, disc after disc; Ctrl-C stops
```

The steps are also available one at a time:

```sh
rox-cli drives                 # list drives and loaded discs
rox-cli scan                   # show a disc's titles
rox-cli identify               # what is this disc, and where would it go?
rox-cli rip --title 0 --out ./out
rox-cli eject                  # open the tray
```

To file a folder of rips you already have:

```sh
rox-cli organise ~/old-rips            # preview; changes nothing
rox-cli organise ~/old-rips --apply    # file the rows marked ready
rox-cli organise --undo                # put them back
```

When it cannot decide what a file is, name it yourself:

```sh
rox-cli file ~/old-rips/BABE/A1_t00.mkv --movie 9598
rox-cli file ep.mkv --series 1668 --season 2 --episode 3
```

The numbers are TMDB ids, shown in the address of a film's or series' page on
themoviedb.org.

Add `--json` for machine-readable output; `rox-cli help` lists every command
and option. `rox-cli` exits with 0 when everything was done, 1 when it
failed, and 2 when only part was done (some files could not be filed or put
back). Close the MakeMKV window, and quit the app, before using the drive from
`rox-cli`: only one program can use the drive at a time.

## Development

All logic lives in `crates/rox-core`, which has no user-interface code, so the
desktop app and `rox-cli` share one implementation. The app is in `src-tauri`
(a thin [Tauri](https://tauri.app) shell) and `src` (the window, in React).

```sh
pnpm install
pnpm tauri dev       # run the app, reloading as you edit
pnpm tauri build     # build the app and installers for this system
pnpm dev             # just the window, in a browser, against scripted data
pnpm demo            # rebuild the website's demo into docs/demo
cargo run -p rox-cli -- <command>   # rox-cli from source
```

Before committing:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
pnpm build           # type-checks and builds the window
```

`pnpm dev` needs no drive: open `http://localhost:1420/?scene=ripping` (or
`scanning`, `unlocking`, `identifying`, `unsure`, `drives`, `drives2`, `drives4`, `drivessame`, `drivespaused`, `drivesnaming`, `failed`, `reviewin`, `filingmany`, `waiting`, `setup`,
`nomakemkv`, `finished`, `paused`, `filing`, `offline`, `wholedisc`, `nodrive`, `closed`, `loading`, `expired`,
`keyexpired`, `keylapsed`, `trouble`, `legal`, `empty`, `episodes`, `extras`, `bluray`) to see a screen in that state, and add
`&theme=light` to see it in light mode.

The website's demo is the same scripted window, built as a page by `pnpm demo`.
Its built files in `docs/demo` are committed, because the site is served from
`docs/`, so run `pnpm demo` again after changing the window or the script in
`src/lib/mock.ts`. The films in that script are free to show (see
`src/lib/mock-posters/CREDITS.md`); keep it that way, since the demo is public.

### Testing alongside your own copy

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

### Making a release

The Release workflow runs on GitHub, so the repository needs to be pushed
there first.

1. Set the new version in `Cargo.toml` (`[workspace.package]`) and
   `package.json`, and commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0` (a tag such as
   `v0.2.0-rc.1` makes a pre-release).

The workflow then builds the downloads on GitHub's macOS, Windows and Linux
machines: a universal DMG, a Windows installer, Linux AppImage, `.deb` and
`.rpm` for x86-64 and ARM, and `rox-cli` for each. Each one is installed and
started on a clean machine before anything is published, and the release
appears only when every platform has passed. A tag that does not match the
version in both files is refused.

To rehearse without publishing, run the workflow by hand (Actions → Release
→ Run workflow); the files are kept on the run's page for a week. The same
steps run locally, for this machine's platform:

```sh
scripts/release/build.sh macos-universal       # or windows-x64, linux-x86_64, linux-aarch64
scripts/release/smoke-test.sh macos-universal
```

The build needs [cargo-about](https://github.com/EmbarkStudios/cargo-about)
(`cargo install --locked cargo-about --features cli`). It lists the licence
of every Rust crate and JavaScript package built in, as
`THIRD-PARTY-LICENSES.txt`, which goes inside the app and beside `rox-cli`;
About in the app shows where it is. A crate under a licence that
`about.toml` does not accept stops the build, so add a licence there only
after reading it.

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
  no decryption keys. Copying needs MakeMKV, separate software you licence
  yourself from its publisher; RoxTheRipper does not include it. On request,
  it downloads MakeMKV's official installer from makemkv.com for you.
- It does not share, upload or distribute video, and collects no data about
  you. It sends search terms to TMDB, and only if you turn them on, a disc
  fingerprint to TheDiscDB and messages to your Jellyfin or Plex server or
  webhook. Signing in with Plex happens on plex.tv. Only when you press
  **Work it out from the subtitles**, it signs in to OpenSubtitles with the
  account you gave it and asks for a series' subtitles.
- Copying discs, even ones you own, is unlawful in some countries (the United
  Kingdom, for example, has no private-copying exception). Checking that your
  use is lawful is your responsibility; nothing here is legal advice.
- The software comes as is, with no warranty, and its authors accept no
  liability for how it is used.

Read the full [legal notice](LEGAL.md) before using it. By installing or
using RoxTheRipper you accept it.

This product uses the TMDB API but is not endorsed or certified by TMDB.
RoxTheRipper is not affiliated with MakeMKV, MKVToolNix, Jellyfin, Plex, TMDB,
TheDiscDB, OpenSubtitles or any rights holder.

## Licence

MIT. See [LICENSE](LICENSE). The open-source components RoxTheRipper is built
from keep their own licences, listed in the `THIRD-PARTY-LICENSES.txt` that
comes with each download.
