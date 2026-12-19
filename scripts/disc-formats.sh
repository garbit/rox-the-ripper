#!/usr/bin/env bash
# List every film in a films folder with the kind of disc it came from, as CSV:
#
#   name,tmdb_id,height,source
#   "The Matrix (1999)",603,576,DVD
#
# The source is told from the picture's height: a DVD is 480 or 576 rows, a
# Blu-ray 1080, a 4K Blu-ray 2160.
#
# Usage: scripts/disc-formats.sh [films-folder] > films.csv
# With no folder, the current one is read. Needs ffprobe (brew install ffmpeg).
set -euo pipefail

cd "${1:-.}"

if ! command -v ffprobe >/dev/null; then
  echo "ffprobe is needed: brew install ffmpeg" >&2
  exit 1
fi

shopt -s nullglob
echo "name,tmdb_id,height,source"
for file in */*.mkv */*.mp4 */*.m4v; do
  folder="${file%%/*}"
  name="$folder"
  id=""
  case "$folder" in
    *"[tmdbid-"*)
      name="${folder% \[tmdbid-*}"
      id="${folder##*\[tmdbid-}"
      id="${id%\]}"
      ;;
  esac
  height=$(ffprobe -v error -select_streams v:0 -show_entries stream=height -of csv=p=0 "$file" </dev/null | head -1 || true)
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
  # A quote inside a name is doubled, as CSV wants.
  printf '"%s",%s,%s,%s\n' "${name//\"/\"\"}" "$id" "$height" "$source"
done
