import { CleanerPanel } from "../components/CleanerPanel";
import { Page } from "../components/ui";
import { isWindows } from "../lib/platform";

export function Cleaner() {
  return (
    <Page title="System cleaner" subtitle={isWindows ? "Recycle Bin, Windows Update files, logs, temporary files, app and browser caches." : "Trash, packages, kernels, snaps, logs, temporary files, app and browser caches."}>
      <CleanerPanel scope="system" intro="Scan to see what can be removed and how much space each item takes. Scanning changes nothing." />
    </Page>
  );
}
