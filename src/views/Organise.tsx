import { useEffect, useState, type FormEvent } from "react";
import { FilmPicker } from "../components/FilmPicker";
import { Icon } from "../components/Icon";
import { Banner, Chip, ConfirmButton, Page, PathText, Poster, useAction, type Tone } from "../components/ui";
import { baseName, plural, relativeTo, runtime, size } from "../lib/format";
import { libraryMoved } from "../lib/libraryVersion";
import { useApp } from "../lib/store";
import type {
  ApplyReport,
  Correction,
  MovieChoice,
  OrganisePlan,
  Proposal,
  ProposalStatus,
  SeriesSummary,
  UndoReport,
} from "../lib/types";

interface Group {
  status: ProposalStatus;
  title: string;
  about: string;
  tone: Tone;
  /** Shown as a count only; the files themselves are not interesting. */
  collapsed?: boolean;
}

const GROUPS: Group[] = [
  { status: "ready", title: "Ready to file", about: "Matched on name and running time.", tone: "ok" },
  {
    status: "needs_choice",
    title: "Needs a choice",
    about: "A likely match was found, but not surely enough to move the file unasked.",
    tone: "warn",
  },
  {
    status: "conflict",
    title: "Already in the library",
    about: "A file is already where this one would go. Nothing is ever replaced.",
    tone: "warn",
  },
  { status: "unmatched", title: "Not identified", about: "Nothing usable to go on.", tone: "muted" },
  {
    status: "unreadable",
    title: "Unreadable",
    about: "Usually a rip that was cut short. These are never moved.",
    tone: "err",
  },
  {
    status: "skipped",
    title: "Left in place",
    about: "Bonus material, duplicates and play-all titles.",
    tone: "muted",
    collapsed: true,
  },
  {
    status: "organised",
    title: "Already organised",
    about: "Already laid out the way your media server expects. Left alone.",
    tone: "muted",
    collapsed: true,
  },
];

type Stage =
  | { at: "start" }
  | { at: "reading"; dir: string }
  | { at: "preview"; plan: OrganisePlan }
  | { at: "moving"; count: number }
  | { at: "moved"; report: ApplyReport; root: string }
  | { at: "undone"; report: UndoReport | null };

// Kept between visits to this screen: a big folder takes a while to read.
let remembered: Stage = { at: "start" };

