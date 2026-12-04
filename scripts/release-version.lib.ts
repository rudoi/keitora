// The version a `v*` release tag ships (release.yml's `version` job), and what that release carries.
// Pure logic, tested in release-version.lib.test.ts; scripts/release-version.ts does the IO.
//
// One app ships: the release's version is the app crate's (crates/keitora-app/Cargo.toml), and a
// tag must name exactly it. The release carries five files under the Tauri updater's names, so
// installed Tauri copies find it too: the Windows installer and its updater signature, and the Mac
// DMG, the Mac update archive and its signature.

/** The version a tag ref names (`refs/tags/v1.2.3` or `v1.2.3`), or null for any other ref. */
export function tagVersion(ref: string): string | null {
  const m = /^(?:refs\/tags\/)?v(\d+\.\d+\.\d+)$/.exec(ref.trim());
  return m ? m[1] : null;
}

/** What a tag's release must agree with: the app crate's version, which the build ships at. */
export interface VersionSources {
  tag: string;
  appCrate: string;
}

/** Every disagreement that must stop a release before anything builds (empty when none). */
export function versionProblems(v: VersionSources): string[] {
  return v.appCrate === v.tag
    ? []
    : [`the tag is v${v.tag} but crates/keitora-app/Cargo.toml is ${v.appCrate}`];
}

/** The Windows files the release carries: the installer and its updater signature. */
export function windowsAssets(version: string): string[] {
  const exe = `Keitora_${version}_x64-setup.exe`;
  return [exe, `${exe}.sig`];
}

/** The Mac files the release carries: the DMG, then the update archive and its updater signature.
 * The archive's name has no version in it: the updater looks for exactly `Keitora.app.tar.gz`. */
export function macAssets(version: string): string[] {
  const tarball = "Keitora.app.tar.gz";
  return [`Keitora_${version}_aarch64.dmg`, tarball, `${tarball}.sig`];
}

/** Which platform's files a check covers. */
export type Platform = "windows" | "macos" | "all";

/** The platform a `--platform` word names, or null for any other word. */
export function parsePlatform(word: string): Platform | null {
  return word === "windows" || word === "macos" || word === "all" ? word : null;
}

/** The release's files for `platform`: Windows then Mac for `all`, the default. */
export function releaseAssets(version: string, platform: Platform = "all"): string[] {
  switch (platform) {
    case "windows":
      return windowsAssets(version);
    case "macos":
      return macAssets(version);
    case "all":
      return [...windowsAssets(version), ...macAssets(version)];
  }
}

/** The release's own notes, put before GitHub's generated ones: the updater shows only the first
 * 4000 characters, so what an update ends and the risk of going back come first. */
export const RELEASE_NOTES = "packaging/release-notes.md";

/** Longest the notes may be, so the generated notes after them still start within the updater's
 * 4000-character limit. */
export const RELEASE_NOTES_LIMIT = 2000;

/** What the release notes lack (empty when none): they must say what the Mac update from the old
 * app ends, and warn about going back to the old app. */
export function releaseNotesProblems(notes: string): string[] {
  const problems: string[] = [];
  const need: [RegExp, string][] = [
    [/agent's turn/i, "that an agent's turn still running is ended"],
    [/command still running in a plain shell/i, "that a command running in a plain shell is ended"],
    [/going back to the old app/i, "the risk of going back to the old app"],
    [/same conversations/i, "that the old app may reopen the same conversations"],
  ];
  for (const [re, what] of need) if (!re.test(notes)) problems.push(`the notes don't say ${what}`);
  if (notes.length > RELEASE_NOTES_LIMIT) {
    problems.push(`the notes are ${notes.length} characters, over ${RELEASE_NOTES_LIMIT}`);
  }
  return problems;
}

/** How the release is created: published (never a draft), not a prerelease, and marked latest,
 * since GitHub's "latest release" is what every installed copy's updater reads. Its notes are
 * RELEASE_NOTES, then GitHub's generated notes. */
export const CREATE_FLAGS = [
  "--latest",
  "--notes-file",
  RELEASE_NOTES,
  "--generate-notes",
  "--verify-tag",
] as const;
/** What a re-run sets on an existing release, so the release always ends up latest. */
export const EDIT_FLAGS = ["--latest", "--draft=false", "--prerelease=false"] as const;
