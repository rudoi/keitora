import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { getCargoPackageVersion, parseVersion } from "./release.lib.ts";
import {
  CREATE_FLAGS,
  EDIT_FLAGS,
  releaseAssets,
  tagVersion,
  versionProblems,
  windowsAssets,
} from "./release-version.lib.ts";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel: string) => readFileSync(join(ROOT, rel), "utf8");

describe("the release version", () => {
  it("reads the version only from a tag ref", () => {
    expect(tagVersion("refs/tags/v0.6.0")).toBe("0.6.0");
    expect(tagVersion("v0.6.0")).toBe("0.6.0");
    expect(tagVersion("refs/tags/gpui-v0.6.0")).toBeNull();
    expect(tagVersion("refs/tags/vv0.6.0")).toBeNull();
    expect(tagVersion("refs/tags/v0.6.0-rc.1")).toBeNull();
    expect(tagVersion("refs/heads/main")).toBeNull();
    expect(tagVersion("refs/pull/1/merge")).toBeNull();
  });

  it("a tag must equal the app crate's version", () => {
    expect(versionProblems({ tag: "0.6.0", appCrate: "0.6.0" })).toEqual([]);
    expect(versionProblems({ tag: "0.6.1", appCrate: "0.6.0" })).toEqual([
      "the tag is v0.6.1 but crates/keitora-app/Cargo.toml is 0.6.0",
    ]);
  });

  it("is read from the committed app crate", () => {
    const v = getCargoPackageVersion(read("crates/keitora-app/Cargo.toml"));
    expect(() => parseVersion(v)).not.toThrow();
  });
});

describe("the release's files", () => {
  it("the release carries exactly the installer and its signature", () => {
    expect(windowsAssets("0.6.0")).toEqual([
      "Keitora_0.6.0_x64-setup.exe",
      "Keitora_0.6.0_x64-setup.exe.sig",
    ]);
    expect(releaseAssets("0.6.0")).toEqual(windowsAssets("0.6.0"));
    expect(releaseAssets("0.6.0").some((n) => n.includes("Preview"))).toBe(false);
  });
});

describe("the release itself", () => {
  it("a release is created published, not a prerelease and marked latest", () => {
    expect(CREATE_FLAGS).toContain("--latest");
    for (const f of CREATE_FLAGS) expect(f).not.toMatch(/draft|prerelease/);
  });

  it("a re-run makes the release latest again", () => {
    expect(EDIT_FLAGS).toEqual(["--latest", "--draft=false", "--prerelease=false"]);
  });
});

/** One job's block of release.yml, from its key to the next job's. */
function job(yml: string, name: string): string {
  const start = yml.indexOf(`\n  ${name}:\n`);
  if (start < 0) throw new Error(`release.yml has no job ${name}`);
  const rest = yml.slice(start + 1);
  const next = rest.slice(1).search(/\n {2}[a-z][a-z0-9-]*:\n/);
  return next < 0 ? rest : rest.slice(0, next + 1);
}

describe("release.yml", () => {
  const yml = read(".github/workflows/release.yml").replace(/\r\n/g, "\n");

  it("checks the tag against the app crate before anything builds", () => {
    expect(job(yml, "version")).toContain("scripts/release-version.ts --ref");
    expect(job(yml, "windows-release")).toMatch(/needs: \[version, sidecar\]/);
    expect(job(yml, "publish")).toMatch(/needs: \[version, windows-release\]/);
  });

  it("signs only on a tag, in the release environment", () => {
    const signed = job(yml, "windows-release");
    expect(signed).toContain("startsWith(github.ref, 'refs/tags/v')");
    expect(signed).toContain("environment: release");
    expect(signed).toContain("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD");
    expect(signed).toContain("scripts/release-version.ts --check-release");
    expect(signed).toContain("name: keitora-windows\n");
    const unsigned = job(yml, "windows-build");
    expect(unsigned).toContain("!startsWith(github.ref, 'refs/tags/v')");
    expect(unsigned).not.toContain("environment:");
    expect(unsigned).not.toContain("secrets.");
  });

  it("ships Windows only", () => {
    for (const gone of ["route", "build-macos", "build-macos-release", "build-windows-release"]) {
      expect(yml).not.toContain(`\n  ${gone}:\n`);
    }
    expect(yml).not.toMatch(/runs-on: macos/);
  });

  it("publishes the installer and its signature as the latest release", () => {
    const publish = job(yml, "publish");
    const files = /files=\(\n([\s\S]*?)\n\s*\)/.exec(publish);
    expect(files).not.toBeNull();
    const globs = (files?.[1] ?? "")
      .trim()
      .split(/\s+/)
      .map((g) => g.replace(/^windows\//, ""));
    const re = (g: string) => new RegExp(`^${g.replace(/[.]/g, ".").replace(/\*/g, "[^/]+")}$`);
    const assets = releaseAssets("0.6.0");
    expect(globs).toHaveLength(assets.length);
    for (const a of assets) expect(globs.filter((g) => re(g).test(a))).toHaveLength(1);
    expect(publish).toContain(`"\${#files[@]}" -ne ${assets.length}`);
    expect(publish).toContain(CREATE_FLAGS.join(" "));
    expect(publish).toContain(EDIT_FLAGS.join(" "));
    expect(publish).not.toMatch(/--draft(?!=false)|--prerelease(?!=false)/);
    expect(publish).toContain("needs.windows-release.result == 'success'");
  });
});
