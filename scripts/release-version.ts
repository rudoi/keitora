#!/usr/bin/env tsx
// The release version for a ref (release.yml's `version` job), and a local check of a release folder.
//
//   yarn --silent tsx scripts/release-version.ts --ref <github ref>
//     Prints `version=<v>` (a line for $GITHUB_OUTPUT); the version is empty on a ref that is not a
//     release tag. On a tag, fails before anything builds when the tag and the app crate's version
//     (crates/keitora-app/Cargo.toml) disagree.
//
//   yarn --silent tsx scripts/release-version.ts --app-version
//     Prints `version=<v>`, the app crate's version, on any ref (for builds that are not a tag).
//
//   yarn --silent tsx scripts/release-version.ts --check-release <dir> --version <v> [--platform windows|macos|all]
//     The publish check: the platform's release files (all five by default) are in <dir> under the
//     names the release carries, and prints what the publish job would upload and how it creates
//     the release.

import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { failCli as fail } from "./cli.ts";
import { getCargoPackageVersion } from "./release.lib.ts";
import {
  CREATE_FLAGS,
  EDIT_FLAGS,
  type Platform,
  parsePlatform,
  releaseAssets,
  tagVersion,
  versionProblems,
} from "./release-version.lib.ts";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel: string) => readFileSync(join(ROOT, rel), "utf8");

function version(ref: string): void {
  const tag = tagVersion(ref);
  if (!tag) {
    console.log("version=");
    return;
  }
  const problems = versionProblems({
    tag,
    appCrate: getCargoPackageVersion(read("crates/keitora-app/Cargo.toml")),
  });
  if (problems.length) fail(problems.join("; "), 1);
  console.log(`version=${tag}`);
}

function appVersion(): void {
  console.log(`version=${getCargoPackageVersion(read("crates/keitora-app/Cargo.toml"))}`);
}

function checkRelease(dir: string, version: string, platform: Platform): void {
  const names = releaseAssets(version, platform);
  for (const name of names) {
    if (!existsSync(join(dir, name))) fail(`${dir} has no ${name}`, 1);
  }
  console.log(`the release carries (${platform}): ${names.join(", ")}`);
  console.log(
    `created with: gh release create v${version} <files> --title v${version} ${CREATE_FLAGS.join(" ")}`,
  );
  console.log(`a re-run sets: gh release edit v${version} ${EDIT_FLAGS.join(" ")}`);
}

const USAGE =
  "usage: release-version.ts --ref <ref> | --app-version | --check-release <dir> --version <v> [--platform windows|macos|all]";

const args = process.argv.slice(2);
try {
  if (args.length === 2 && args[0] === "--ref") {
    version(args[1]);
  } else if (args.length === 1 && args[0] === "--app-version") {
    appVersion();
  } else if (args.length === 4 && args[0] === "--check-release" && args[2] === "--version") {
    checkRelease(args[1], args[3], "all");
  } else if (
    args.length === 6 &&
    args[0] === "--check-release" &&
    args[2] === "--version" &&
    args[4] === "--platform"
  ) {
    const platform = parsePlatform(args[5]);
    if (!platform) fail(`unknown platform ${JSON.stringify(args[5])}; ${USAGE}`, 2);
    checkRelease(args[1], args[3], platform);
  } else {
    fail(USAGE, 2);
  }
} catch (e) {
  fail(e instanceof Error ? e.message : String(e), 1);
}
