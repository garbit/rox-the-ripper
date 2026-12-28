# Installing RoxTheRipper

How to install the app, what happens the first time it opens, and how to
update it. To build it yourself, see [Development](development.md).

## Download

Download the latest version from the
[Releases page](https://github.com/garbit/rox-the-ripper/releases/latest):

| System | File |
|---|---|
| macOS (Apple silicon and Intel) | `RoxTheRipper_<version>_macos-universal.dmg` |
| Windows 10 and 11 (64-bit) | `RoxTheRipper_<version>_windows-x64-setup.exe` |
| Ubuntu, Debian, Mint | `RoxTheRipper_<version>_linux-amd64.deb` (`arm64` for ARM) |
| Fedora, openSUSE | `RoxTheRipper_<version>_linux-x86_64.rpm` (`aarch64` for ARM) |
| Any other Linux | `RoxTheRipper_<version>_linux-x86_64.AppImage` (`aarch64` for ARM) |

- **Windows**: run the installer. It is not signed yet, so Windows may show
  "Windows protected your PC": click **More info**, then **Run anyway**.
- **Linux**: install the `.deb` or `.rpm` with your package manager, or make
  the AppImage executable (`chmod +x`) and run it.

### Opening it on a Mac

The app is not signed with an Apple Developer ID or notarised by Apple yet,
so macOS will not open it until you say it may:

1. Open the DMG, click **Agree**, and drag RoxTheRipper into Applications.
2. Open RoxTheRipper from Applications. macOS says it could not verify that
   the app is free of malware. Click **Done**, not **Move to Bin** (or
   **Trash**).
3. Open **System Settings → Privacy & Security**, scroll down to
   **Security**, and click **Open Anyway** beside the line saying
   RoxTheRipper was blocked. The button is there for about an hour after
   step 2; if it has gone, open the app again.
4. Click **Open Anyway** in the box that appears, and enter your password or
   use Touch ID.

After that it opens like any other app. macOS asks again when you install a
new version. On macOS 14 or earlier, you can instead Control-click the app in
Applications, choose **Open**, then **Open** again.

If you would rather use Terminal, this takes away the mark macOS puts on
downloaded files, and does the same as steps 2 to 4:

```sh
xattr -dr com.apple.quarantine /Applications/RoxTheRipper.app
```

Windows and Linux are untested so far. `SHA256SUMS` on the Releases page
lists each file's checksum.

## First run

The app walks you through everything else:

1. **Legal notice.** Read it to the end and tick the box to accept it, or
   quit. It appears again after any update that changes it.
2. **Setup**, three things to do once:
   - **MakeMKV**, the free program that reads discs. On a Mac, **Install
     MakeMKV for me** downloads it from makemkv.com, checks it against the
     checksum MakeMKV publishes and puts it in Applications; on Windows and
     Linux the app opens MakeMKV's download page. Installing it means
     accepting MakeMKV's own licence. MakeMKV is free while in beta, using
     the key MakeMKV posts
     [on its forum](https://forum.makemkv.com/forum/viewtopic.php?t=1053), or
     you can buy a licence. Most DVDs need no key; to add one, click **Enter
     a MakeMKV key…** in Setup, paste it and click **Register**. The beta
     key runs out every month or two. When it does,
     RoxTheRipper tells you (and your webhook), keeps ripping the discs
     MakeMKV still reads without a key, and holds any disc MakeMKV refuses in
     the drive until you paste the new key into Setup.
   - **A TMDB key**, which RoxTheRipper uses to name discs. About five
     minutes, and Setup shows each step:
     1. Make a free account at
        [themoviedb.org](https://www.themoviedb.org/signup) and confirm the
        email it sends.
     2. On [TMDB's API page](https://www.themoviedb.org/settings/api)
        (Settings → API), request a key as a **Developer**. The form asks
        what the key is for; Setup has answers ready to copy (type of use
        Personal, application name RoxTheRipper, application URL
        `http://localhost`, and a one-line summary).
     3. Copy the **API Read Access Token** from that page (the shorter
        **API Key** works too) and paste it into Setup. The app checks it
        with TMDB before saving it. To change it later, open Setup again.
   - **Your library folders**: where films and series are filed (point these
     at your Jellyfin or Plex libraries; an external drive or network share
     is fine), whether to name files for Jellyfin or for Plex,
     and a staging folder on a disk inside the computer where rips land first
     (allow 5 to 8 GB per DVD, or 20 to 40 GB per Blu-ray). Once you've
     chosen a films folder, Setup offers a TV folder beside it (one called
     TV, TV Shows, Series or Shows, or a new Shows folder), and makes or
     uses it only when you confirm. It offers one only while the TV folder
     in your settings isn't there: one that is there but not chosen yet is
     offered as it is. When the films folder is a whole drive or share
     (such as `/Volumes/Movies`), nothing beside it is offered, and you're
     asked to choose your TV folder. A folder on a drive or share that isn't
     connected, or on a share that has stopped answering, is shown as not
     connected, with a Reconnect button, and no folder is made in its place.
     Reconnect says which folder it couldn't reach. On Linux, a plain folder
     under `/mnt` is used like any other folder; only a disk that should be
     mounted there and isn't counts as not connected. That includes a folder
     that is itself where a disk listed in `/etc/fstab` is mounted, such as a
     films folder at `/mnt/nas`: while the disk isn't mounted, its empty
     folder isn't taken for your films. A disc isn't copied
     (whole or title by title) while the staging folder's disk isn't
     connected, and `rox-cli library init` makes nothing in that case.

   On a Mac, Setup also offers to stop DVD Player opening by itself when a
   disc goes in, so nothing competes for the drive.
3. Click **Start ripping** and put a disc in. Nothing touches the drive before
   this.

Only one program can use the drive at a time, so close MakeMKV's own window
while RoxTheRipper is running.

## Update

RoxTheRipper looks for a newer version now and then, and says so in the
sidebar when one is out. **About** shows the version you have, and **Check
for updates** looks straight away. Nothing is downloaded until you choose
**Update**: then the new version is downloaded, and installed once no disc is
being ripped or filed and no folder is being organised (no new disc is started
meanwhile). The app opens again by itself as the new version. You are asked
to accept the legal notice again only if the update changes its wording. On Windows the installer's progress window
shows while it does that; on Linux a `.deb` or `.rpm` install asks for your
password.

Turn the checks off, or have release candidates offered as well, under
**Settings → Updates**.

The first release candidate, 0.1.0-rc.1, can't update itself. To move from
it, or to update by hand:

1. Wait until no disc is being ripped and no folder is being organised.
   Quitting mid-rip stops the rip (the app asks first), and that disc has to
   be ripped again from the start. Quitting while Organise is moving files,
   while an Organise is being undone, or while a film or show you changed is
   being renamed stops it part-way, and it asks first too, however you quit.
2. Quit the app.
3. Download the new version from the
   [Releases page](https://github.com/garbit/rox-the-ripper/releases/latest)
   and install it over the old one (on a Mac, drag it into Applications and
   choose **Replace**).

Settings, the job history and your library are kept outside the app, so they
carry over. Settings live in a `rox-the-ripper` folder in
`~/Library/Application Support/` on macOS, `%APPDATA%` on Windows and
`~/.config/` on Linux.
