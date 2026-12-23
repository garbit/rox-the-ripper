# RoxTheRipper

Feed it DVDs and Blu-rays; get a tidy [Jellyfin](https://jellyfin.org) or
[Plex](https://www.plex.tv) library.

**[Try it in your browser](https://garbit.github.io/rox-the-ripper/demo/)** ·
**[Website](https://garbit.github.io/rox-the-ripper/)** ·
**[Download](https://github.com/garbit/rox-the-ripper/releases/latest)**

[![A disc goes in; RoxTheRipper reads it, identifies it as The General (1926), copies it and files it, and the film appears in the Library](website/img/demo-dark.gif)](https://garbit.github.io/rox-the-ripper/demo/)

RoxTheRipper opens the drive tray, waits for a disc, rips it with your copy
of [MakeMKV](https://www.makemkv.com), names it using
[TMDB](https://www.themoviedb.org), and files it where your media server
expects:

```
Movies/Heat (1995) [tmdbid-949]/Heat (1995) [tmdbid-949].mkv
```

Then the tray opens for the next disc. The recording above is sped up; a real
DVD takes about half an hour.

> **Early development, macOS first.** It is in daily use on a Mac for films on
> DVD and Blu-ray. Windows and Linux builds are untested. See
> [what has been tested](docs/usage.md#what-has-been-tested).

## Try it before you install

The website, **[garbit.github.io/rox-the-ripper](https://garbit.github.io/rox-the-ripper/)**, is the quickest
way to see whether RoxTheRipper suits you, with nothing to download:

- **[The demo](https://garbit.github.io/rox-the-ripper/demo/)** is the app's own window running in your browser
  on example discs. Put a disc in and watch it go from read to filed, name a
  disc it was unsure of, browse the library, look round Settings. No drive is
  used and no file is touched.
- **[The feature tour](https://garbit.github.io/rox-the-ripper/#features)** shows the app at work, one feature
  and one screenshot at a time.
- **[Setup](https://garbit.github.io/rox-the-ripper/#setup)** covers the ten minutes from download to first
  disc, and the **[FAQ](https://garbit.github.io/rox-the-ripper/#faq)** answers the usual questions: what it
  costs, what leaves your computer, whether ripping is legal where you live.

## Features

These are the ones that matter most; [Using it](docs/usage.md) has the detail.

### Ripping

- **A whole stack, unattended.** The tray opens as soon as a disc is copied,
  and the finished rip is filed in the background, so a slow copy never keeps
  the drive waiting.
- **Several drives at once.** A disc in each, each with its own progress.
- **Only the tracks you want.** It keeps audio in your language and the
  film's original language, and subtitles in your language.
- **The film first.** From a disc with several cuts of a film, one is copied
  as the film. Its other cuts and bonus features are listed while it copies,
  for you to tick; what you tick is copied before the tray opens.
- **Checked before it is filed.** Each rip's running time is compared with
  the disc's, so a partial copy never reaches the library, and free space is
  checked before copying starts.

### Working out what a disc is

- **Named from TMDB.** A disc is matched on its label and running time,
  allowing for European discs that play 4% faster, and the TMDB id goes in
  the name so your server picks the right film.
- **Unsure discs wait for you.** A disc it cannot name with confidence is
  still ripped and goes to a review list, where you pick the film from a
  short list later. The next disc is never held up.
- **TV box sets.** It lays a season's discs end to end against TMDB's episode
  list and numbers the episodes itself; failing that, the season and disc
  number printed on the disc are enough.
- **Subtitle matching.** As a last resort for a TV disc, it reads the
  subtitles off the DVD and compares what is said with
  [OpenSubtitles](https://www.opensubtitles.com) to find the episodes.
  Optional, with your own free account, and nothing is sent until you ask.
- **TheDiscDB lookup.** Optionally asks [TheDiscDB](https://thediscdb.com)
  what each title is, to name discs with useless labels, tell the theatrical
  cut from the others and name bonus features.

### Looking after the library

- **Jellyfin or Plex naming.** Films, episodes and extras are named and
  foldered the way the server you chose reads them.
- **Files straight onto a NAS.** Rips are moved to a network share and read
  back to check the copy. On a Mac, if the share drops out, rips wait and
  RoxTheRipper reconnects it.
- **Knows what you already have.** A disc already in the library is not
  ripped again, and a Blu-ray of a film you have on DVD can replace the old
  copy or sit beside it as a second version.
- **Joins films split over discs** into one file, without re-encoding.
- **Tidies old rips.** Organise a folder renames and files video files you
  already have, with a preview first and an undo.

### Telling your server, and you

- **Server scans.** Jellyfin or Plex is asked to scan as each disc is filed,
  so it shows up within a minute or so.
- **Webhooks.** Every notice (filed, needs review, failed) is posted as
  JSON; Discord and Slack webhook addresses work as they are. See
  [Jellyfin, Plex and notifications](docs/media-servers.md).
- **A command-line tool.** [`rox-cli`](docs/cli.md) does everything the app
  does, with the same settings. Handy on a machine with no screen.

## Install

You need three things: the app, [MakeMKV](https://www.makemkv.com) (the
free program that reads discs) and a free TMDB key (so discs can be named).
The app's Setup screen walks you through the last two.

### 1. Download and open the app

Download the file for your system from the
[Releases page](https://github.com/garbit/rox-the-ripper/releases/latest).
The downloads are not signed yet, so macOS and Windows ask you to approve the
app the first time you open it.

**On a Mac** (`RoxTheRipper_<version>_macos-universal.dmg`, for Apple silicon
and Intel):

1. Open the DMG, click **Agree**, and drag RoxTheRipper into Applications.
2. Open RoxTheRipper from Applications. macOS says it could not verify the
   app. Click **Done**.
3. Open **System Settings → Privacy & Security**, scroll down to **Security**
   and click **Open Anyway** beside RoxTheRipper.
4. Click **Open Anyway** again and enter your password.

macOS asks this once for each version you install. If you would rather use
Terminal, this command does the same as steps 2 to 4:

```sh
xattr -dr com.apple.quarantine /Applications/RoxTheRipper.app
```

**On Windows** (`RoxTheRipper_<version>_windows-x64-setup.exe`): run the
installer. If Windows shows "Windows protected your PC", click **More info**,
then **Run anyway**.

**On Linux**: see [Installing](docs/install.md).

### 2. Do Setup

The app opens on its legal notice. Once you accept it, Setup asks for three
things, once:

- **MakeMKV.** On a Mac, click **Install MakeMKV for me**. On Windows the app
  opens MakeMKV's download page; run its installer, then click **Check
  again**.

  Most DVDs need no MakeMKV key. Blu-rays do once MakeMKV's evaluation period
  ends, and the app tells you when a disc is waiting for one. Copy the free
  beta key from
  [MakeMKV's forum](https://forum.makemkv.com/forum/viewtopic.php?t=1053) (or
  buy one), click **Enter a MakeMKV key…** in Setup, paste it and click
  **Register**. The beta key is replaced every month or two.

- **A TMDB key.** About five minutes:

  1. Make a free account at
     [themoviedb.org](https://www.themoviedb.org/signup) and confirm the
     email it sends.
  2. On [TMDB's API page](https://www.themoviedb.org/settings/api), request
     a key as a **Developer**, for personal use. Setup has answers for the
     form ready to copy.
  3. Copy the **API Read Access Token** from that page and paste it into
     Setup. The app checks it with TMDB before saving it.

- **Your library folders.** Where films and series are filed (your Jellyfin
  or Plex folders; an external drive or network share is fine), which of the
  two to name files for, and a staging folder where rips land first.

Everything else is optional and lives in Settings: scans by Jellyfin or
Plex and webhooks ([how to set them up](docs/media-servers.md)), TheDiscDB
and OpenSubtitles.

### 3. Rip

Click **Start ripping** and put a disc in. Nothing touches the drive before
that.

[Installing](docs/install.md) has more on each step, and on updating.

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
