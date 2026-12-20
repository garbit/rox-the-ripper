# Using RoxTheRipper

What the app does with each disc, and what to do when it needs you. For
naming, server scans and notifications see
[Jellyfin, Plex and notifications](media-servers.md); for the terminal, see the
[command-line tool](cli.md).

## What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. Extras are not ripped. These are settings.

A disc whose film or episodes are already in the library is not ripped again:
the tray just opens.

## A better copy of a film you have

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

## Discs it is not sure about

A disc RoxTheRipper cannot name with confidence is still ripped and waits
under **Needs review**, where you pick the right film and it is filed. For a
TV disc you choose the series and season and give each title its episode
number (or number them in order with one click). A rip whose files you delete
yourself drops out of the list.

A disc read as a film that is really TV, or the other way round, can be
switched in Needs review or while it copies.

## TV box sets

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

## Films on several discs

A long film split over two or more discs can be joined into one file. Name
the first disc's rip in Needs review and choose to keep it for the next disc;
when that disc is ripped it is joined onto the end and the whole film is
filed once. The picture and sound are copied as they are, not re-encoded, and
the joined file's length is checked before it is filed. Joining needs
[MKVToolNix](https://mkvtoolnix.download), installed separately
(`brew install mkvtoolnix` on a Mac).

## Files you ripped earlier

**Organise a folder** files a folder of existing rips. It shows a preview
first and changes nothing until you approve it, and the move can be undone.
Any row of the preview can be put right by hand: choose the film or episode,
rename the file, or leave it where it is. Files that are ready can be moved
while the rest wait for an answer.

## TheDiscDB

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

## Several drives

With more than one drive, the app rips a disc in each at the same time, and
the Rip screen has a row for every drive with its own progress, Stop and Open
tray, marking the drive that needs you (a disc to take out, or one to name).
Each drive's tray opens when its disc is done. With a single drive nothing
changes: RoxTheRipper leaves MakeMKV alone with the drive while it reads a
disc. Two drives at once have been used on real discs; more than two have
so far been tested only against a simulated MakeMKV.

If another program (MakeMKV's own window, or a second copy of RoxTheRipper)
is holding the drive, the app says so rather than failing to open the disc.

## If the app closes in the middle of a rip

If the app is closed unexpectedly (a crash, or something stopping it) while
MakeMKV is copying a disc, MakeMKV may carry on by itself. When the app opens
again it waits for that copy to finish, showing its progress, then checks the
file's running time against the disc, as it does after every rip. A complete
file is filed as normal and the disc ejected; a partial one is deleted and the
disc ripped again.

## What has been tested

RoxTheRipper is in early development, on macOS first. The desktop app and
the command-line tool are in daily use on a Mac with USB drives, ripping and
filing films from DVD and Blu-ray. TV series on DVD, two drives at once and
replacing a DVD copy with a Blu-ray have been used on real discs, but are
newer. TheDiscDB fingerprints, Jellyfin refresh and everything to do with
Plex have only been tested against simulated discs and servers (no Plex
server was available to test against). 4K Ultra HD discs have not been
tried. Windows and Linux build but are untested. Expect rough edges.

## Still to come

- Optional compression after ripping (the setting exists but does nothing
  yet).
- Updating itself, and signed, notarised downloads.
- Renaming a whole library from one media server's style to the other's.
- Testing on Windows and Linux.
