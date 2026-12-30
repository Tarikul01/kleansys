import { Activity, AppWindow, Boxes, BrushCleaning, Cable, Copy, Gauge as GaugeIcon, Rocket } from "lucide-react";
import { type ComponentType, useState } from "react";
import { TerminalDrawer } from "./components/TerminalDrawer";
import { Apps } from "./views/Apps";
import { Cleaner } from "./views/Cleaner";
import { Dashboard } from "./views/Dashboard";
import { Developer } from "./views/Developer";
import { Duplicates } from "./views/Duplicates";
import { Ports } from "./views/Ports";
import { Services } from "./views/Services";
import { SpeedUp } from "./views/SpeedUp";
import { isWindows } from "./lib/platform";

type View = { id: string; label: string; icon: typeof GaugeIcon; view: ComponentType<{ active: boolean; go: (id: string) => void }> };
const views = (): View[] => [
  { id: "dashboard", label: "Dashboard", icon: GaugeIcon, view: Dashboard },
  { id: "cleaner", label: "System cleaner", icon: BrushCleaning, view: Cleaner },
  { id: "apps", label: "Installed apps", icon: AppWindow, view: Apps },
  { id: "developer", label: "Docker & dev tools", icon: Boxes, view: Developer },
  ...(isWindows ? [{ id: "speedup", label: "Speed up", icon: Rocket, view: SpeedUp }] : []),
  { id: "services", label: "Processes & services", icon: Activity, view: Services },
  { id: "ports", label: "Ports", icon: Cable, view: Ports },
  { id: "duplicates", label: "Duplicate files", icon: Copy, view: Duplicates },
];

export function App() {
  const [all] = useState(views);
  const [current, setCurrent] = useState("dashboard");
  // Views mount on first visit and then stay, so scan results survive navigation.
  const [visited, setVisited] = useState<string[]>(["dashboard"]);
  const go = (id: string) => {
    setCurrent(id);
    setVisited((v) => (v.includes(id) ? v : [...v, id]));
  };

  return (
    <div className="flex h-full">
      <nav aria-label="Main" className="flex w-56 shrink-0 flex-col gap-1 border-r border-line bg-panel p-3">
        <div className="px-3 pt-2 pb-4 text-lg font-medium">KleanSys</div>
        {all.map(({ id, label, icon: Icon }) => (
          <button
            key={id}
            type="button"
            aria-current={id === current ? "page" : undefined}
            onClick={() => go(id)}
            className={`flex items-center gap-3 rounded-md px-3 py-2 text-left transition-colors ${id === current ? "bg-raised text-ink" : "text-muted hover:bg-raised/60 hover:text-ink"}`}
          >
            <Icon size={17} className={id === current ? "text-accent" : ""} />
            {label}
          </button>
        ))}
      </nav>
      <div className="flex min-w-0 flex-1 flex-col">
        {all.filter((v) => visited.includes(v.id)).map(({ id, view: View }) => (
          <main key={id} hidden={id !== current} className="min-h-0 flex-1 overflow-y-auto">
            <View active={id === current} go={go} />
          </main>
        ))}
        <TerminalDrawer />
      </div>
    </div>
  );
}
