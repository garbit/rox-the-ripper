import { useMemo, useState } from "react";
import { Icon } from "../components/Icon";
import { canFileAgain, discardable, filingHeld, JobRow } from "../components/JobRow";
import { Empty, Page } from "../components/ui";
import { passedOver } from "../components/WhichCopy";
import { baseName, dayLabel, jobName, plural } from "../lib/format";
import { normalise, search } from "../lib/fuzzy";
import { useApp } from "../lib/store";
import type { Job } from "../lib/types";

type Filter = "all" | "action" | "filed" | "unfiled";

// Still on the drive: the Rip screen shows these, History does not.
const ON_THE_DRIVE: ReadonlySet<Job["state"]> = new Set(["scanning", "identifying", "ripping"]);

// Ripped and kept in staging, not yet in the library. A rip whose filing was
// stopped is filed again from here, so it must be listed.
const UNFILED: ReadonlySet<Job["state"]> = new Set([
  "needs_review",
  "waiting_for_library",
  "awaiting_part",
  "moving",
  "filing_stopped",
]);

/**
 * Whether a rip waits for you to do something: name one, file one whose filing
 * was stopped or that waits for a next disc, resume filing one that is paused
 * (by itself, or with all filing, `allPaused`), or file again or throw away one
 * that failed with its files still in staging. A rip being filed, or waiting for
 * the library to come back, gets there by itself; one that failed with nothing
 * left in staging, or was cut short, has nothing left to do here.
 */
function needsYou(job: Job, allPaused: boolean): boolean {
  if (job.state === "needs_review" || job.state === "filing_stopped" || job.state === "awaiting_part") return true;
  if (filingHeld(job, allPaused)) return true;
  return job.state === "failed" && (canFileAgain(job) || discardable(job));
}

function matches(job: Job, filter: Filter, allPaused: boolean): boolean {
  if (filter === "filed") return job.state === "done";
  if (filter === "unfiled") return UNFILED.has(job.state);
  if (filter === "action") return needsYou(job, allPaused);
  return true;
}

/** What a rip can be found by: its name, the disc's own names, and the file it was filed as. */
function searchable(job: Job): string[] {
  return [jobName(job), job.label, job.disc_name ?? "", job.target ? baseName(job.target) : ""].filter(Boolean);
}

export function History() {
  const { state } = useApp();
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");

  const allPaused = !!state.status.filing_paused;
  const finished = useMemo(() => state.jobs.filter((job) => !ON_THE_DRIVE.has(job.state)), [state.jobs]);
  const needle = normalise(query);
  const found = useMemo(() => search(needle, finished, searchable), [needle, finished]);
  const days = useMemo(() => {
    const groups: { day: string; jobs: Job[] }[] = [];
    for (const job of finished.filter((j) => matches(j, filter, allPaused) && found.has(j))) {
      const day = dayLabel(job.created_at);
      const last = groups[groups.length - 1];
      if (last?.day === day) last.jobs.push(job);
      else groups.push({ day, jobs: [job] });
    }
    return groups;
  }, [finished, filter, found, allPaused]);

  if (finished.length === 0) {
    return (
      <Page title="History">
        <Empty icon="clock" title="No discs yet">
          Every disc RoxTheRipper finishes with is listed here, with where its film was filed.
        </Empty>
      </Page>
    );
  }

  const done = finished.filter((job) => job.state === "done");
  const skipped = done.filter(passedOver).length;
  // A disc joined onto another has no file of its own: its film is counted once, by the rip it went into.
  const films = done.filter((job) => job.kind === "movie" && !passedOver(job) && !job.joined).length;
  const tv = done.filter((job) => job.kind === "tv").length;
  const unfiled = finished.filter((job) => UNFILED.has(job.state)).length;
  const waiting = finished.filter((job) => needsYou(job, allPaused)).length;
  const filters: { id: Filter; label: string }[] = [
    { id: "all", label: "Everything" },
    { id: "action", label: waiting > 0 ? `Needs action (${waiting})` : "Needs action" },
    { id: "filed", label: "Filed" },
    { id: "unfiled", label: "Not filed yet" },
  ];
  const filed = [films > 0 || tv === 0 ? plural(films, "film") : null, tv > 0 ? plural(tv, "TV disc") : null]
    .filter(Boolean)
    .join(" and ");

  return (
    <Page
      title="History"
      actions={
        <div className="segmented" role="group" aria-label="Show">
          {filters.map((option) => (
            <button
              key={option.id}
              type="button"
              className={filter === option.id ? "segmented--on" : undefined}
              aria-pressed={filter === option.id}
              onClick={() => setFilter(option.id)}
            >
              {option.label}
            </button>
          ))}
        </div>
      }
    >
      <div className="history__bar">
        <p className="muted history__count">
          {filed} filed from {plural(finished.length, "disc")}
          {skipped > 0 && `, ${skipped} passed over as already in your library`}
          {unfiled > 0 && `, ${unfiled} still in staging`}.
        </p>
        <div className="search history__search">
          <Icon name="search" size={15} />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search your rips"
            aria-label="Search your rips"
            spellCheck={false}
          />
        </div>
      </div>
      {days.length === 0 && (
        <p className="muted">
          {query.trim()
            ? `Nothing matches “${query.trim()}”${filter === "all" ? "" : " here. Try Everything"}.`
            : filter === "action"
              ? "Nothing needs you right now."
              : "Nothing to show for this filter."}
        </p>
      )}
      {days.map((group) => (
        <section className="section" key={group.day}>
          <div className="section__head">
            <h2>{group.day}</h2>
          </div>
          <ul className="list list--jobs">
            {group.jobs.map((job) => (
              <JobRow key={job.id} job={job} showDay={false} showTiming openInLibrary />
            ))}
          </ul>
        </section>
      ))}
    </Page>
  );
}
