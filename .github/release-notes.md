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

You also need [MakeMKV](https://www.makemkv.com) and a free TMDB API key. The
app walks you through both the first time it opens; on a Mac it can download
and install MakeMKV for you.

### First launch

- **macOS**: open the DMG and drag RoxTheRipper into Applications. This build
  is not notarised by Apple, so the first time you open it macOS says it cannot
  check it. Click **Done**, then open **System Settings → Privacy & Security**,
  scroll down and click **Open Anyway** next to RoxTheRipper. You only do this
  once.
- **Windows**: the installer is not signed yet, so Windows may show "Windows
  protected your PC". Click **More info**, then **Run anyway**.
- **Linux**: install the `.deb` or `.rpm` with your package manager, or make the
  AppImage executable (`chmod +x`) and run it.

### Legal

RoxTheRipper is for copying discs you own, where the law where you live
allows it; copying a disc, even one you own, is unlawful in some countries,
and checking that your use is lawful is your responsibility. It contains no
code that decrypts discs or gets around copy protection, does not include
MakeMKV, and comes as is, without warranty. By downloading or using it you
accept the full [legal notice](https://github.com/garbit/rox-the-ripper/blob/main/LEGAL.md).
