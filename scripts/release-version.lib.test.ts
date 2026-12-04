import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { getCargoPackageVersion, parseVersion } from "./release.lib.ts";
import {
  CREATE_FLAGS,
  EDIT_FLAGS,
  macAssets,
  parsePlatform,
  RELEASE_NOTES,
  releaseAssets,
  releaseNotesProblems,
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
    expect(releaseAssets("0.6.0", "windows")).toEqual(windowsAssets("0.6.0"));
    expect(releaseAssets("0.6.0").some((n) => n.includes("Preview"))).toBe(false);
  });

  it("the Mac files are the DMG, the update archive and its signature", () => {
    expect(macAssets("0.6.0")).toEqual([
      "Keitora_0.6.0_aarch64.dmg",
      "Keitora.app.tar.gz",
      "Keitora.app.tar.gz.sig",
    ]);
    expect(releaseAssets("0.6.0", "macos")).toEqual(macAssets("0.6.0"));
  });

  it("a whole release is five files, Windows then Mac, none twice", () => {
    const all = releaseAssets("0.6.0");
    expect(all).toHaveLength(5);
    expect(new Set(all).size).toBe(5);
    expect(all).toEqual([...windowsAssets("0.6.0"), ...macAssets("0.6.0")]);
    expect(releaseAssets("0.6.0", "all")).toEqual(all);
  });

  it("the Mac update archive's name has no version, as the updater looks for it", () => {
    const tarball = macAssets("0.6.0").find((n) => n.endsWith(".app.tar.gz"));
    expect(tarball).toBe("Keitora.app.tar.gz");
    expect(tarball).not.toContain("0.6.0");
  });
});

describe("the platform a check covers", () => {
  it("accepts the three platform words and nothing else", () => {
    expect(parsePlatform("windows")).toBe("windows");
    expect(parsePlatform("macos")).toBe("macos");
    expect(parsePlatform("all")).toBe("all");
    expect(parsePlatform("linux")).toBeNull();
    expect(parsePlatform("")).toBeNull();
    expect(parsePlatform("MacOS")).toBeNull();
  });
});

/** Run scripts/release-version.ts with `args`, as the workflow does. */
function runScript(args: string[]) {
  // tsx's own entry run by this node, so it works on Windows too (no .cmd shim).
  const tsx = join(ROOT, "node_modules", "tsx", "dist", "cli.mjs");
  const r = spawnSync(
    process.execPath,
    [tsx, join(ROOT, "scripts", "release-version.ts"), ...args],
    { encoding: "utf8", env: { ...process.env, GITHUB_ACTIONS: "" } },
  );
  return { code: r.status, out: r.stdout, err: r.stderr };
}

