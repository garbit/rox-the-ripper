# RoxTheRipper

Feed it DVDs; get a tidy [Jellyfin](https://jellyfin.org) or
[Plex](https://www.plex.tv) library.

RoxTheRipper opens the drive tray, waits for a disc, rips it with your copy
of [MakeMKV](https://www.makemkv.com), works out what the disc is using
[TMDB](https://www.themoviedb.org), and files the result under the name your
media server expects:

```
Jellyfin   Movies/Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv
Plex       Movies/Heat (1995) {tmdb-949}/Heat (1995) {tmdb-949}.mkv
```

Then the tray opens again for the next disc. A disc it cannot identify with
confidence is still ripped and waits in a review list, so a stack of discs
never stalls on one awkward label.

![A disc goes in; RoxTheRipper reads it, identifies it as The General (1926), copies it and files it, and the film appears in the Library](docs/img/demo.gif)

That recording is sped up: a real DVD takes about half an hour. Click around
the same thing in the
[demo in your browser](https://garbit.github.io/rox-the-ripper/demo/), which
is scripted and touches no drive or files. The example films' posters are
[credited here](src/lib/mock-posters/CREDITS.md).

> **Status: early development, macOS first.** It is in daily use on a Mac for
> films on DVD and Blu-ray. Windows and Linux builds are untested. Expect
> rough edges; see [what has been tested](docs/usage.md#what-has-been-tested).

## Install

1. Download the app for your system from the
   [Releases page](https://github.com/garbit/rox-the-ripper/releases/latest).
2. Open it, read and accept the legal notice, and follow Setup. It asks for
   three things, once: MakeMKV (on a Mac the app can install it for you), a
   free TMDB key, and your library folders.
3. Click **Start ripping** and put a disc in.

The downloads are not signed yet, so macOS and Windows ask you to approve the
app the first time. [Installing RoxTheRipper](docs/install.md) shows how, and
covers each step of Setup and updating.

## What it does

- Keeps the audio and subtitle languages you choose, and skips a disc that is
  [already in the library](docs/usage.md#what-gets-kept).
- Offers to [replace a DVD copy](docs/usage.md#a-better-copy-of-a-film-you-have)
  with a Blu-ray's, or keep both.
- Files TV discs as episodes, and places the discs of a
  [box set](docs/usage.md#tv-box-sets) against TMDB's episode list.
- [Joins a film](docs/usage.md#films-on-several-discs) that came on several
  discs into one file.
- Files [rips you already have](docs/usage.md#files-you-ripped-earlier), with
  a preview first and an undo.
- Rips in [several drives](docs/usage.md#several-drives) at once.
- Names files for [Jellyfin or Plex](docs/media-servers.md), asks the server
  to scan after each disc, and can send a webhook to Discord, Slack or
  anything else.

## Command line

`rox-cli` does what the app does, from a terminal, and shares its settings:

```sh
rox-cli run --watch            # identify, rip and file disc after disc
rox-cli organise ~/old-rips    # preview filing a folder of existing rips
```

See the [command-line tool](docs/cli.md) for installing it and every command.

## Documentation

- [Installing RoxTheRipper](docs/install.md): downloads, first run, updating
- [Using RoxTheRipper](docs/usage.md): what it does with each disc, and what
  to do when it needs you
- [Jellyfin, Plex and notifications](docs/media-servers.md)
- [Command-line tool](docs/cli.md)
- [Development](docs/development.md): building from source, testing, making
  a release

## Legal

RoxTheRipper is for organising a personal media library: making personal
copies of discs you own, where the law where you live allows it, and filing
video files you already have.

- It contains no code that decrypts discs or circumvents copy protection, and
  no decryption keys. Copying needs MakeMKV, separate software you licence
  yourself from its publisher.
- Copying discs, even ones you own, is unlawful in some countries (the United
  Kingdom, for example, has no private-copying exception). Checking that your
  use is lawful is your responsibility; nothing here is legal advice.
- It comes as is, with no warranty, and its authors accept no liability for
  how it is used.

Read the full [legal notice](LEGAL.md) before using it; it also lists what
the app sends to other services. By installing or using RoxTheRipper you
accept it.

This product uses the TMDB API but is not endorsed or certified by TMDB.
RoxTheRipper is not affiliated with MakeMKV, MKVToolNix, Jellyfin, Plex, TMDB,
TheDiscDB, OpenSubtitles or any rights holder.

## Licence

MIT. See [LICENSE](LICENSE). The open-source components RoxTheRipper is built
from keep their own licences, listed in the `THIRD-PARTY-LICENSES.txt` that
comes with each download.
