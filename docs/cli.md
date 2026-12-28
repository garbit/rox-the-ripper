# Command-line tool

`rox-cli` does what the app does, from a terminal. It shares the app's
settings file, so if you have set up the app it is ready to go.

To install it, download the `rox-cli_<version>_<system>` archive for your
system from the
[Releases page](https://github.com/garbit/rox-the-ripper/releases/latest),
unpack it and put `rox-cli` somewhere on your `PATH` (such as
`/usr/local/bin`). On a Mac, the first run is blocked because it is not
notarised; allow it once with `xattr -d com.apple.quarantine rox-cli`. To
build it from source instead, install Rust and run
`cargo install --path crates/rox-cli` from the repository's folder.

The first time it runs, and again only if an update changes its wording, it
shows the [legal notice](../LEGAL.md) and asks you to type `I accept`. In
scripts, accept it beforehand with `rox-cli legal --accept`.

Without the app, set it up once:

```sh
rox-cli install-makemkv             # macOS: download, check and install MakeMKV
export ROX_TMDB_KEY=<your TMDB key> # or "tmdb_credential" in the settings file
rox-cli library init                # create and mark the library folders
rox-cli library show                # check which folders are in use
rox-cli plex                        # optional: sign in with Plex, so it scans after each disc
```

`library init` takes `--movies`, `--shows` and `--staging` to choose the
folders, and `--server plex` to name files for Plex instead of Jellyfin. If
any of the three is on a drive or network share that isn't connected, it
stops and makes nothing, as a folder made there would be on the system disk
instead. The settings file is `settings.json` in
`~/Library/Application Support/rox-the-ripper/` on macOS,
`~/.config/rox-the-ripper/` on Linux and `%APPDATA%\rox-the-ripper\` on
Windows; `--settings <file>` uses another.

Then, with a disc in the drive:

```sh
rox-cli run              # identify, rip, file, open the tray
rox-cli run --watch      # the same, disc after disc; Ctrl-C stops
```

From a film's disc, `rox-cli run` copies the film alone: one cut of it, and
no bonus features. It then lists what else the disc holds, under "Also on the
disc, and not copied". Nothing can be ticked from the terminal. To have a
film's other cuts or its bonus features copied with it every time, put
`"other_cuts": true` or `"extras": true` in the settings file. To fetch them
from a disc you have already ripped, set that and run the disc again: the
film is found in the library and is not copied again, and only what is
missing is copied and filed.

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
