import { CleanerPanel } from "../components/CleanerPanel";
import { Page } from "../components/ui";

export function Cleaner() {
  return (
    <Page title="System cleaner" subtitle="Packages, kernels, snaps, logs, temporary files and browser caches.">
      <CleanerPanel scope="system" intro="Scan to see what can be removed and how much space each item takes. Scanning changes nothing." />
    </Page>
  );
}
