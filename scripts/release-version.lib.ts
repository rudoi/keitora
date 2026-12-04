// The version a `v*` release tag ships (release.yml's `version` job), and what that release carries.
// Pure logic, tested in release-version.lib.test.ts; scripts/release-version.ts does the IO.
//
// One app ships: the release's version is the app crate's (crates/keitora-app/Cargo.toml), and a
// tag must name exactly it. The release carries the Windows installer and its updater signature
// under the Tauri updater's names, so installed Tauri copies find it too. macOS releases are paused.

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

/** Every file the release carries: Windows only while macOS releases are paused. */
export function releaseAssets(version: string): string[] {
  return windowsAssets(version);
}

/** How the release is created: published (never a draft), not a prerelease, and marked latest,
 * since GitHub's "latest release" is what every installed copy's updater reads. */
export const CREATE_FLAGS = ["--latest", "--generate-notes", "--verify-tag"] as const;
/** What a re-run sets on an existing release, so the release always ends up latest. */
export const EDIT_FLAGS = ["--latest", "--draft=false", "--prerelease=false"] as const;
