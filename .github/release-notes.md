## Download

| System | File |
|---|---|
| macOS (Apple silicon and Intel) | `RoxTheRipper_VERSION_macos-universal.dmg` |
| Windows 10 and 11 (64-bit) | `RoxTheRipper_VERSION_windows-x64-setup.exe` |
| Ubuntu, Debian, Mint | `RoxTheRipper_VERSION_linux-amd64.deb` (`arm64` for ARM) |
| Fedora, openSUSE | `RoxTheRipper_VERSION_linux-x86_64.rpm` (`aarch64` for ARM) |
| Any other Linux | `RoxTheRipper_VERSION_linux-x86_64.AppImage` (`aarch64` for ARM) |

`rox-cli_…` files are the command-line tool on its own. `SHA256SUMS` lists
each file's checksum.

### First launch

The downloads are not signed yet, so macOS and Windows ask you to approve the
app the first time you open it.

- **macOS**:
  1. Open the DMG, click **Agree**, and drag RoxTheRipper into Applications.
  2. Open RoxTheRipper from Applications. macOS says it could not verify the
     app. Click **Done**.
  3. Open **System Settings → Privacy & Security**, scroll down to
     **Security** and click **Open Anyway** beside RoxTheRipper.
  4. Click **Open Anyway** again and enter your password.

  Or, in Terminal, in place of steps 2 to 4:
  `xattr -dr com.apple.quarantine /Applications/RoxTheRipper.app`
- **Windows**: run the installer. If Windows shows "Windows protected your
  PC", click **More info**, then **Run anyway**.
- **Linux**: install the `.deb` or `.rpm` with your package manager, or make the
  AppImage executable (`chmod +x`) and run it.

### Setup

The app opens on its legal notice, then on Setup, which asks for three
things, once:

- **[MakeMKV](https://www.makemkv.com)**, the free program that reads discs.
  On a Mac the app can download and install it for you. Most DVDs need no
  MakeMKV key; when one is needed, paste the free beta key from
  [MakeMKV's forum](https://forum.makemkv.com/forum/viewtopic.php?t=1053), or
  one you have bought, into Setup.
- **A free TMDB key**, used to name discs. Make an account at
  [themoviedb.org](https://www.themoviedb.org/signup), request a key as a
  Developer on [TMDB's API page](https://www.themoviedb.org/settings/api),
  and paste the **API Read Access Token** into Setup. Setup shows each step.
- **Your library folders**: where films and series are filed.

[Installing](https://github.com/garbit/rox-the-ripper/blob/main/docs/install.md)
has the detail.

### Legal

RoxTheRipper is for copying discs you own, where the law where you live
allows it; copying a disc, even one you own, is unlawful in some countries,
and checking that your use is lawful is your responsibility. It contains no
code that decrypts discs or gets around copy protection, does not include
MakeMKV, and comes as is, without warranty. By downloading or using it you
accept the full [legal notice](https://github.com/garbit/rox-the-ripper/blob/main/LEGAL.md).