describe("release-version.ts", () => {
  it("prints the app crate's version on any ref", () => {
    const v = getCargoPackageVersion(read("crates/keitora-app/Cargo.toml"));
    const r = runScript(["--app-version"]);
    expect(r.code).toBe(0);
    expect(r.out.trim()).toBe(`version=${v}`);
  });

  it("checks one platform's files, or all five, and refuses another platform word", () => {
    const dir = mkdtempSync(join(tmpdir(), "release-check-"));
    try {
      for (const name of macAssets("0.6.0")) writeFileSync(join(dir, name), "x");
      const check = (...rest: string[]) =>
        runScript(["--check-release", dir, "--version", "0.6.0", ...rest]);
      expect(check("--platform", "macos").code).toBe(0);
      // No Windows files: the Windows check and the whole-release check fail.
      expect(check("--platform", "windows").code).toBe(1);
      expect(check("--platform", "all").code).toBe(1);
      expect(check().code).toBe(1);
      for (const name of windowsAssets("0.6.0")) writeFileSync(join(dir, name), "x");
      expect(check().code).toBe(0);
      const linux = check("--platform", "linux");
      expect(linux.code).toBe(2);
      expect(linux.err).toContain("usage:");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
});

describe("the release itself", () => {
  it("a release is created published, not a prerelease and marked latest", () => {
    expect(CREATE_FLAGS).toContain("--latest");
    for (const f of CREATE_FLAGS) expect(f).not.toMatch(/draft|prerelease/);
  });

  it("the release notes say what the Mac update ends and the risk of going back", () => {
    const notes = read(RELEASE_NOTES);
    expect(releaseNotesProblems(notes)).toEqual([]);
    expect(CREATE_FLAGS.join(" ")).toContain(`--notes-file ${RELEASE_NOTES} --generate-notes`);
    // Each warning is required: without it the notes are refused.
    const without = (phrase: RegExp) => notes.replace(phrase, "");
    expect(releaseNotesProblems(without(/agent's turn/gi))).toHaveLength(1);
    expect(releaseNotesProblems(without(/going back to the old app/gi))).toHaveLength(1);
    expect(releaseNotesProblems(notes + "x".repeat(3000))).toHaveLength(1);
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
    expect(job(yml, "macos-release")).toMatch(/needs: \[version, sidecar-macos\]/);
    expect(job(yml, "publish")).toMatch(/needs: \[version, windows-release, macos-release\]/);
  });

  it("signs only on a tag, in the release environment", () => {
    const signed = job(yml, "windows-release");
    expect(signed).toContain("startsWith(github.ref, 'refs/tags/v')");
    expect(signed).toContain("environment: release");
    expect(signed).toContain("secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD");
    expect(signed).toContain("scripts/release-version.ts --check-release");
    expect(signed).toContain("name: keitora-windows\n");
    const mac = job(yml, "macos-release");
    expect(mac).toContain("startsWith(github.ref, 'refs/tags/v')");
    expect(mac).toContain("environment: release");
    for (const name of [
      "secrets.MACOS_CERTIFICATE_P12",
      "secrets.MACOS_CERTIFICATE_PASSWORD",
      "secrets.APPLE_API_KEY_P8",
      "secrets.APPLE_API_KEY",
      "secrets.APPLE_API_ISSUER",
      "secrets.TAURI_SIGNING_PRIVATE_KEY",
      "secrets.TAURI_SIGNING_PRIVATE_KEY_PASSWORD",
      "vars.MACOS_SIGNING_SHA1",
      "vars.MACOS_TEAM_ID",
      "KEITORA_MAC_TEAM_ID",
    ]) {
      expect(mac).toContain(name);
    }
    expect(mac).toContain("scripts/release-version.ts --check-release");
    expect(mac).toContain("check-release");
    expect(mac).toContain("scripts/check-updater-sig.ts");
    expect(mac).toContain("xcrun stapler validate");
    expect(mac).toContain("'keitora-macos' || 'keitora-macos-trial'");
    // Tauri's certificate-import variable is never set; the keychain is always removed.
    expect(mac).not.toMatch(/APPLE_CERTIFICATE[^_]/);
    expect(mac).toMatch(/- name: Delete the signing keychain\n\s+if: always\(\)/);
    for (const name of ["windows-build", "macos-build"]) {
      const unsigned = job(yml, name);
      expect(unsigned).toContain("!startsWith(github.ref, 'refs/tags/v')");
      expect(unsigned).not.toContain("environment:");
      expect(unsigned).not.toContain("secrets.");
    }
  });

  it("the Mac release job fails on a missing setting, never caches and keeps its time limits", () => {
    const mac = job(yml, "macos-release");
    expect(mac).toContain("needs: [version, sidecar-macos]");
    expect(mac).toContain("timeout-minutes: 150");
    expect(mac).toMatch(/- name: Import the signing identity\n\s+timeout-minutes: 5\n/);
    expect(mac).toMatch(
      /- name: Bundle, sign, notarize and check the app\n\s+timeout-minutes: 110\n/,
    );
    expect(mac).not.toContain("actions/cache/save");
    expect(mac).not.toContain("save-rust-cache");
    expect(mac).toContain('exit "$missing"');
    expect(mac).not.toContain("continue-on-error");
    // Only an Apple-issued Developer ID certificate: no step trusts a self-signed one.
    expect(mac).not.toContain("add-trusted-cert");
    expect(mac).toContain("Unsupported certificate issuer");
    expect(mac).toContain("keitora-macos-sidecar.tar");
  });

  it("the signed trial is started by hand and never tags or publishes", () => {
    expect(yml).toMatch(
      /workflow_dispatch:\n\s+inputs:\n\s+signed-trial:\n[\s\S]*?type: boolean\n\s+default: false/,
    );
    const trial = "(github.event_name == 'workflow_dispatch' && inputs.signed-trial)";
    const mac = job(yml, "macos-release");
    expect(mac).toContain(`if: \${{ startsWith(github.ref, 'refs/tags/v') || ${trial} }}`);
    // The unsigned build steps aside for it.
    expect(job(yml, "macos-build")).toContain(`!${trial}`);
    // Only a tag push's artifact has the name publish downloads, and publish needs a tag push.
    expect(mac).toContain("github.event_name == 'push' && 'keitora-macos'");
    const publish = job(yml, "publish");
    expect(publish).toContain(
      "github.event_name == 'push' && startsWith(github.ref, 'refs/tags/v')",
    );
    // Nothing but publish creates, uploads or tags a release.
    for (const name of [
      "version",
      "sidecar",
      "sidecar-macos",
      "windows-build",
      "macos-build",
      "windows-release",
      "macos-release",
    ]) {
      expect(job(yml, name)).not.toMatch(/gh release|git tag|git push/);
    }
  });

  it("runs only on the expected runners and only GitHub's own or the repo's actions", () => {
    const labels = new Set([...yml.matchAll(/runs-on: (\S+)/g)].map((m) => m[1]));
    expect([...labels].sort()).toEqual([
      "macos-latest",
      "ubuntu-latest",
      "windows-2022",
      "windows-latest",
    ]);
    for (const m of yml.matchAll(/uses: (\S+)/g)) expect(m[1]).toMatch(/^(actions\/|\.\/)/);
  });

  it("moves the Mac helper only as a tar, never as a folder", () => {
    for (const name of ["sidecar-macos", "macos-build", "macos-release"]) {
      expect(job(yml, name)).toContain("keitora-macos-sidecar.tar");
    }
    for (const name of ["sidecar-macos", "macos-build", "macos-release"]) {
      const uploads = job(yml, name).split("uses: actions/upload-artifact").slice(1);
      expect(uploads.length).toBeGreaterThan(0);
      for (const u of uploads) {
        const path = /path: (.+)/.exec(u)?.[1] ?? "";
        expect(path).not.toMatch(/keitora-herdr|sidecar$/);
      }
    }
  });

  it("builds the Mac app unsigned on other runs, checked with a throwaway key", () => {
    const build = job(yml, "macos-build");
    expect(build).toContain("needs: sidecar-macos");
    expect(build).toContain('"$(uname -m)" != "arm64"');
    expect(build).toContain("keitora-macos-sidecar.tar");
    expect(build).toContain("keygen --out");
    expect(build).toContain("--sidecar-dir sidecar");
    expect(build).toContain("check-release");
    expect(build).toContain("--platform macos");
    expect(build).toContain("release-version.ts --app-version");
    expect(build).toContain("name: keitora-macos-unsigned\n");
    expect(build).not.toContain("name: keitora-macos\n");
    expect(build).not.toContain("APPLE_");
  });

  it("ships both platforms", () => {
    for (const gone of ["route", "build-macos", "build-macos-release", "build-windows-release"]) {
      expect(yml).not.toContain(`\n  ${gone}:\n`);
    }
    for (const name of [
      "sidecar",
      "sidecar-macos",
      "windows-build",
      "windows-release",
      "macos-build",
    ]) {
      expect(yml).toContain(`\n  ${name}:\n`);
    }
  });

  it("builds the Mac helper on Apple silicon and hands it on as a tar", () => {
    const helper = job(yml, "sidecar-macos");
    expect(helper).toContain("runs-on: macos-latest");
    expect(helper).toContain('"$(uname -m)" != "arm64"');
    // No skip: a fork that isn't hosted fails the job on every run.
    expect(helper).not.toMatch(/^\s+if:.*hosted/m);
    expect(helper).toContain("python3 scripts/herdr-fork-build.py");
    expect(helper).toContain("keitora-macos-sidecar.tar");
    expect(helper).toContain("-rwx*)");
    expect(helper).toContain("runner.temp }}/keitora-macos-sidecar.tar");
    expect(helper).not.toContain("secrets.");
  });

  it("publishes all five files as the latest release, only when both platforms built", () => {
    const publish = job(yml, "publish");
    const files = /files=\(\n([\s\S]*?)\n\s*\)/.exec(publish);
    expect(files).not.toBeNull();
    const globs = (files?.[1] ?? "")
      .trim()
      .split(/\s+/)
      .map((g) => g.replace(/^(windows|macos)\//, ""));
    const re = (g: string) => new RegExp(`^${g.replace(/[.]/g, "\\.").replace(/\*/g, "[^/]+")}$`);
    const assets = releaseAssets("0.6.0");
    expect(assets).toHaveLength(5);
    expect(globs).toHaveLength(assets.length);
    // One glob per file, in the same order.
    expect(globs.map((g, i) => re(g).test(assets[i]))).toEqual(assets.map(() => true));
    for (const a of assets) expect(globs.filter((g) => re(g).test(a))).toHaveLength(1);
    expect(publish).toContain(`"\${#files[@]}" -ne ${assets.length}`);
    expect(publish).toContain("Expected exactly five release files");
    expect(publish).toContain(CREATE_FLAGS.join(" "));
    expect(publish).toContain(EDIT_FLAGS.join(" "));
    expect(publish).not.toMatch(/--draft(?!=false)|--prerelease(?!=false)/);
    expect(publish).toContain("needs.windows-release.result == 'success'");
    expect(publish).toContain("needs.macos-release.result == 'success'");
    expect(publish).toContain("github.event_name == 'push'");
    expect(publish).toContain("--check-release");
    expect(publish).toContain("--platform all");
    expect(publish).toContain("name: keitora-windows\n");
    expect(publish).toContain("name: keitora-macos\n");
  });
});
