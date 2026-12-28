# Using RoxTheRipper

What the app does with each disc, and what to do when it needs you. For
naming, server scans and notifications see
[Jellyfin, Plex and notifications](media-servers.md); for the terminal, see the
[command-line tool](cli.md).

## What gets kept

By default a rip keeps audio in your language plus the film's original
language, and subtitles in your language only. If the film cannot be
identified, all audio is kept. These are settings.

From a film's disc, only the film is copied. When a disc holds more than one
cut of the film (a director's cut beside the one shown in cinemas, say), one
cut is copied: the theatrical cut when TheDiscDB says which that is,
otherwise the cut that runs as long as TMDB says the film does. The disc's
other cuts and its bonus features are not copied unless you ask for them, so
a disc takes no longer than its film.

A disc whose film or episodes are already in the library is not ripped again:
the tray just opens.

## Other cuts and bonus features

While a film copies, the Rip screen lists what else its disc holds under
**Also on this disc**: the film's other cuts and its bonus features, each
with its length and size. Tick the ones you want. They are copied after the
film, before the tray opens, and filed with it: another cut as a version of
the film (`… [tmdbid-634] - Director's Cut.mkv`), and bonus features beside
it. You can go on ticking until the copying is over. Once the disc is
finished with, the offer is over for that time in the drive.

Bonus features go in the folders your media server uses for each kind
(`featurettes`, `deleted scenes`, `trailers` and so on; `Featurettes`,
`Deleted Scenes`, `Trailers` for Plex) when TheDiscDB says what they are, and
in `extras` otherwise. Trailers for other films, "play all" titles and pieces
of the film itself are left out.

Stopping a rip while its film is copying deletes the rip. Once the film is
copied and what you ticked is being copied after it, **Stop copying** stops
only that: the film is kept and filed, with anything ticked that had already
finished. A ticked item that cannot be read from the disc is marked as not
copied, and the film is filed without it. If the disc itself gives out
partway, nothing more is copied from it: whatever you had ticked and not yet
got is marked as not copied too, and History says what is missing.

If you say **Not this film?** while it copies, nothing more is offered and
nothing more you tick is taken: the rip waits in Needs review to be named,
and there only the film is kept.

Two settings copy these every time, with no ticking:

- **Other cuts** copies every cut of a film and files each as a version of
  it.
- **Bonus features** copies a film's extras and files them beside it.

Both are off to begin with, and both make every disc take longer.

To fetch something later from a disc you have already ripped, turn on the
setting for it (**Other cuts**, **Bonus features** or both) and put the disc
back in. The film is found in the library and is not copied again: only what
is missing is copied and filed. Turn the setting off again afterwards unless
you want it for every disc. This changes nothing about a better copy (see
below): if the disc's film is sharper than the library's, or runs clearly
longer or shorter, the film is ripped as it would be with both settings off,
and the rest can be fetched another time.

A film filed by an older release of the app may have every cut filed as a
version, with none under the film's plain name (`… [tmdbid-348] - Alien 1979
Theatrical Release.mkv`). When the same disc goes back in, each cut still
filed under the name that release gave it counts as filed: the film too, if
its own cut is there. Other versions beside the film, from another disc or
kept as a second copy, are not taken for this disc's film, which is then
copied and filed under its plain name.

A film the app cannot name with confidence is copied as before: every cut,
to choose between in Needs review, and nothing is offered.

## A better copy of a film you have

A disc with a sharper picture than the copy in the library, such as the
Blu-ray of a film filed from its DVD, is ripped. The Rip screen (while it
copies) and Needs review show both copies' picture size, file size and
length, and you choose: replace the library's copy, or keep both, with the
new one filed beside it as a second version. The old copy is deleted only
once the new one is in its place. A disc that was passed over can be ripped
anyway. The Library page can show only what came from Blu-ray, or only from
DVD.

## Discs it is not sure about

A disc RoxTheRipper cannot name with confidence is still ripped and waits
under **Needs review**, where you pick the right film and it is filed. For a
TV disc you choose the series and season and give each title its episode
number (or number them in order with one click). When the app couldn't tell
which of a few series with names like the disc's it is, each of them is
listed to choose from. Under each title is the name TMDB gives the episode it
is numbered as, with a warning when its length doesn't fit that episode or
the season has no such episode (a title whose length isn't known is named but
not checked); these follow each change of series, season or number. A rip whose files you delete yourself
drops out of the list.

To find a film, type its title, with the year after it to narrow it down
(`Alien 1979` or `Alien (1979)`), or paste the address of its page on TMDB.
Typos are allowed for. The first films found show their running times, to
match against the disc.

Titles you don't choose (another cut of the film, say, or a title left without
an episode number) stay in the staging folder until what you chose is filed,
and are deleted then, or with the rest of the rip if you discard it, also
after a restart. So if the film you chose meets a different file under its
name in the library, **Use a different title** in Needs review lets you file
another of the disc's titles instead; one that is the very file the library
has is simply marked as filed. That isn't offered for a film joined from
several discs: joining one disc onto another deletes the titles left out of
either. Until then they count towards the rip's size when you discard
it, and a disc refused for lack of room in staging says how much of it they
take up.

A disc read as a film that is really TV, or the other way round, can be
switched in Needs review or while it copies.

A disc ripped while TMDB couldn't be reached waits in Needs review too, and
**Look them all up again** above the list looks up every such rip at once. If
TMDB refuses your key, wherever it was asked (a disc, a search, Organise),
Setup, Settings and the sidebar say "TMDB refused your key". Discs are still
ripped and wait in review; once you enter a key TMDB accepts, every rip that
waited is looked up again by itself. If TMDB can't be reached to check the new
key and you save it anyway, the rips keep waiting and Setup and Settings say
"Your new key hasn't been checked yet" until TMDB has been asked with it,
even after a restart: **Check it now**, or look the rips up again. If TMDB
turns it away when you check it, they say it refused your key. Removing the key
takes the warning with it, after a restart too. When looking them all up
again finishes, it says what came of each rip, including any that were looked
up but couldn't be filed, and why.

On the Library page, **Wrong film? Change it** files a film under the film it
really is. A film that sits loose in the films folder, with no folder of its
own, is moved into the folder named the usual way, made for it if the film
doesn't have one yet, with any subtitles named after it. Nothing already in the
library is replaced: if something is already there under the new name, the
film and its subtitles stay where they were. While a film or show is being
changed, the sidebar says so, and Organise waits for it before moving files.

## TV box sets

The discs of a box set often share one label, and episodes of one length
could sit anywhere in a series, so such discs cannot be placed one at a time.
RoxTheRipper lays the discs of one series that are waiting in review end to
end against TMDB's episode list, and files them all when they fit in exactly
one way and nothing can be missing at either end: the run of discs starts at
the season's first episode, straight after an episode in your library, or
with a disc you have placed yourself, and it ends at the season's last
episode, straight before an episode in your library, or with a disc you have
placed yourself. Otherwise they wait in Needs review with their closest fit
filled in, because a disc that is not there yet leaves a gap their running
times cannot show. A disc that fits with none of the others is left in Needs
review by itself, so the rest still file, and it loses any guess that falls
on episodes now in your library. A disc stopped partway with its episodes
kept, or with episodes that could not be read, is never placed with the
others, as it leaves no room for what it is missing: number its episodes
yourself in Needs review. When the discs cannot be placed, give the season
and disc number printed on each disc, on the Rip screen while it copies or
in Needs review: disc 1 starts its season, and a later disc follows the one
before it. A later disc carries on from your library only when the disc
before it was filed whole under that number, so a disc in between that was
never ripped is not passed over. That goes for a disc whose label gives its
number, such as `S1_D3`, when it is first ripped too: it is filed straight
after your library's last episode of that season only when disc 2 was ripped
and filed whole, ending on that episode. Otherwise it waits in Needs review
with a guess placed after what is already filed. Once you have numbered every disc waiting,
they file as soon as their numbers place them, even with later discs still
to come. A pilot or finale longer than the other episodes is kept as an
episode. When a rip finds episodes that are already filed, Needs review asks
whether to keep the library's files or replace them. That is so also for a
disc filed by itself that met a different file for one of its episodes on
the way in: it waits with its episode numbers, which you can change, and
whatever it had filed before then stays where it went. Nothing in the library
is replaced unless you say so.

Stopping a TV disc partway, once at least one episode is copied, asks whether
to keep what is copied. **Stop and keep the episodes copied** files them, or
leaves them in Needs review, just as if the disc had finished, and History
says which episodes were not copied. **Stop and delete this rip** deletes it,
as stopping a film does. A disc whose episodes are all copied in one run says
which are finished only when that run ends, so it offers **Stop and keep the
episodes copied so far** from the start, and keeps any it finished.

A TV disc placed by itself, to be filed unseen, shows under its progress on
the Rip screen which series and season it will be filed as, and which
episodes, while it copies. If that's wrong, **Not these episodes?** lets the
copy carry on but keeps the disc in Needs review when it finishes, to be
numbered there, instead of filing it; **They are the right episodes** takes
that back. If you then stop it keeping the episodes copied, those wait in
Needs review too. A disc you said this of is not placed with the series'
other discs waiting in review.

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

## History

**History** lists every disc the app has finished with, newest first, and how
many films and TV discs were filed, how many were passed over because the
film was already in your library, and how many rips are still in staging.
Search by a film's name, the disc's label or the file it was filed as.
**Needs action** shows only the rips waiting for you: ones to name, ones
whose filing was stopped, ones waiting for their next disc, and ones that
failed with their files still in staging, to file again or throw away. A rip
that failed with nothing left in staging is listed under Everything only. **Open in Library** on a filed rip shows its film
or show in the Library screen.

A rip that failed says why in a sentence. Where MakeMKV, or the system, said
more than that, **More detail** under it shows those words as written: useful
when reporting a problem. `rox-cli` prints them after the sentence, and so do
the notices for a disc that was only partly ripped.

## The Library

The **Library** screen shows the films and shows in your library folders, with
posters and details from TMDB when you have a TMDB key. A show's details,
which say how many episodes each season has, are fetched again once they are
30 days old, so a show still being made learns about its new episodes. A
film's are kept. **Refresh details** beside a title fetches its details again
straight away.

A show's **Missing** count, and each season's "missing" list, take in every
episode TMDB lists that has already been shown and isn't in your library,
including those after the last one you have. Episodes not shown yet, and
specials, are never counted as missing. Without TMDB details, only the
episodes between the first and last you have are counted.

When the drive or network share your films or TV folder is on isn't
connected, the Rip and Library screens say so in the same words, with
**Reconnect**. On Rip it also says how many rips, and how much, wait in
staging to be filed once it is back.

## Files you ripped earlier

**Organise a folder** files a folder of existing rips. It shows a preview
first and changes nothing until you approve it, and the move can be undone.
Any row of the preview can be put right by hand: choose the film or episode,
rename the file, or leave it where it is. Files that are ready can be moved
while the rest wait for an answer. Moving them, or undoing a move, carries on
if you leave the Organise screen: a strip in the sidebar shows it, under the
one for an update, until it is done. An update you have agreed to waits for
it.

A file that would land on one already in the library waits for you to compare
the two. For a film, **rename this one** keeps both: the film goes into the
same folder under the name you give it. An episode keeps its season and
episode number whatever it is called, so renaming it doesn't help: change it
if it is a different episode, or leave it where it is.

Two files in the folder going to the same place, with nothing in the library
there yet, are told apart the same way: change one if it is something else,
or rename it to keep both. This works for an episode too.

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
name bonus features and sort them by kind, and say which cut of a film is
the theatrical one and what the others are called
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

## A scratched or dirty disc

While a disc copies, the Rip screen says when the drive has trouble reading
it, with how many times so far. The copy carries on, but the file may skip
or freeze where that happened: once it is filed you are told to check that
it plays through. The count is for the whole disc, and is not shown while
MakeMKV opens or unlocks the disc again for its next title. On a TV disc it
is said beside how many episodes are copied, which you can stop and keep. If
the copy stops moving on for 2 minutes while it is
being saved, the Rip screen says "No progress for 2 minutes": the drive may
be stuck on a scratch, and you can stop the rip if it stays stuck (on a TV
disc, keeping the episodes already copied). This is never said while
MakeMKV opens or unlocks a disc, which can take ten minutes or so on a
healthy one. A drive that says nothing new for 10 minutes is stopped, and
the rest of the disc tried. A real scratched disc has not been tried with
this yet.

## If the app closes in the middle of a rip

If the app is closed unexpectedly (a crash, or something stopping it) while
MakeMKV is copying a disc, MakeMKV may carry on by itself. When the app opens
again it waits for that copy to finish, showing its progress, then checks the
file's running time against the disc, as it does after every rip. A complete
file is filed as normal and the disc ejected; a partial one is deleted and the
disc ripped again. A rip you said was the wrong film, or the wrong episodes,
while it copied (**Not this film?** or **Not these episodes?**) waits in Needs
review instead of being filed.

If the app closes after the film was copied, while something you ticked was
being copied after it, the film is kept and filed. A ticked item that was
finished is filed too; one that was not is deleted.

## Which MakeMKV it uses

RoxTheRipper finds MakeMKV in the usual places by itself. To use another
copy, click **Locate…** under MakeMKV in Settings and choose MakeMKV.app (the
program inside it is used), or the `makemkvcon` program itself; anything
that isn't a MakeMKV your computer can run is refused. If the copy you chose
is later moved, deleted or broken by an update, ripping waits and the Rip
screen, Setup and Settings all say "The MakeMKV you chose can't be used":
**Find it for me** goes back to the copy in the usual places. Another copy is never used in its place without asking.

**MakeMKV key** in Settings says whether MakeMKV has a key (given here or in
MakeMKV's own window), and whether MakeMKV has said it expired. **Enter a
key…** gives it a new one: the free beta key from MakeMKV's forum, or one
you bought. On Windows MakeMKV keeps its key where RoxTheRipper can't look,
so a key given in MakeMKV's own window isn't seen there; you are still told
if MakeMKV says the key has run out.

## Room in the staging folder

Setup and Settings show how much room the staging folder's disk has, and
roughly how many DVDs (about 8 GB each) or Blu-rays (about 40 GB each) fit.
A rip is refused when the disc's film needs more room than is free, so when
there isn't room for a DVD they warn you that the next disc will probably be
refused.

## Filing into the library

While a rip is filed, the Rip screen shows how far it has got with a Stop
button. When the library is on another disk or a network share, the file is
copied there, so the row also shows the copying speed and roughly how long
is left, for the file being copied now. A library on the same disk as
staging takes a moment, so it shows no speed.

Up to three rips are filed at once. Any others are listed below them,
waiting their turn, oldest first. You can change what happens:

- **Pause** holds one rip. A copy under way stops where it is, and the rip
  stays listed as Paused until you choose **Resume**. Its copy then carries
  on from where it stopped rather than starting again.
- **Pause filing**, above the list, holds all filing: the copies under way
  stop where they are and nothing new starts until you choose **Resume
  filing**.
- **Skip**, on a rip being copied, lets the next waiting rip go first. Its
  copy stops where it is and carries on once the rips ahead of it have had
  their turn. It is not left paused.
- **File next**, on a waiting rip, moves it to the front of the queue. It
  starts as soon as a copy under way finishes; nothing is cut short for it.
- **Stop** takes the rip out of the queue. It stays in staging, and can be
  filed later from History. Anything already copied for it is thrown away,
  so filing it again starts from the beginning.

Pauses and the order of the queue are kept when the app is closed. A copy
carried on from where it stopped is still read back whole and compared with
the rip before the copy in staging is deleted. If they don't match, it is
copied once more from the start.

A paused rip waits for you, so History lists it under **Needs action**, and
Recent discs and History say "Filing paused" beside it. While a rip is
waiting to be filed, paused or not, you can't rename a film or show in the
Library; resume or stop it first.

## If the app can't start, or a screen breaks

While the app starts it shows "Starting RoxTheRipper". If starting fails, the
window says what went wrong, with **Try again** and **Quit**. If one screen
runs into a problem, only that screen is replaced, by a note saying so and
**Go back to Rip**: the sidebar and the other screens keep working, and
ripping and filing carry on. The problem is written to the app's log.

## What has been tested

RoxTheRipper is in early development, on macOS first. The desktop app and
the command-line tool are in daily use on a Mac with USB drives, ripping and
filing films from DVD and Blu-ray. TV series on DVD, two drives at once and
replacing a DVD copy with a Blu-ray have been used on real discs, but are
newer. TheDiscDB fingerprints, Jellyfin refresh and everything to do with
Plex have only been tested against simulated discs and servers (no Plex
server was available to test against). Copying only the film and offering
the rest of its disc is the newest part, and has so far only been tested
against a simulated MakeMKV. 4K Ultra HD discs have not been tried. Windows
and Linux build but are untested. Expect rough edges.

## Still to come

- Optional compression after ripping (the setting exists but does nothing
  yet).
- Signed, notarised downloads for macOS and Windows.
- Renaming a whole library from one media server's style to the other's.
- Testing on Windows and Linux.
