// Shared IO helpers for the small CI scripts (check-updater-sig.ts, release-version.ts). The pure
// logic they call lives in ./release.lib.ts.

import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readGpuiUpdaterPubkey } from "./release.lib.ts";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");

/** Print an error (as a GitHub Actions annotation when on Actions) and exit with `code`. */
export function failCli(message: string, code: number): never {
  const prefix = process.env.GITHUB_ACTIONS === "true" ? "::error::" : "error: ";
  console.error(`${prefix}${message}`);
  process.exit(code);
}

/** The app's updater public key, from the committed crates/keitora-updater/updater-key.pub. */
export function committedUpdaterPubkey(): string {
  return readGpuiUpdaterPubkey(
    readFileSync(join(ROOT, "crates", "keitora-updater", "updater-key.pub"), "utf8"),
  );
}
