import { rm, rmdir } from "node:fs/promises";
import { join } from "node:path";
import { setTimeout as pause } from "node:timers/promises";

// The document portal can outlive its D-Bus session briefly. Never recurse
// into its mount. Only an absent or successfully removed mountpoint is safe.
export async function cleanupLinuxFixture(fixture, removeDir = rmdir, wait = pause) {
  const portal = join(fixture, "runtime", "doc");
  for (let attempt = 0; ; attempt++) {
    try {
      await removeDir(portal);
      break;
    } catch (error) {
      if (error.code === "ENOENT") break;
      if (error.code !== "EBUSY" || attempt >= 100) throw error;
      await wait(100);
    }
  }
  await rm(fixture, { recursive: true, force: true });
}
