import { invoke } from "@tauri-apps/api/core";

export type Capacity = { used: number; total: number };

export type Metrics = {
  cpuTotal: number;
  cpuCores: number[];
  memory: Capacity;
  swap: Capacity;
  disks: (Capacity & { label: string })[];
  netDown: number;
  netUp: number;
  diskRead: number;
  diskWrite: number;
  cpuTemp: number | null;
  gpuTemp: number | null;
  uptime: number;
  load: [number, number, number];
};

export type SystemInfo = {
  distro: string;
  kernel: string;
  hostname: string;
  cpuModel: string;
  cores: number;
  arch: string;
  memory: number;
};

export type Scope = "system" | "developer";

export type CleanItem = {
  id: string;
  category: string;
  label: string;
  description: string;
  size: number;
  count: number;
  estimated: boolean;
  /** Only an administrator can measure it. */
  sizeUnknown: boolean;
  risk: "safe" | "caution" | "danger";
  needsRoot: boolean;
  blocked: string | null;
  /** Name of the browser that blocks the item, if KleanSys may close it. */
  closable: string | null;
  preview: string[];
  /** Pieces that can be cleaned separately; empty when it is all or nothing. */
  parts: { label: string; detail: string; size: number }[];
};
/** `parts` holds positions in `CleanItem.parts`; null cleans the whole item. */
export type CleanPick = { id: string; parts: number[] | null };

export type InstalledApp = {
  id: string;
  name: string;
  summary: string;
  version: string;
  source: "deb" | "snap" | "flatpak" | "desktop" | "store";
  kind: "app" | "system" | "command";
  size: number;
  data: number;
  locked: string | null;
};
export type AppUsage = { memory: number; cpu: number; processes: number };
export type UninstallPlan = {
  packages: { label: string; size: number }[];
  related: { kind: string; path: string; size: number }[];
  running: number;
};

export type ScanReport = { items: CleanItem[]; notes: string[] };
export type CleanResult = { id: string; label: string; ok: boolean; freed: number; message: string };

export type DockerImage = { id: string; reference: string; repository: string; tag: string; size: number; own: number; created: string };
export type DockerContainer = {
  id: string;
  name: string;
  image: string;
  imageId: string;
  project: string | null;
  running: boolean;
  status: string;
  size: number;
};
export type DockerOverview = {
  unavailable: string | null;
  usage: { kind: string; total: number; active: number; size: number; reclaimable: number }[];
  containers: DockerContainer[];
  usedImages: DockerImage[];
  danglingImages: DockerImage[];
  unusedImages: DockerImage[];
  volumes: { name: string; project: string | null; size: number | null }[];
  networks: { name: string; driver: string }[];
};

export type ProcessRow = {
  pid: number;
  name: string;
  command: string;
  user: string;
  cpu: number;
  memory: number;
  started: number;
  own: boolean;
};

export type PortKind = "project" | "container" | "app" | "system";
export type PortRow = {
  id: string;
  port: number;
  kind: PortKind;
  /** The project, container or program; empty if the system hides it. */
  name: string;
  /** The program itself, or the image of a container. */
  program: string;
  folder: string | null;
  command: string;
  /** For a container, its Docker Compose project. */
  user: string;
  pids: number[];
  /** Other computers can reach it. */
  network: boolean;
};

export type ServiceVerb = "start" | "stop" | "enable" | "disable";
export type ServiceRow = {
  unit: string;
  description: string;
  active: string;
  sub: string;
  startup: string;
  protected: boolean;
};

export type AutostartEntry = { file: string; name: string; comment: string; exec: string; enabled: boolean };

export type Performance = {
  plans: { id: string; name: string; active: boolean }[];
  transparency: boolean;
  animations: boolean;
};
export type SystemTool = "optimize-drive" | "repair-files" | "clean-components";

export type FoundFile = { path: string; size: number; modified: number };
export type DuplicateReport = {
  groups: { hash: string; size: number; files: FoundFile[] }[];
  large: FoundFile[];
  scanned: number;
  unreadable: number;
  cancelled: boolean;
};
export type DuplicateProgress = { phase: string; done: number; total: number };
export type TrashReport = { trashed: string[]; errors: string[] };

export const api = {
  systemInfo: () => invoke<SystemInfo>("system_info"),
  metrics: () => invoke<Metrics>("metrics"),

  scan: (scope: Scope) => invoke<ScanReport>("scan_items", { scope }),
  clean: (scope: Scope, picks: CleanPick[]) => invoke<CleanResult[]>("clean_items", { scope, picks }),

  appSummary: () => invoke<{ apps: number; size: number; system: number; packages: number }>("app_summary"),
  apps: () => invoke<InstalledApp[]>("list_apps"),
  appUsage: () => invoke<Record<string, AppUsage>>("app_usage"),
  planUninstall: (id: string) => invoke<UninstallPlan>("plan_uninstall", { id }),
  /** `parts` holds positions in `UninstallPlan.related`. */
  uninstall: (id: string, parts: number[]) => invoke<{ freed: number; errors: string[] }>("uninstall_app", { id, parts }),

  closeBlocking: (id: string) => invoke<void>("close_blocking_program", { id }),

  docker: () => invoke<DockerOverview>("docker_overview"),
  /** Stops, then removes containers, then images. */
  removeApps: (stop: string[], containers: string[], images: string[]) => invoke<number>("docker_remove_apps", { stop, containers, images }),
  removeImages: (references: string[]) => invoke<number>("docker_remove_images", { references }),
  removeVolumes: (names: string[], confirmation: string) => invoke<number>("docker_remove_volumes", { names, confirmation }),
  pruneNetworks: () => invoke<string>("docker_prune_networks"),
  pruneBuildCache: () => invoke<string>("docker_prune_build_cache"),

  processes: () => invoke<ProcessRow[]>("list_processes"),
  signal: (p: ProcessRow, signal: "term" | "kill") => invoke<void>("signal_process", { pid: p.pid, started: p.started, signal }),
  ports: () => invoke<PortRow[]>("list_ports"),
  stopPort: (row: PortRow, force: boolean) => invoke<"freed" | "stillRunning" | "restarted">("stop_port", { port: row.port, id: row.id, force }),
  services: () => invoke<ServiceRow[]>("list_services"),
  controlService: (unit: string, verb: ServiceVerb) => invoke<void>("control_service", { unit, verb }),
  autostart: () => invoke<AutostartEntry[]>("list_autostart"),
  setAutostart: (file: string, enabled: boolean) => invoke<void>("set_autostart", { file, enabled }),

  performance: () => invoke<Performance>("performance"),
  setPowerPlan: (id: string) => invoke<void>("set_power_plan", { id }),
  setEffect: (effect: "transparency" | "animations", enabled: boolean) => invoke<void>("set_effect", { effect, enabled }),
  flushDns: () => invoke<void>("flush_dns"),
  runTool: (tool: SystemTool) => invoke<void>("run_tool", { tool }),
  openSettings: (page: "storage" | "update" | "startup") => invoke<void>("open_settings", { page }),

  defaultScanDirs: () => invoke<string[]>("default_scan_dirs"),
  findDuplicates: (dirs: string[], includeManaged: boolean) => invoke<DuplicateReport>("find_duplicates", { dirs, includeManaged }),
  cancelDuplicates: () => invoke<void>("cancel_duplicate_scan"),
  trash: (paths: string[]) => invoke<TrashReport>("trash_files", { paths }),
};
