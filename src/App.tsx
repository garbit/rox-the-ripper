import { LegalGate } from "./components/LegalGate";
import { Sidebar } from "./components/Sidebar";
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
  return (
    <LegalGate>
      <AppProvider>
        <div className="shell">
          <Sidebar />
          <Screen />
        </div>
      </AppProvider>
    </LegalGate>
  );
}
