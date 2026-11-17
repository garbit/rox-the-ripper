## Download

| System | File |
|---|---|
| macOS (Apple silicon and Intel) | `Rox-the-Ripper_VERSION_macos-universal.dmg` |
| Windows 10 and 11 (64-bit) | `Rox-the-Ripper_VERSION_windows-x64-setup.exe` |
| Ubuntu, Debian, Mint | `Rox-the-Ripper_VERSION_linux-amd64.deb` (`arm64` for ARM) |
| Fedora, openSUSE | `Rox-the-Ripper_VERSION_linux-x86_64.rpm` (`aarch64` for ARM) |
| Any other Linux | `Rox-the-Ripper_VERSION_linux-x86_64.AppImage` (`aarch64` for ARM) |

`rox-cli_…` files are the command-line tool on its own. `SHA256SUMS` lists
each file's checksum.

You also need [MakeMKV](https://www.makemkv.com), installed separately, and a
free TMDB API key. The app walks you through both the first time it opens.

### First launch

- **macOS**: open the DMG and drag Rox the Ripper into Applications. This build
  is not notarised by Apple, so the first time you open it macOS says it cannot
  check it. Click **Done**, then open **System Settings → Privacy & Security**,
  scroll down and click **Open Anyway** next to Rox the Ripper. You only do this
  once.
- **Windows**: the installer is not signed yet, so Windows may show "Windows
  protected your PC". Click **More info**, then **Run anyway**.
- **Linux**: install the `.deb` or `.rpm` with your package manager, or make the
  AppImage executable (`chmod +x`) and run it.

Rox the Ripper contains no decryption code; it drives your own copy of MakeMKV.
