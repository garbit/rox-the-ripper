import type { ReactNode } from "react";

// Line icons on a 24-unit grid, drawn for this app.
const PATHS = {
  disc: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <circle cx="12" cy="12" r="2.2" />
      <path d="M12 6.4a5.6 5.6 0 0 1 5.6 5.6" />
    </>
  ),
  download: <path d="M12 4.5v10M7.5 10.5 12 15l4.5-4.5M5 19.5h14" />,
  copy: (
    <>
      <rect x="8.5" y="8.5" width="11" height="11" rx="1.8" />
      <path d="M15.5 8.5V6.3a1.8 1.8 0 0 0-1.8-1.8H6.3a1.8 1.8 0 0 0-1.8 1.8v7.4a1.8 1.8 0 0 0 1.8 1.8h2.2" />
    </>
  ),
  inbox: (
    <>
      <path d="M4 13.5 6.4 6h11.2L20 13.5V18a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1v-4.5Z" />
      <path d="M4 13.5h4.3a3.7 3.7 0 0 0 7.4 0H20" />
    </>
  ),
  clock: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 7.5V12l3 2" />
    </>
  ),
  folder: (
    <path d="M3.5 7.2A1.7 1.7 0 0 1 5.2 5.5h3.9l2 2.3h7.7a1.7 1.7 0 0 1 1.7 1.7v7.3a1.7 1.7 0 0 1-1.7 1.7H5.2a1.7 1.7 0 0 1-1.7-1.7V7.2Z" />
  ),
  checklist: (
    <>
      <path d="m4 6.5 1.6 1.6L8.4 5.3M4 12.5l1.6 1.6 2.8-2.8M4 18.5l1.6 1.6 2.8-2.8" />
      <path d="M12 7h8M12 13h8M12 19h8" />
    </>
  ),
  sliders: (
    <>
      <path d="M4.5 7h6.3M15.2 7h4.3M4.5 12h2.3M11.2 12h8.3M4.5 17h8.3M17.2 17h2.3" />
      <circle cx="13" cy="7" r="2.2" />
      <circle cx="9" cy="12" r="2.2" />
      <circle cx="15" cy="17" r="2.2" />
    </>
  ),
  info: (
    <>
      <circle cx="12" cy="12" r="8.5" />
      <path d="M12 11v5.2" />
      <circle cx="12" cy="7.9" r="0.6" fill="currentColor" />
    </>
  ),
  pause: <path d="M8.5 6v12M15.5 6v12" />,
  play: <path d="M8 5.5v13l10.5-6.5L8 5.5Z" />,
  stop: <rect x="6.5" y="6.5" width="11" height="11" rx="1.8" />,
  eject: <path d="M12 5.5 18.5 14h-13L12 5.5ZM5.5 18.5h13" />,
  check: <path d="m5 12.6 4.4 4.4L19 7.4" />,
  alert: (
    <>
      <path d="M12 4.5 20.7 19H3.3L12 4.5Z" />
      <path d="M12 10.2v4.2" />
      <circle cx="12" cy="16.6" r="0.6" fill="currentColor" />
    </>
  ),
  x: <path d="m6.5 6.5 11 11M17.5 6.5l-11 11" />,
  search: (
    <>
      <circle cx="11" cy="11" r="6" />
      <path d="m20 20-4.6-4.6" />
    </>
  ),
  external: <path d="M9.5 6.5h8V14.5M17.2 6.8 6.8 17.2" />,
  film: (
    <>
      <rect x="4.5" y="4.5" width="15" height="15" rx="2" />
      <path d="M8.5 4.5v15M15.5 4.5v15M4.5 9.5h4M4.5 14.5h4M15.5 9.5h4M15.5 14.5h4" />
    </>
  ),
  refresh: <path d="M19.5 12a7.5 7.5 0 1 1-2.3-5.4M19.5 4.5V9H15" />,
  chevron: <path d="m9.5 6 6 6-6 6" />,
  trash: <path d="M5 7.5h14M10 7.5v-2h4v2M7 7.5l.8 11.5h8.4L17 7.5M10.5 11v5M13.5 11v5" />,
  arrow: <path d="M5 12h13.5M13 6.5l5.5 5.5-5.5 5.5" />,
  tv: (
    <>
      <rect x="3.5" y="5.5" width="17" height="11" rx="1.8" />
      <path d="M8.5 20h7M12 16.5V20" />
    </>
  ),
  plug: <path d="M9 4v4M15 4v4M7 8h10v3a5 5 0 0 1-10 0V8ZM12 16v4" />,
  dot: <circle cx="12" cy="12" r="3.2" fill="currentColor" stroke="none" />,
} satisfies Record<string, ReactNode>;

export type IconName = keyof typeof PATHS;

export function Icon({ name, size = 16 }: { name: IconName; size?: number }) {
  return (
    <svg
      className="icon"
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      {PATHS[name]}
    </svg>
  );
}
