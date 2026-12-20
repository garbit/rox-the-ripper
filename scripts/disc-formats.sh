#!/usr/bin/env bash
# List every video in one or more library folders with the kind of disc it
# came from, as CSV:
#
#   name,tmdb_id,kind,height,source,file
#   "The Matrix (1999)",603,film,576,DVD,"The Matrix (1999) [tmdbid-603]/The Matrix (1999) [tmdbid-603].mkv"
#   "Blackadder (1983)",7246,episode,576,DVD,"Blackadder (1983) [tmdbid-7246]/Season 01/Blackadder (1983) S01E01 - The Foretelling.mkv"
#
# The source is told from the picture's height: a DVD is 480 or 576 rows, a
# Blu-ray 1080, a 4K Blu-ray 2160. Videos are found at any depth, so a show's
# episodes in their season folders are listed one to a row. `kind` is
# `episode` for a file named with an episode number (S01E02 or 1x02), `extra`
# for one in an extras folder, and `film` otherwise.
#
# Usage: scripts/disc-formats.sh [folder...] > library.csv
#   scripts/disc-formats.sh /Volumes/media/movies /Volumes/media/tv-shows
# With no folder, the current one is read. Needs ffprobe (brew install ffmpeg).
set -euo pipefail

if ! command -v ffprobe >/dev/null; then
  echo "ffprobe is needed: brew install ffmpeg" >&2
  exit 1
fi

# A value as a CSV field: quoted, with any quote inside it doubled.
quoted() {
  printf '"%s"' "${1//\"/\"\"}"
}

list() {
  local root="$1" file top name id height source kind
  if ! cd "$root"; then
    echo "Can't read $root" >&2
    return 1
  fi
  # Hidden files and folders are left out: a film still being copied in is
  # one (`.Film.mkv.part`). Links are followed, as the app follows them: a
  # film's folder may be a link to one on another drive.
  while IFS= read -r -d '' file; do
    file="${file#./}"
    # Named after the folder at the top; a video loose in the library folder
    # is named after itself.
    top="${file%%/*}"
    if [ "$top" = "$file" ]; then
      top="${file%.*}"
    fi
    name="$top"
    id=""
    case "$top" in
      *"[tmdbid-"*)
        name="${top% \[tmdbid-*}"
        id="${top##*\[tmdbid-}"
        id="${id%%\]*}"
        ;;
    esac
    kind="film"
    case "$(printf '%s' "$file" | tr '[:upper:]' '[:lower:]')" in
      */extras/* | */featurettes/* | */"behind the scenes"/* | */"deleted scenes"/* | */trailers/* | */interviews/* | */shorts/* | */scenes/* | */other/*)
        kind="extra"
        ;;
    esac
    if [[ "${file##*/}" =~ [Ss][0-9]+[Ee][0-9]+|(^|[^0-9])[0-9]{1,2}x[0-9]{2} ]]; then
      kind="episode"
    fi
    # Given with `./` in front: a name with a colon in it would be taken for
    # a web address, and one starting with a dash for an option.
    height=$(ffprobe -v error -select_streams v:0 -show_entries stream=height -of csv=p=0 "./$file" </dev/null | head -1 || true)
    # ffprobe adds a comma after the number for some files (`576,`).
    height="${height%%[!0-9]*}"
    if [ -z "$height" ]; then
      source="unreadable"
    elif [ "$height" -ge 2000 ]; then
      source="4K Blu-ray"
    elif [ "$height" -ge 700 ]; then
      source="Blu-ray"
    else
      source="DVD"
    fi
    printf '%s,%s,%s,%s,%s,%s\n' "$(quoted "$name")" "$id" "$kind" "$height" "$source" "$(quoted "$file")"
  done < <(
    find -L . -mindepth 1 -name '.*' -prune -o -type f \( \
      -iname '*.mkv' -o -iname '*.mp4' -o -iname '*.m4v' -o -iname '*.avi' -o -iname '*.mov' \
      -o -iname '*.ts' -o -iname '*.m2ts' -o -iname '*.mpg' -o -iname '*.mpeg' -o -iname '*.wmv' \
      -o -iname '*.webm' \) -print0 | sort -z
  )
}

echo "name,tmdb_id,kind,height,source,file"
if [ "$#" -eq 0 ]; then
  set -- .
fi
for root in "$@"; do
  # In a subshell, so each folder is read from where the script was run.
  (list "$root")
done
