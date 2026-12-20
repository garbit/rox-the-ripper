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

## Update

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
