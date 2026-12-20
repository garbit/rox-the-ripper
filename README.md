# RoxTheRipper

Feed it DVDs; get a tidy [Jellyfin](https://jellyfin.org) or
[Plex](https://www.plex.tv) library.

**[Website](https://garbit.github.io/rox-the-ripper/)** ·
**[Try the demo](https://garbit.github.io/rox-the-ripper/demo/)** ·
**[Download](https://github.com/garbit/rox-the-ripper/releases/latest)**

![A disc goes in; RoxTheRipper reads it, identifies it as The General (1926), copies it and files it, and the film appears in the Library](docs/img/demo.gif)

RoxTheRipper opens the drive tray, waits for a disc, rips it with your copy
of [MakeMKV](https://www.makemkv.com), names it using
[TMDB](https://www.themoviedb.org), and files it where your media server
expects:

```
Movies/Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv
```

Then the tray opens for the next disc.

The [demo](https://garbit.github.io/rox-the-ripper/demo/) runs in your
browser: it is scripted and touches no drive or files. The recording above is
sped up; a real DVD takes about half an hour.

> **Early development, macOS first.** It is in daily use on a Mac for films on
> DVD and Blu-ray. Windows and Linux builds are untested. See
> [what has been tested](docs/usage.md#what-has-been-tested).

## Core features

- **Rips a whole stack, unattended.** Disc after disc, in one drive or
  several at once; the tray opens when it is ready for the next.
- **Names and files everything for you.** Films, TV episodes and box sets
  are looked up on TMDB and filed the way Jellyfin or Plex expect.
- **Never stalls on a disc it is unsure of.** The disc is still ripped and
  waits in a review list for you to name later.
- **Keeps only the tracks you want.** Choose the audio and subtitle
  languages once.
- **Knows what you already have.** It skips a disc that is already in the
  library, offers to replace a DVD copy with a Blu-ray's, and joins a film
  that came on several discs into one file.
- **Tidies the rips you already made.** It renames and files existing video
  files, with a preview first and an undo.
- **Tells your server, and you.** It asks Jellyfin or Plex to scan after
  each disc, and can notify Discord, Slack or any webhook.
- **Works from a terminal too**, as `rox-cli`.

The [website](https://garbit.github.io/rox-the-ripper/) shows each of these
with screenshots, and the rest of what it does.

## Install

1. Download the app for your system from the
   [Releases page](https://github.com/garbit/rox-the-ripper/releases/latest).
2. Open it, accept the legal notice and follow Setup. It needs MakeMKV (on a
   Mac it can install it for you), a free TMDB key and your library folders.
3. Click **Start ripping** and put a disc in.

The downloads are not signed yet, so macOS and Windows ask you to approve the
app the first time: see [Installing](docs/install.md).

## Documentation

| | |
|---|---|
| [Installing](docs/install.md) | Downloads, first run and Setup, updating |
| [Using it](docs/usage.md) | What happens to each disc, and what to do when it needs you |
| [Jellyfin, Plex and notifications](docs/media-servers.md) | Naming, server scans, webhooks |
| [Command-line tool](docs/cli.md) | Installing and using `rox-cli` |
| [Development](docs/development.md) | Building from source, testing, making a release |

## Legal

RoxTheRipper is for making personal copies of discs you own, where the law
where you live allows it, and for filing video files you already have.
Copying a disc, even one you own, is unlawful in some countries, including
the United Kingdom; checking that your use is lawful is your responsibility.

It contains no code that decrypts discs or gets around copy protection, and
no decryption keys: copying needs MakeMKV, separate software you licence
yourself. It comes as is, without warranty. Read the
[legal notice](LEGAL.md) before using it; by installing or using
RoxTheRipper you accept it.

This product uses the TMDB API but is not endorsed or certified by TMDB.
RoxTheRipper is not affiliated with MakeMKV, MKVToolNix, Jellyfin, Plex, TMDB,
TheDiscDB, OpenSubtitles or any rights holder. The posters in the demo are
[credited here](src/lib/mock-posters/CREDITS.md).

## Licence

MIT; see [LICENSE](LICENSE). The open-source components it is built from keep
their own licences, listed in the `THIRD-PARTY-LICENSES.txt` that comes with
each download.
