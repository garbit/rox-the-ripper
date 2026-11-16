import { Icon, type IconName } from "./Icon";

export type DiscMode =
  /** Nothing to show a disc for: no drive, or ripping is blocked. */
  | "absent"
  /** The tray is waiting for a disc. */
  | "inviting"
  /** A disc is there and nothing is reading it. */
  | "still"
  | "spinning"
  /** Dealt with; waiting to be taken out. */
  | "done";

interface Props {
  mode: DiscMode;
  /** Progress around the rim, 0 to 1. `null` while spinning shows a busy arc. */
  fraction?: number | null;
  size?: number;
  /** What to draw in the empty slot when there is no disc to show. */
  glyph?: IconName;
}

/** The app's one picture: a disc that spins while it is read. */
export function Disc({ mode, fraction = null, size = 176, glyph = "plug" }: Props) {
  const hasDisc = mode === "still" || mode === "spinning" || mode === "done";
  const busy = mode === "spinning" && fraction == null;
  return (
    <div className={`disc disc--${mode}`} style={{ width: size, height: size }} aria-hidden="true">
      <svg className="disc__rim" viewBox="0 0 100 100">
        <circle className="disc__track" cx="50" cy="50" r="47.5" />
        {fraction != null && (
          <circle
            className="disc__progress"
            cx="50"
            cy="50"
            r="47.5"
            pathLength={100}
            strokeDasharray={`${Math.max(0.5, Math.min(1, fraction) * 100)} 100`}
            transform="rotate(-90 50 50)"
          />
        )}
        {busy && (
          <circle
            className="disc__progress disc__progress--busy"
            cx="50"
            cy="50"
            r="47.5"
            pathLength={100}
            strokeDasharray="16 84"
          />
        )}
      </svg>
      {hasDisc ? (
        <div className="disc__platter">
          <div className="disc__sheen" />
          <div className="disc__hub" />
        </div>
      ) : (
        <div className="disc__slot">{mode === "absent" && <Icon name={glyph} size={26} />}</div>
      )}
      {mode === "done" && (
        <span className="disc__badge">
          <Icon name="check" size={16} />
        </span>
      )}
    </div>
  );
}
