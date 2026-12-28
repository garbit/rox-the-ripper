import { DemoBar, DemoDownload } from "./components/DemoBar";
import { LegalGate } from "./components/LegalGate";
import { ScreenBoundary } from "./components/ScreenBoundary";
import { Sidebar } from "./components/Sidebar";
import { demo } from "./lib/backend";
import { AppProvider, useApp, type View } from "./lib/store";
import { About } from "./views/About";
import { History } from "./views/History";
import { Library } from "./views/Library";
import { Organise } from "./views/Organise";
import { Review } from "./views/Review";
import { Rip } from "./views/Rip";
import { Settings } from "./views/Settings";
import { Setup } from "./views/Setup";

/** Each screen's name, for the page shown in its place if it breaks. */
const TITLES: Record<View, string> = {
  rip: "Rip",
  review: "Needs review",
  history: "History",
  organise: "Organise a folder",
  library: "Library",
  setup: "Setup",
  settings: "Settings",
  about: "About",
};

/** The screen in view. One that breaks says so in its place; going to another screen starts afresh. */
function Screen() {
  const { view, go } = useApp();
  return (
    <ScreenBoundary key={view} title={TITLES[view]} isRip={view === "rip"} onGoToRip={() => go("rip")}>
      <ScreenFor view={view} />
    </ScreenBoundary>
  );
}

function ScreenFor({ view }: { view: View }) {
  // Development only: `?throw=history` breaks that screen, to see what is shown instead.
  if (import.meta.env.DEV && new URLSearchParams(window.location.search).get("throw") === view) {
    throw new Error(`The ${TITLES[view]} screen was broken on purpose by ?throw= in the address.`);
  }
  switch (view) {
    case "rip":
      return <Rip />;
    case "review":
      return <Review />;
    case "history":
      return <History />;
    case "organise":
      return <Organise />;
    case "library":
      return <Library />;
    case "setup":
      return <Setup />;
    case "settings":
      return <Settings />;
    case "about":
      return <About />;
  }
}

export default function App() {
  const shell = (
    <div className="shell">
      <Sidebar />
      <Screen />
    </div>
  );
  return (
    <LegalGate>
      <AppProvider>
        {demo ? (
          <div className="demo">
            <DemoBar />
            {shell}
            <DemoDownload />
          </div>
        ) : (
          shell
        )}
      </AppProvider>
    </LegalGate>
  );
}
