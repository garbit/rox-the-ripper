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

> **Status: early development.** The command-line tool can list drives, scan and
> rip a disc, identify a film, and preview how a folder of earlier rips would be
> filed. It has not yet been proven against real discs. The desktop app, TV
> support, and actually moving files into the library are not built yet. Nothing
> here is ready for everyday use.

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

```sh
cargo run -p rox-cli -- drives                 # list drives and loaded discs
cargo run -p rox-cli -- scan --disc 0          # show a disc's titles
cargo run -p rox-cli -- rip --disc 0 --title 0 --out ./out
cargo run -p rox-cli -- eject                  # open the tray

export ROX_TMDB_KEY=<your TMDB key>
cargo run -p rox-cli -- identify --disc 0      # what is this disc, and where would it go?
cargo run -p rox-cli -- organise ~/old-rips    # preview only; changes nothing
```

Add `--json` for machine-readable output. Close the MakeMKV window first: only
one program can use the drive at a time.

## Development

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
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
