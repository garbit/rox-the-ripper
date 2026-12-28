import { useEffect, useState } from "react";
import { useApp } from "./store";
import type { ShowsSuggestion } from "./types";

/**
 * A TV shows folder to offer beside the films folder, while the TV shows
 * folder in settings isn't there: one already beside the films (TV, TV Shows,
 * Series, Shows), or a Shows folder that is made only once confirmed. When the
 * films folder is a whole drive or share (/Volumes/Movies), nothing beside it
 * can be a folder, so the TV folder is to be chosen instead. Null when there is
 * nothing to offer, or when it is the folder already set.
 */
export function useShowsSuggestion(): ShowsSuggestion | null {
  const { state, backend } = useApp();
  const { settings, preflight } = state;
  const films = preflight?.checks.find((c) => c.id === "movies");
  const shows = preflight?.checks.find((c) => c.id === "shows");
  // Only for a films folder that was chosen, and a TV one that isn't there:
  // not for one that exists but hasn't been chosen yet, which is offered as it
  // is, nor for one whose disk or share isn't connected, which is still the
  // right one.
  const wanted = films?.status === "ok" && shows?.code === "not_found";
  const [suggestion, setSuggestion] = useState<ShowsSuggestion | null>(null);

  useEffect(() => {
    setSuggestion(null);
    if (!wanted) return;
    let live = true;
    backend.suggestShowsFolder(settings.movies_dir).then(
      (found) => {
        const same = found?.kind === "folder" && found.path === settings.shows_dir;
        if (live) setSuggestion(found && !same ? found : null);
      },
      () => {},
    );
    return () => {
      live = false;
    };
  }, [backend, wanted, settings.movies_dir, settings.shows_dir]);

  return suggestion;
}
