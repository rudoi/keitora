<#
.SYNOPSIS
Rebuilds (or checks) the vendored, patched GPUI crates under vendor/.

.DESCRIPTION
For each vendored crate, copies its published source from cargo's registry cache into a
temporary folder, leaves out the folders the copy doesn't carry, applies the crate's patches
in name order, and then either replaces vendor/<crate>/ with the result or, with -Check,
compares the result with the vendored copy (ignoring CR at line ends, since a checkout's line
endings depend on git settings) and exits 1 when they differ. It writes nothing outside the
repo and the temporary folder, which it removes.

The crates:
- gpui-pre-windows (GPUI's Windows platform): the *.patch files in this folder.
- gpui-pre (GPUI's core): the *.patch files in gpui-pre/; its examples/ folder is left out (the
  crate's [[example]] targets are only built for the crate itself, never as a dependency).
- gpui-base 0.11.0: the *.patch files in gpui-base/.
- gpui-component 0.11.0: the *.patch files in gpui-component/ (they need gpui-base's).
- gpui-pre-macos (GPUI's macOS platform): the *.patch files in gpui-pre-macos/.

The registry source must be present: any build of the workspace before the `[patch]` entries
existed downloaded it; on a fresh machine, comment the `[patch.crates-io]` entries out of the
root Cargo.toml, run `cargo fetch`, and put them back.

.EXAMPLE
pwsh -File patches/apply.ps1 -Check
pwsh -File patches/apply.ps1 -Crate gpui-pre
pwsh -File patches/apply.ps1 -Check -Crate gpui-component
#>
[CmdletBinding()]
param(
    [switch]$Check,
    # Only this crate; every crate when left out.
    [string]$Crate
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Version = '0.3.14'
$Here = $PSScriptRoot
$Repo = (Resolve-Path (Join-Path $Here '..')).Path
$Crates = @(
    @{ Name = 'gpui-pre-windows'; Patches = $Here; Leave = @() },
    @{ Name = 'gpui-pre'; Patches = (Join-Path $Here 'gpui-pre'); Leave = @('examples') },
    # gpui-kit's own crates, at their version rather than GPUI's.
    @{ Name = 'gpui-base'; Patches = (Join-Path $Here 'gpui-base'); Leave = @(); Version = '0.11.0' },
    @{ Name = 'gpui-component'; Patches = (Join-Path $Here 'gpui-component'); Leave = @(); Version = '0.11.0' },
    @{ Name = 'gpui-pre-macos'; Patches = (Join-Path $Here 'gpui-pre-macos'); Leave = @() }
)
if ($Crate) {
    $Crates = @($Crates | Where-Object { $_.Name -eq $Crate })
    if (-not $Crates) { throw "no vendored crate named $Crate" }
}

$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$failed = $false

foreach ($c in $Crates) {
    $name = $c.Name
    $v = if ($c.ContainsKey('Version')) { $c.Version } else { $Version }
    $vendor = Join-Path $Repo "vendor\$name"
    $src = Get-ChildItem -Directory (Join-Path $cargoHome 'registry\src') -ErrorAction SilentlyContinue |
        ForEach-Object { Join-Path $_.FullName "$name-$v" } |
        Where-Object { Test-Path $_ } |
        Select-Object -First 1
    if (-not $src) {
        throw "$name $v is not in the registry cache under $cargoHome; fetch it first (see the help)."
    }

    # Built outside the repo, so git apply treats the patch paths as relative to it.
    $out = Join-Path ([IO.Path]::GetTempPath()) "keitora-patches-$PID-$name"
    if (Test-Path $out) { Remove-Item -Recurse -Force $out }
    Copy-Item -Recurse $src $out
    # Cargo's bookkeeping files aren't part of the source; the left-out folders aren't vendored.
    foreach ($f in @('.cargo_vcs_info.json', '.cargo-ok') + $c.Leave) {
        $p = Join-Path $out $f
        if (Test-Path $p) { Remove-Item -Recurse -Force $p }
    }

    try {
        $patches = @(Get-ChildItem (Join-Path $c.Patches '*.patch') -ErrorAction SilentlyContinue | Sort-Object Name)
        foreach ($p in $patches) {
            & git -c core.autocrlf=false -C $out apply --whitespace=nowarn -p1 $p.FullName
            if ($LASTEXITCODE -ne 0) { throw "patch $($p.Name) did not apply to $name" }
            Write-Host "applied $($p.Name) to $name"
        }

        if ($Check) {
            # --ignore-cr-at-eol: the vendored copy may be checked out with CRLF.
            & git -c core.autocrlf=false -c core.fileMode=false diff --no-index --stat --ignore-cr-at-eol --exit-code -- $out $vendor
            if ($LASTEXITCODE -ne 0) {
                Write-Host "vendor/$name differs from the registry source plus the patches."
                $failed = $true
            } else {
                Write-Host "vendor/$name matches the registry source plus the patches."
            }
        } else {
            # Copy, not move: the temporary folder may be on another volume.
            if (Test-Path $vendor) { Remove-Item -Recurse -Force $vendor }
            Copy-Item -Recurse $out $vendor
            Write-Host "rebuilt vendor/$name"
        }
    } finally {
        if (Test-Path $out) { Remove-Item -Recurse -Force $out }
    }
}

if ($failed) { exit 1 }
