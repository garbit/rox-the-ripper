# Jellyfin, Plex and notifications

How files are named for each media server, how RoxTheRipper tells the server
about a new disc, and how it tells you.

## Jellyfin or Plex

Settings → **Media server** (or `"media_server": "plex"` in the settings
file, or `rox-cli library init --server plex`) chooses whose naming is used:

| | Jellyfin | Plex |
|---|---|---|
| Film or series folder | `Heat (1995) [tmdbid-949]` | `Heat (1995) {tmdb-949}` |
| Another cut of a film, when you copy one | `… [tmdbid-949] - Extended Cut.mkv` | `… {tmdb-949} {edition-Extended Cut}.mkv` |
| Bonus features | `featurettes`, `extras`, … | `Featurettes`, `Other`, … |

Episodes are named the same for both (`Season 02/Friends (1994) S02E03.mkv`).

Of a disc with several cuts of a film, one is copied and filed as the film,
under its plain name; the others are copied only when you ask (see
[Other cuts and bonus features](usage.md#other-cuts-and-bonus-features)).

Changing the setting affects what is filed from then on. Nothing already in
the library is renamed, and a film or series that already has a folder, under
either kind of tag, keeps using it, so nothing is filed twice.

For Plex:

- Set the Plex library to use the **Plex Movie** / **Plex TV Series** agent,
  which reads the `{tmdb-…}` tag. For a series, choose **The Movie Database**
  for episode ordering in the show's settings if its episodes come out in a
  different order from the discs.
- Plex shows each cut of a film as a separate edition only with Plex Pass.
  Without it the cuts are still kept together under the one film.
- A folder with no id tag in its name (`Heat (1995)`) is not recognised as
  the same film, so a library named by hand may gain a second, tagged folder
  for a film it already has.

## Telling your server, and notifications

Settings → **Telling other apps** has two optional addresses, also usable by
`rox-cli` through the settings file:

- **Jellyfin server** (`jellyfin_url`, `jellyfin_api_key`): after filing,
  and after Organise a folder moves files or undoes a move, RoxTheRipper
  asks the server to scan its libraries, so a disc shows up (or goes)
  within a minute or so. Make the key in Jellyfin under Dashboard → API Keys.
  The whole library is scanned rather than the new folders, because the
  server often sees them under other names (a share that is `/Volumes/Media`
  here may be `/media` there); Jellyfin's scan only reads what changed.
- **Plex server**: click **Sign in with Plex**. Your browser opens plex.tv,
  you approve RoxTheRipper there, and it finds your server; with several, you
  choose one. Your Plex password never passes through RoxTheRipper, and only
  the chosen server's own token is kept (`plex_url`, `plex_token`). From a
  terminal, `rox-cli plex` does the same and `rox-cli plex --sign-out`
  forgets the server. After filing, and after Organise moves files or undoes
  a move, every library on the server is scanned, for the same reason as
  with Jellyfin.
- **Webhook** (`webhook_url`): every notification (a disc filed, needing
  review, failed or waiting for its library) is also sent as JSON:

  ```json
  {"app": "RoxTheRipper", "kind": "done", "title": "Filed: Heat (1995)",
   "body": "Saved in Movies.", "job_id": "1794917861-heat",
   "content": "Filed: Heat (1995): Saved in Movies.", "text": "…the same…"}
  ```

  `content` and `text` carry the message in the fields Discord and Slack read,
  so their webhook addresses work as they are.
