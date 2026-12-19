import type { DownloadView, ModUpdateItem, ModUpdateProgress, ModUpdateRun } from "./api";

/** Once a retry succeeds, prior attempts shouldn't keep asking for action.
 * Compare the game as well because two editions can share a Nexus domain. */
export function earlierUpdateAttempts(downloads: DownloadView[]): Set<number> {
  const installed = new Map<string, number>();
  const earlier = new Set<number>();
  const key = (d: DownloadView) => d.modUpdate && d.game && d.nexus?.fileId
    ? JSON.stringify([d.game, d.nexus.domain, d.nexus.modId, d.nexus.fileId]) : null;
  for (const d of downloads) {
    if (d.state !== "completed" || !d.installed) continue;
    const file = key(d);
    if (file) installed.set(file, Math.max(installed.get(file) ?? 0, d.id));
  }
  for (const d of downloads) {
    if (d.installed || (d.state !== "failed" && d.state !== "completed")) continue;
    const file = key(d);
    if (file && (installed.get(file) ?? 0) > d.id) earlier.add(d.id);
  }
  return earlier;
}

export function updateProgress(progress: ModUpdateProgress, paused = false): string {
  const stages = {
    starting: "Starting",
    waiting: "Waiting for a Nexus download",
    downloading: paused ? "Download paused" : "Downloading",
    installing: "Installing",
    choosing: "Waiting for installer choices",
    limited: "Waiting for the Nexus Mods request limit",
  };
  return `${stages[progress.stage]} · ${progress.index} of ${progress.count}`;
}

export function updateSummary(run: ModUpdateRun) {
  let updated = 0, failed = 0, cancelled = 0, skipped = 0;
  for (const item of run.items) {
    if (item.status === "updated") updated++;
    else if (item.status === "cancelled") cancelled++;
    else if (item.status === "skipped") skipped++;
    else failed++;
  }
  const parts = [];
  if (updated) parts.push(`${updated} mod${updated === 1 ? "" : "s"} updated`);
  if (failed) parts.push(`${failed} failed`);
  if (cancelled) parts.push(`${cancelled} cancelled`);
  if (skipped) parts.push(`${skipped} skipped`);
  const kind = failed ? "error" : cancelled || skipped ? "info" : "ok";
  return { text: parts.join(" · "), kind } as const;
}

/** Authors sometimes reuse a version string or leave it blank. In those
 * cases the Nexus file IDs show exactly what changed. */
export function updateDetail(item: ModUpdateItem, error?: string): string {
  switch (item.status) {
    case "updated": {
      const from = item.previousVersion?.trim();
      const to = item.version?.trim();
      const change = from && to && from !== to
        ? `${from} → ${to}`
        : `${to ? `Version ${to} · ` : ""}Nexus file ${item.previousFileId} → ${item.fileId}`;
      return item.enabled ? change : `${change} · Kept disabled`;
    }
    case "downloadFailed": return `Download failed. ${error || "Check your connection and retry from Mods."}`;
    case "installFailed": return `Installation failed. ${error || "Review the mod’s files before trying again."}`;
    case "cancelled": return "Cancelled before installation finished.";
    case "skipped": return "The queue stopped before this update started.";
  }
}