export function Organise() {
  const { backend, state } = useApp();
  const action = useAction();
  const [stage, setStageState] = useState<Stage>(remembered);
  const setStage = (next: Stage) => {
    // Only a finished stage is worth coming back to.
    remembered = next.at === "reading" || next.at === "moving" ? { at: "start" } : next;
    setStageState(next);
  };

  const choose = async () => {
    const dir = await backend.pickFolder("Choose a folder of earlier rips");
    if (!dir) return;
    const before = stage;
    setStage({ at: "reading", dir });
    const ok = await action.run(async () => {
      setStage({ at: "preview", plan: await backend.organisePreview(dir) });
    });
    if (!ok) setStage(before);
  };

  const apply = async (plan: OrganisePlan, count: number) => {
    setStage({ at: "moving", count });
    const ok = await action.run(async () => {
      setStage({ at: "moved", report: await backend.organiseApply(), root: plan.root });
    });
    libraryMoved();
    // The preview is spent either way: some files may have moved before the failure.
    if (!ok) setStage({ at: "start" });
  };

  // One file given a person's own answer: its row is swapped in, and may move
  // to another group.
  const changed = (row: Proposal) => {
    if (stage.at !== "preview") return;
    const proposals = stage.plan.proposals.map((p) => (p.source === row.source ? row : p));
    setStage({ at: "preview", plan: { ...stage.plan, proposals } });
  };

  const undo = () =>
    void action
      .run(async () => setStage({ at: "undone", report: await backend.organiseUndo() }))
      .finally(libraryMoved);

  const hasKey = Boolean(state.settings.tmdb_credential);
  const busy = stage.at === "reading" || stage.at === "moving" || action.busy;

  return (
    <Page
      title="Organise a folder"
      actions={
        !busy && (
          <>
            {stage.at !== "moved" && (
              <ConfirmButton
                label="Undo last organise"
                confirmLabel="Put its files back"
                cancelLabel="Leave them"
                danger={false}
                onConfirm={undo}
              />
            )}
            {stage.at !== "start" && (
              <button type="button" className="btn" onClick={() => void choose()}>
                Choose another folder…
              </button>
            )}
          </>
        )
      }
    >
      {action.error && <Banner tone="err">{action.error}</Banner>}

      {stage.at === "start" && (
        <div className="intro">
          <div className="intro__icon">
            <Icon name="folder" size={28} />
          </div>
          <h2>File rips you made before</h2>
          <p>
            Point RoxTheRipper at a folder of MakeMKV output or loose video files. It works out which films and
            episodes they are, and shows where each would go in your library.
          </p>
          <p className="muted">You see the whole plan first. Nothing moves until you say so, and it can be undone.</p>
          {!hasKey && <Banner tone="warn">A TMDB key is needed to look things up. Add one in Setup first.</Banner>}
          <button type="button" className="btn btn--primary" disabled={!hasKey} onClick={() => void choose()}>
            Choose a folder…
          </button>
        </div>
      )}

      {stage.at === "reading" && (
        <div className="reading">
          <div className="spinner" aria-hidden="true" />
          <h2>Reading the folder</h2>
          <p className="muted">
            <PathText path={stage.dir} />
          </p>
          <p className="muted">
            Everything is looked up on TMDB, so a big folder can take a few minutes. Nothing is being changed.
          </p>
        </div>
      )}

      {stage.at === "preview" && <Preview plan={stage.plan} onApply={apply} onChanged={changed} />}

      {stage.at === "moving" && (
        <div className="reading">
          <div className="spinner" aria-hidden="true" />
          <h2>Moving {plural(stage.count, "file")} into your library</h2>
          <p className="muted">
            A file going to another disk is copied and checked before the original is removed, so this can
            take a while.
          </p>
        </div>
      )}

      {stage.at === "moved" && <Moved report={stage.report} root={stage.root} onUndo={undo} busy={action.busy} />}

      {stage.at === "undone" && (
        <div className="outcome">
          {stage.report == null ? (
            <Banner tone="info">There's no organise left to undo.</Banner>
          ) : (
            <>
              <h2>
                {plural(stage.report.restored, "file")} put back where{" "}
                {stage.report.restored === 1 ? "it" : "they"} came from
              </h2>
              {stage.report.left.length > 0 && (
                <>
                  <Banner tone="warn">
                    {plural(stage.report.left.length, "file")} could not be put back and{" "}
                    {stage.report.left.length === 1 ? "was" : "were"} left in the library.
                  </Banner>
                  <ul className="list plan__rows">
                    {stage.report.left.map(([path, why]) => (
                      <li className="planrow" key={path}>
                        <div className="planrow__from">
                          <PathText path={path} />
                        </div>
                        <div className="planrow__note">{sentence(why)}</div>
                      </li>
                    ))}
                  </ul>
                </>
              )}
            </>
          )}
        </div>
      )}
    </Page>
  );
}

