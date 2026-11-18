import { DemoBar, DemoDownload } from "./components/DemoBar";
import { LegalGate } from "./components/LegalGate";
import { Sidebar } from "./components/Sidebar";
import { demo } from "./lib/backend";
import { AppProvider, useApp } from "./lib/store";
import { About } from "./views/About";
import { History } from "./views/History";
import { Library } from "./views/Library";
import { Organise } from "./views/Organise";
import { Review } from "./views/Review";
import { Rip } from "./views/Rip";
import { Settings } from "./views/Settings";
import { Setup } from "./views/Setup";

function Screen() {
  const { view } = useApp();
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
