import { useEffect, useState } from "react";
import { useApp } from "./store";
import type { ShowsSuggestion } from "./types";

/**
 * A TV shows folder to offer beside the films folder, while no TV shows
 * folder has been chosen: one already there (TV, TV Shows, Series, Shows), or
 * a Shows folder that is made only once confirmed. Null when there is nothing
 * to offer, or when it is the folder already set.
 */
export function useShowsSuggestion(): ShowsSuggestion | null {
  const { state, backend } = useApp();
  const { settings, preflight } = state;
  const films = preflight?.checks.find((c) => c.id === "movies");
  const shows = preflight?.checks.find((c) => c.id === "shows");
  // Only for a films folder that was chosen, and a TV one that wasn't: not
  // for one whose disk or share isn't connected, which is still the right one.
  const wanted = films?.status === "ok" && (shows?.code === "not_found" || shows?.code === "unmarked");
  const [suggestion, setSuggestion] = useState<ShowsSuggestion | null>(null);

  useEffect(() => {
    setSuggestion(null);
    if (!wanted) return;
    let live = true;
    backend.suggestShowsFolder(settings.movies_dir).then(
      (found) => {
        if (live) setSuggestion(found && found.path !== settings.shows_dir ? found : null);
      },
      () => {},
    );
    return () => {
      live = false;
    };
  }, [backend, wanted, settings.movies_dir, settings.shows_dir]);

  return suggestion;
}