function Preview({
  plan,
  onApply,
  onChanged,
}: {
  plan: OrganisePlan;
  onApply: (plan: OrganisePlan, count: number) => void;
  onChanged: (row: Proposal) => void;
}) {
  const [asking, setAsking] = useState(false);
  /** The file whose answer is being changed; one at a time. */
  const [editing, setEditing] = useState<string | null>(null);
  /** Groups shown only as a count, opened to see their files. */
  const [opened, setOpened] = useState<Set<ProposalStatus>>(new Set());
  const ready = plan.proposals.filter((p) => p.status === "ready").length;
  const films = plan.proposals.filter((p) => !p.tv && p.candidates.length > 0 && p.status !== "skipped").length;
  const episodes = plan.proposals.filter((p) => p.tv?.series).length;
  const totalBytes = plan.proposals.reduce((sum, p) => sum + (p.size_bytes ?? 0), 0);

  return (
    <div className="plan">
      <div className="plan__summary">
        <h2>
          {plural(plan.proposals.length, "video file")} in <PathText path={plan.root} />
        </h2>
        <p className="muted">
          {[
            films > 0 ? plural(films, "film") : null,
            episodes > 0 ? plural(episodes, "TV episode") : null,
            totalBytes > 0 ? `${size(totalBytes)} in all` : null,
          ]
            .filter(Boolean)
            .join(" · ")}
          {films + episodes > 0 && ". "}
          {ready === 0
            ? "None can be filed without a decision, so there is nothing to move yet."
            : "This is the plan. Nothing has been moved."}
        </p>
      </div>

      {ready > 0 && (
        <div className="plan__apply">
          {asking ? (
            <>
              <span className="plan__apply-text">
                <strong>Move {plural(ready, "file")} out of this folder and into your library?</strong>
                <span>Only the files under “Ready to file”. Nothing is replaced, and you can undo it afterwards.</span>
              </span>
              {/* "Not now" sits where the first button was, so a double click cancels. */}
              <button type="button" className="btn btn--primary" onClick={() => onApply(plan, ready)}>
                Move {plural(ready, "file")}
              </button>
              <button type="button" className="btn" autoFocus onClick={() => setAsking(false)}>
                Not now
              </button>
            </>
          ) : (
            <>
              <span className="plan__apply-text">
                <strong>{plural(ready, "file")} can be filed as shown</strong>
                <span>The rest stay where they are.</span>
              </span>
              <button type="button" className="btn btn--primary" onClick={() => setAsking(true)}>
                File {ready === 1 ? "it" : `these ${ready}`}…
              </button>
            </>
          )}
        </div>
      )}

      {GROUPS.map((group) => {
        const rows = plan.proposals.filter((p) => p.status === group.status);
        if (rows.length === 0) return null;
        const shown = !group.collapsed || opened.has(group.status);
        return (
          <section className="section" key={group.status}>
            <div className="section__head">
              <h2>
                {group.title} <Chip tone={group.tone}>{rows.length}</Chip>
              </h2>
              <span className="muted">{group.about}</span>
              {group.collapsed && (
                <button
                  type="button"
                  className="link"
                  onClick={() =>
                    setOpened((now) => {
                      const next = new Set(now);
                      if (shown) next.delete(group.status);
                      else next.add(group.status);
                      return next;
                    })
                  }
                >
                  {shown ? "Hide" : rows.length === 1 ? "Show it" : "Show them"}
                </button>
              )}
            </div>
            {shown && (
              <ul className="list plan__rows">
                {rows.map((row) => (
                  <PlanRow
                    key={row.source}
                    row={row}
                    plan={plan}
                    editing={editing === row.source}
                    onEdit={(open) => setEditing(open ? row.source : null)}
                    onChanged={(next) => {
                      setEditing(null);
                      onChanged(next);
                    }}
                  />
                ))}
              </ul>
            )}
          </section>
        );
      })}
    </div>
  );
}

/** Files whose answer a person can change. Organised files are left alone and unreadable ones never move. */
const CHANGEABLE = new Set<ProposalStatus>(["ready", "needs_choice", "conflict", "unmatched", "skipped"]);

