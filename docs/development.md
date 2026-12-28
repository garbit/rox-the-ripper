# Development

All logic lives in `crates/rox-core`, which has no user-interface code, so the
desktop app and `rox-cli` share one implementation. The app is in `src-tauri`
(a thin [Tauri](https://tauri.app) shell) and `src` (the window, in React).

```sh
pnpm install
pnpm tauri dev       # run the app, reloading as you edit
pnpm tauri build     # build the app and installers for this system
pnpm dev             # just the window, in a browser, against scripted data
pnpm demo            # rebuild the website's demo into website/demo
cargo run -p rox-cli -- <command>   # rox-cli from source
```

Before committing:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
pnpm build           # type-checks and builds the window
```

`pnpm dev` needs no drive: open `http://localhost:1420/?scene=ripping` (or
`scanning`, `unlocking`, `identifying`, `unsure`, `drives`, `drives2`, `drives4`, `drivessame`, `drivespaused`, `drivesnaming`, `failed`, `reviewin`, `filingmany`, `waiting`, `setup`,
`nomakemkv`, `finished`, `paused`, `filing`, `offline`, `wholedisc`, `nodrive`, `closed`, `loading`, `expired`,
`keyexpired`, `keylapsed`, `trouble`, `legal`, `legalchanged`, `empty`, `episodes`, `extras`, `bluray`) to see a screen in that state, and add
`&theme=light` to see it in light mode.

## The website

The website, <https://garbit.github.io/rox-the-ripper/>, is the `website`
folder: one page (`index.html`, `style.css`), its pictures in `img`, and the
demo in `demo`. The guides in `docs` are separate and are read on GitHub.

Pushing a change under `website` to `main` publishes it: the Website workflow
(`.github/workflows/pages.yml`) uploads the folder as it is to GitHub Pages,
with no build step. It can also be run by hand (Actions → Website → Run
workflow). The repository's Pages setting must be **Source: GitHub Actions**.

The page's download links find the newest release by themselves: a script at
the end of `index.html` asks GitHub for the latest release (or, until there is
one, the newest release candidate) and points each link at the matching file,
so the links need no change when a release is published. Two things on the page
are still edited by hand for a new version: the "Version 0.1" text shown until
the script has run, and `softwareVersion` in the structured data near the top.
The script knows the files by the ends of their names, so it has to be changed
together with `scripts/release/expected-assets.sh` if a file is ever renamed.
Without JavaScript, or when GitHub does not answer, every link opens the
Releases page.

The demo is the same scripted window as `pnpm dev`, built as a page by
`pnpm demo`. Its built files in `website/demo` are committed, so run
`pnpm demo` again after changing the window or the script in
`src/lib/mock.ts`. The films in that script are free to show (see
`src/lib/mock-posters/CREDITS.md`); keep it that way, since the demo is public.

## Build from source

Only needed to try changes that are not in a release yet.

On a Mac, install Apple's command-line tools (`xcode-select --install`),
[Rust](https://rustup.rs) and [Node.js 24 or later](https://nodejs.org), run
`corepack enable` to turn on pnpm, then from the repository's folder:

```sh
scripts/install-macos.sh
```

It checks those tools, builds the app, replaces the copy in Applications
(including a downloaded one) and opens it. It refuses to run while the app is
open, so it cannot cut a rip short. Run it again after pulling new code.

On Windows and Linux (on Linux, also install the
[Tauri system packages](https://tauri.app/start/prerequisites/)), run
`pnpm install` and `pnpm tauri build`; the installers are written to
`target/release/bundle/`.

## Testing alongside your own copy

To try the real app while your own copy is open, build the **test copy**:

```sh
pnpm app:test        # target/release/bundle/macos/RoxTheRipper Test.app
```

It has its own name, app ID and program name (`rox-the-ripper-test`), so it
runs alongside the real app, and quitting or stopping it by name cannot reach
the real one. It keeps its own settings and job list too (in a
`rox-the-ripper-test` folder beside the real app's), so it never sees your
rips. Stop a copy you started by its process ID, never by name.

To go further, start either copy with `ROX_CONFIG_DIR=<an empty folder>`
(settings and the job list go there), `ROX_NO_TRAY=1` (never opens the tray)
and `ROX_MAKEMKV_SETTINGS_FILE=none` (leaves MakeMKV's own settings alone).

## Making a release

The Release workflow runs on GitHub, so the repository needs to be pushed
there first.

1. Set the new version in `Cargo.toml` (`[workspace.package]`) and
   `package.json`, and commit.
2. Tag and push: `git tag v0.2.0 && git push origin v0.2.0`.

To put out a release candidate first, leave the version as it is and push a
tag with a suffix, such as `v0.2.0-rc.1`. Its downloads are named and
packaged as version 0.2.0, but the app inside knows it is `0.2.0-rc.1`: it
shows that in About, and updates from it to the release itself. It is
published as a pre-release, which GitHub does not count as the latest
release, so the Download links keep pointing at the last full one, and only
people who turned on **Include pre-releases** in Settings are offered it.

The workflow then builds the downloads on GitHub's macOS, Windows and Linux
machines: a universal DMG, a Windows installer, Linux AppImage, `.deb` and
`.rpm` for x86-64 and ARM, and `rox-cli` for each. Each one is installed and
started on a clean machine before anything is published, and the release
appears only when every platform has passed. A tag that does not match the
version in both files is refused.

To rehearse without publishing, run the workflow by hand (Actions → Release
→ Run workflow); the files are kept on the run's page for a week. The same
steps run locally, for this machine's platform:

```sh
scripts/release/build.sh macos-universal       # or windows-x64, linux-x86_64, linux-aarch64
scripts/release/smoke-test.sh macos-universal
```

The build needs [cargo-about](https://github.com/EmbarkStudios/cargo-about)
(`cargo install --locked cargo-about --features cli`). It lists the licence
of every Rust crate and JavaScript package built in, as
`THIRD-PARTY-LICENSES.txt`, which goes inside the app and beside `rox-cli`;
About in the app shows where it is. A crate under a licence that
`about.toml` does not accept stops the build, so add a licence there only
after reading it.

### Updates

The app updates itself from GitHub's releases (see `src-tauri/src/updates.rs`).
Each download it can update from is signed with a private key, and the app
holds the public half, in `src-tauri/updater-key.pub`, and installs nothing
that does not match it. Every release also carries `latest.json`, written by
`scripts/release/updater-manifest.sh`, naming those downloads and their
signatures.

The private key is kept outside the repository and given to the workflow as
two repository secrets: `TAURI_SIGNING_PRIVATE_KEY` (the key file's contents)
and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` (its password, if it has one). A tag
is not built without them. To make a key, once:

```sh
pnpm tauri signer generate -w ~/.tauri/rox-the-ripper.key
cp ~/.tauri/rox-the-ripper.key.pub src-tauri/updater-key.pub   # then commit it
gh secret set TAURI_SIGNING_PRIVATE_KEY < ~/.tauri/rox-the-ripper.key
gh secret set TAURI_SIGNING_PRIVATE_KEY_PASSWORD               # type the password
```

Keep the key and its password safe. With them lost, no update can be signed,
and everyone would have to download the next version by hand.

To try updating without publishing anything, use the test copy
(`pnpm app:test`), which keeps its own settings. Build it twice with
`ROX_RELEASE_VERSION` set to an older and a newer version and a throwaway
key's public half in `updater-key.pub`. Pack and sign the newer one as the
release script does, and serve its `latest.json` and a one-release copy of
GitHub's release list from a local web server. Then start the older one with
`ROX_TEST_RELEASES_URL` pointing at that list, and check for updates from
About. Only the test copy reads that variable, and only its config allows a
plain `http` address; a real build always asks GitHub over `https`.

macOS builds are signed ad hoc and not notarised, so users approve the app
once in Privacy & Security. To sign and notarise, add these repository
secrets from an Apple Developer account: `APPLE_CERTIFICATE` (the Developer ID
Application certificate as base64 `.p12`), `APPLE_CERTIFICATE_PASSWORD`,
`APPLE_SIGNING_IDENTITY`, `APPLE_ID`, `APPLE_PASSWORD` (an app-specific
password) and `APPLE_TEAM_ID`. The workflow uses them as soon as they exist,
and its test then also requires Gatekeeper to accept the app.
