// lint-staged's rustfmt step: formats staged Rust files, except vendored upstream
// crates under vendor/, which keep upstream's formatting and edition (cargo fmt
// formats them with their own manifest's edition).
import { spawnSync } from "node:child_process";

const files = process.argv
  .slice(2)
  .filter((f) => !f.replaceAll("\\", "/").includes("/vendor/"));
if (files.length > 0) {
  const r = spawnSync("rustfmt", ["--edition", "2021", ...files], { stdio: "inherit" });
  process.exit(r.status ?? 1);
}