/** What a file was matched to, with what the file itself says, and a way to put it right. */
function PlanRow({
  row,
  plan,
  editing,
  onEdit,
  onChanged,
}: {
  row: Proposal;
  plan: OrganisePlan;
  editing: boolean;
  onEdit: (open: boolean) => void;
  onChanged: (row: Proposal) => void;
}) {
  const { backend } = useApp();
  const action = useAction();
  const film = row.candidates[0];
  const series = row.tv?.series ?? null;
  const posterPath = series?.poster_path ?? film?.movie.poster_path ?? null;

  let name: string | null = null;
  let kind: string | null = null;
  if (series) {
    const ep = row.tv?.episode;
    const last = row.tv?.last_episode;
    const code =
      row.tv?.season != null && ep != null
        ? `S${String(row.tv.season).padStart(2, "0")}E${String(ep).padStart(2, "0")}${last ? `–E${String(last).padStart(2, "0")}` : ""}`
        : null;
    name = `${series.name}${series.year ? ` (${series.year})` : ""}`;
    kind = code ? `Episode ${code}` : "Episode";
  } else if (film) {
    name = `${film.movie.title}${film.movie.year ? ` (${film.movie.year})` : ""}`;
    kind = "Film";
  }

  const guess = guessFor(row);

  const facts = [
    row.duration_secs != null ? runtime(row.duration_secs) : null,
    row.size_bytes ? size(row.size_bytes) : null,
    film && !series && film.runtime_mins
      ? film.runtime_delta_mins != null && film.runtime_delta_mins < 2
        ? `fits the film's ${film.runtime_mins} min`
        : `film is listed at ${film.runtime_mins} min`
      : null,
    row.embedded_title && row.embedded_title !== name ? `titled “${row.embedded_title}” inside` : null,
  ].filter(Boolean);

  return (
    <li className={`planrow${name ? " planrow--matched" : ""}`}>
      {name && <Poster path={posterPath} title={name} size="sm" />}
      <div className="planrow__main">
        <div className="planrow__what">
          {name && (
            <div className="planrow__name">
              <strong>{name}</strong>
              {kind && <span className="planrow__kind">{kind}</span>}
            </div>
          )}
          {facts.length > 0 && <div className="planrow__facts">{facts.join(" · ")}</div>}
        </div>
        <div className="planrow__where">
        <div className="planrow__from">
          <PathText path={relativeTo(row.source, plan.root)} />
        </div>
        {row.target && (
          <div className="planrow__to">
            <Icon name="arrow" size={14} />
            <PathText path={inLibrary(row.target, plan)} />
          </div>
        )}
        {row.note && <div className="planrow__note">{sentence(row.note)}</div>}
        </div>
      </div>
      {CHANGEABLE.has(row.status) && !editing && (
        <div className="planrow__actions">
          {guess && (
            <button
              type="button"
              className="btn btn--sm"
              disabled={action.busy}
              onClick={() => void action.run(async () => onChanged(await backend.organiseCorrect(row.source, guess)))}
            >
              {action.busy ? "Filing…" : "Yes, file it as shown"}
            </button>
          )}
          <button type="button" className="btn btn--sm btn--quiet" onClick={() => onEdit(true)}>
            {name ? "Change or rename…" : "Say what it is…"}
          </button>
          {action.error && <span className="review__error">{sentence(action.error)}</span>}
        </div>
      )}
      {editing && <RowEditor row={row} onChanged={onChanged} onCancel={() => onEdit(false)} />}
    </li>
  );
}

/**
 * The planner's guess for a file that needs a check, as an answer a person
 * can agree to in one click. Null when there is no whole guess to agree to.
 */
function guessFor(row: Proposal): Correction | null {
  if (row.status !== "needs_choice" || !row.target) return null;
  const series = row.tv?.series;
  if (series && row.tv?.season != null && row.tv.episode != null) {
    return {
      kind: "episode",
      series_id: series.id,
      season: row.tv.season,
      episode: row.tv.episode,
      last_episode: row.tv.last_episode,
    };
  }
  const film = row.candidates[0]?.movie;
  if (!row.tv && film) {
    return {
      kind: "film",
      choice: { tmdb_id: film.id, title: film.title, year: film.year, poster_path: film.poster_path },
    };
  }
  return null;
}

type Mode = "film" | "episode" | "name";

/** The file name of a path without its extension. */
function stem(path: string): string {
  return baseName(path).replace(/\.[^.]+$/, "");
}

/** What to search TMDB for first: the film it was matched to, else what the file says about itself. */
function firstQuery(row: Proposal): string {
  const film = row.candidates[0]?.movie.title;
  if (film) return film;
  if (row.embedded_title) return row.embedded_title;
  // A MakeMKV file is named after its title number; its folder is named after the disc.
  const parts = row.source.split(/[\\/]/);
  const file = stem(row.source);
  const name = /^title_t\d+$/i.test(file) ? (parts[parts.length - 2] ?? file) : file;
  return name.replace(/[._]+/g, " ").trim();
}

