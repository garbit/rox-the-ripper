import { useMemo, useState } from "react";
import { JobRow } from "../components/JobRow";
import { Empty, Page } from "../components/ui";
import { dayLabel } from "../lib/format";
import { useApp } from "../lib/store";
import type { Job } from "../lib/types";

type Filter = "all" | "filed" | "problems";

const FILTERS: { id: Filter; label: string }[] = [
  { id: "all", label: "Everything" },
  { id: "filed", label: "Filed" },
  { id: "problems", label: "Problems" },
];

const OVER: ReadonlySet<Job["state"]> = new Set([
  "done",
  "failed",
  "interrupted",
  "cancelled",
  "discarded",
]);

function matches(job: Job, filter: Filter): boolean {
  if (filter === "filed") return job.state === "done";
  if (filter === "problems") return job.state === "failed" || job.state === "interrupted";
  return true;
}

export function History() {
  const { state } = useApp();
  const [filter, setFilter] = useState<Filter>("all");

  const finished = useMemo(() => state.jobs.filter((job) => OVER.has(job.state)), [state.jobs]);
  const days = useMemo(() => {
    const groups: { day: string; jobs: Job[] }[] = [];
    for (const job of finished.filter((j) => matches(j, filter))) {
      const day = dayLabel(job.created_at);
      const last = groups[groups.length - 1];
      if (last?.day === day) last.jobs.push(job);
      else groups.push({ day, jobs: [job] });
    }
    return groups;
  }, [finished, filter]);

  const filed = finished.filter((job) => job.state === "done").length;

  if (finished.length === 0) {
    return (
      <Page title="History">
        <Empty icon="clock" title="No discs yet">
          Every disc RoxTheRipper finishes with is listed here, with where its film was filed.
        </Empty>
      </Page>
    );
  }

  return (
    <Page
      title="History"
      actions={
        <div className="segmented" role="group" aria-label="Show">
          {FILTERS.map((option) => (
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
      <p className="muted history__count">
        {filed === 1 ? "1 film filed" : `${filed} films filed`} from {finished.length === 1 ? "1 disc" : `${finished.length} discs`}.
      </p>
      {days.length === 0 && <p className="muted">Nothing to show for this filter.</p>}
      {days.map((group) => (
        <section className="section" key={group.day}>
          <div className="section__head">
            <h2>{group.day}</h2>
          </div>
          <ul className="list list--jobs">
            {group.jobs.map((job) => (
              <JobRow key={job.id} job={job} showDay={false} showTiming />
            ))}
          </ul>
        </section>
      ))}
    </Page>
  );
}