/** Give one file a film or episode from TMDB, a file name of its own, or leave it be. */
function RowEditor({
  row,
  onChanged,
  onCancel,
}: {
  row: Proposal;
  onChanged: (row: Proposal) => void;
  onCancel: () => void;
}) {
  const { backend } = useApp();
  const action = useAction();
  const [mode, setMode] = useState<Mode>(row.tv ? "episode" : "film");

  const send = (correction: Correction) =>
    void action.run(async () => onChanged(await backend.organiseCorrect(row.source, correction)));

  const tabs: [Mode, string][] = [
    ["film", "A film"],
    ["episode", "A TV episode"],
    ["name", "File name"],
  ];

  return (
    <div className="planrow__editor">
      <div className="planrow__tabs" role="tablist" aria-label="What to change">
        {tabs.map(([value, label]) => (
          <button
            key={value}
            type="button"
            role="tab"
            aria-selected={mode === value}
            className={`planrow__tab${mode === value ? " planrow__tab--on" : ""}`}
            onClick={() => setMode(value)}
          >
            {label}
          </button>
        ))}
      </div>

      {mode === "film" && (
        <FilmPicker
          candidates={row.tv ? [] : row.candidates}
          initialQuery={firstQuery(row)}
          picked={null}
          onPick={(choice: MovieChoice | null) => choice && send({ kind: "film", choice })}
          limit={6}
          disabled={action.busy}
        />
      )}
      {mode === "episode" && <EpisodeForm row={row} busy={action.busy} onSend={send} />}
      {mode === "name" && <NameForm row={row} busy={action.busy} onSend={send} />}

      {action.error && <p className="review__error">{sentence(action.error)}</p>}
      <div className="planrow__editor-actions">
        <button type="button" className="btn btn--sm btn--quiet" onClick={onCancel}>
          Cancel
        </button>
        {row.status !== "skipped" && (
          <button
            type="button"
            className="btn btn--sm btn--quiet"
            disabled={action.busy}
            onClick={() => send({ kind: "leave" })}
          >
            Leave this file where it is
          </button>
        )}
        {action.busy && <span className="muted">Working it out…</span>}
      </div>
    </div>
  );
}

function EpisodeForm({
  row,
  busy,
  onSend,
}: {
  row: Proposal;
  busy: boolean;
  onSend: (correction: Correction) => void;
}) {
  const { backend } = useApp();
  const searching = useAction();
  const known = row.tv?.series ?? null;
  const [query, setQuery] = useState(known?.name ?? firstQuery(row));
  const [results, setResults] = useState<SeriesSummary[] | null>(null);
  const [series, setSeries] = useState<SeriesSummary | null>(known);
  const [season, setSeason] = useState(String(row.tv?.season ?? 1));
  const [episode, setEpisode] = useState(row.tv?.episode != null ? String(row.tv.episode) : "");
  const [last, setLast] = useState(row.tv?.last_episode != null ? String(row.tv.last_episode) : "");

  const find = (text: string) => {
    if (text.trim()) void searching.run(async () => setResults(await backend.searchSeries(text.trim())));
  };
  const search = (event: FormEvent) => {
    event.preventDefault();
    find(query);
  };
  // With no series to start from, look up what the file is called straight away.
  useEffect(() => (known ? undefined : find(query)), []);
  const number = (text: string) => (/^\d+$/.test(text.trim()) ? Number(text.trim()) : null);
  const seasonNo = number(season);
  const episodeNo = number(episode);
  const lastNo = last.trim() ? number(last) : null;
  const ready = series != null && seasonNo != null && episodeNo != null && episodeNo > 0 && (!last.trim() || lastNo != null);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!ready || series == null || seasonNo == null || episodeNo == null) return;
    onSend({ kind: "episode", series_id: series.id, season: seasonNo, episode: episodeNo, last_episode: lastNo });
  };

  const listed = [...(known && !results?.some((s) => s.id === known.id) ? [known] : []), ...(results ?? [])].slice(0, 6);

  return (
    <div className="planrow__episode">
      <form className="search" onSubmit={search} role="search">
        <Icon name="search" size={15} />
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search TMDB for the series"
          aria-label="Search TMDB for the series"
          spellCheck={false}
        />
        <button type="submit" className="btn btn--sm" disabled={searching.busy || !query.trim()}>
          {searching.busy ? "Searching…" : "Search"}
        </button>
      </form>
      {searching.error && <p className="review__error">{sentence(searching.error)}</p>}
      {results && results.length === 0 && <p className="muted">Nothing found. Try another spelling.</p>}
      {listed.length > 0 && (
        <ul className="choices">
          {listed.map((s) => (
            <li key={s.id}>
              <label className={`choice${series?.id === s.id ? " choice--on" : ""}`}>
                <input
                  type="radio"
                  name={`series-${row.source}`}
                  checked={series?.id === s.id}
                  onChange={() => setSeries(s)}
                />
                <span className="choice__name">{s.name}</span>
                <span className="choice__facts">{s.year ?? ""}</span>
              </label>
            </li>
          ))}
        </ul>
      )}
      <form className="planrow__numbers" onSubmit={submit}>
        <label>
          Season
          <input className="input" inputMode="numeric" value={season} onChange={(e) => setSeason(e.target.value)} />
        </label>
        <label>
          Episode
          <input className="input" inputMode="numeric" value={episode} onChange={(e) => setEpisode(e.target.value)} />
        </label>
        <label title="For a file that holds several episodes in a row">
          <span>
            To episode <span className="muted">(optional)</span>
          </span>
          <input className="input" inputMode="numeric" value={last} onChange={(e) => setLast(e.target.value)} />
        </label>
        <button type="submit" className="btn btn--sm btn--primary" disabled={!ready || busy}>
          File as this episode
        </button>
      </form>
      {!series && <p className="muted">Search for the series and pick it, then give the episode number.</p>}
    </div>
  );
}

function NameForm({
  row,
  busy,
  onSend,
}: {
  row: Proposal;
  busy: boolean;
  onSend: (correction: Correction) => void;
}) {
  const [name, setName] = useState(row.target ? stem(row.target) : "");
  const extension = row.source.match(/\.[^./\\]+$/)?.[0] ?? "";
  if (!row.target) {
    return <p className="muted">Choose the film or episode first: that decides the folder it goes in.</p>;
  }
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (name.trim()) onSend({ kind: "rename", name });
  };
  return (
    <form className="planrow__name-form" onSubmit={submit}>
      <label>
        File name in the library
        <span className="planrow__name-input">
          <input
            className="input"
            value={name}
            onChange={(e) => setName(e.target.value)}
            spellCheck={false}
            autoFocus
          />
          <span className="muted">{extension}</span>
        </span>
      </label>
      <p className="muted">
        It stays in the same folder. Media servers read the film or episode from the folder and the
        episode number, so keep an episode's S01E01 code in its name.
      </p>
      <div>
        <button type="submit" className="btn btn--sm btn--primary" disabled={busy || !name.trim() || name === stem(row.target)}>
          Rename
        </button>
      </div>
    </form>
  );
}

function Moved({
  report,
  root,
  onUndo,
  busy,
}: {
  report: ApplyReport;
  root: string;
  onUndo: () => void;
  busy: boolean;
}) {
  const moved = report.files.filter((f) => f.result.result === "moved");
  const already = report.files.filter((f) => f.result.result === "already_in_library");
  const failed = report.files.filter((f) => f.result.result === "failed");

  return (
    <div className="outcome">
      <h2>
        {moved.length === 0 ? "Nothing was moved" : `${plural(moved.length, "file")} filed into your library`}
      </h2>
      <p className="muted">
        From <PathText path={root} />
        {already.length > 0 &&
          `. ${plural(already.length, "file")} already had an identical copy in the library and stayed where ${already.length === 1 ? "it was" : "they were"}`}
        .
      </p>

      {failed.length > 0 && (
        <>
          <Banner tone="err">
            {plural(failed.length, "file")} could not be moved and {failed.length === 1 ? "is" : "are"} still in the
            folder.
          </Banner>
          <ul className="list plan__rows">
            {failed.map((file) => (
              <li className="planrow" key={file.source}>
                <div className="planrow__from">
                  <PathText path={relativeTo(file.source, root)} />
                </div>
                <div className="planrow__note">
                  {file.result.result === "failed" ? sentence(file.result.reason) : null}
                </div>
              </li>
            ))}
          </ul>
        </>
      )}

      {moved.length > 0 && (
        <>
          <ul className="list plan__rows">
            {moved.map((file) => (
              <li className="planrow" key={file.source}>
                <div className="planrow__to">
                  <Icon name="check" size={14} />
                  <PathText path={file.target} />
                </div>
              </li>
            ))}
          </ul>
          <div className="outcome__actions">
            <button type="button" className="btn" disabled={busy} onClick={onUndo}>
              Undo: put {moved.length === 1 ? "it" : "them"} back
            </button>
            <span className="muted">Read the folder again to deal with what's left in it.</span>
          </div>
        </>
      )}
    </div>
  );
}

/** A target as `Films/…` or `Shows/…`, whichever library it is under. */
function inLibrary(target: string, plan: OrganisePlan): string {
  for (const [name, root] of [
    ["Films", plan.movies_root],
    ["Shows", plan.shows_root],
  ] as const) {
    const inside = relativeTo(target, root);
    if (inside !== target) return `${name}/${inside}`;
  }
  return target;
}

function sentence(note: string): string {
  const text = note.charAt(0).toUpperCase() + note.slice(1);
  return /[.!?]$/.test(text) ? text : `${text}.`;
}
