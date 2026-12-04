# Type-check (or lint) the workspace for macOS or Linux from Windows, with no SDK and no system
# install: only `rustup target add`. Nothing is linked or run.
#
#   pwsh scripts/cross-check.ps1 -Target macos            # cargo check, aarch64-apple-darwin
#   pwsh scripts/cross-check.ps1 -Target linux -Clippy    # clippy -D warnings, x86_64 Linux
#   pwsh scripts/cross-check.ps1 -Target macos -Clippy -Features 'keitora-harness/perf,keitora-harness/screenshot'
#
# Three check-only shims make the C side pass (see scripts/cross-check/fakecc.py):
# - C dependencies built by cc-rs (ring, libsqlite3-sys) get a stand-in compiler and archiver
#   that write empty objects: a check never links them.
# - Linux: fontconfig is taken as loaded at runtime (RUST_FONTCONFIG_DLOPEN), so its build
#   script doesn't need pkg-config.
# - macOS: gpui-pre-apple's build script is gated on the *host* OS, so on Windows it never
#   writes the Metal shader source the crate embeds (gpui-kit turns on runtime_shaders); an
#   empty stitched_shaders.metal (and shaders.metallib, for a build without that feature) is
#   put in its output folder and the check re-run.
# CI checks every OS natively; this is for lanes on Windows.

param(
    [Parameter(Mandatory)][ValidateSet('macos', 'linux')][string]$Target,
    [switch]$Clippy,
    [string]$Features = '',
    [ValidateRange(1, 64)][int]$Jobs = 4
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$triple = @{ macos = 'aarch64-apple-darwin'; linux = 'x86_64-unknown-linux-gnu' }[$Target]
$var = $triple.Replace('-', '_')

if (-not (rustup target list --installed | Select-String -SimpleMatch $triple)) {
    rustup target add $triple
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}

# A .cmd launcher, because cc-rs runs CC and AR as a single program.
$shim = Join-Path $root "target/cross-check/fakecc.cmd"
New-Item -ItemType Directory -Force (Split-Path $shim) | Out-Null
$py = (Get-Command python -ErrorAction Stop).Source
Set-Content -LiteralPath $shim -Value "@`"$py`" `"$(Join-Path $PSScriptRoot 'cross-check\fakecc.py')`" %*" -Encoding ascii

$set = @{
    "CC_$var" = $shim; "CXX_$var" = $shim; "AR_$var" = $shim
}
if ($Target -eq 'linux') { $set['RUST_FONTCONFIG_DLOPEN'] = 'on' }
$saved = @{}
foreach ($k in $set.Keys) {
    $saved[$k] = [Environment]::GetEnvironmentVariable($k)
    [Environment]::SetEnvironmentVariable($k, $set[$k])
}

$cmd = if ($Clippy) { 'clippy' } else { 'check' }
$cargoArgs = @($cmd, '-j', $Jobs, '--target', $triple, '--workspace', '--all-targets')
if ($Features) { $cargoArgs += @('--features', $Features) }
if ($Clippy) { $cargoArgs += @('--', '-D', 'warnings') }

Push-Location $root
try {
    for ($attempt = 1; ; $attempt++) {
        $out = & cargo @cargoArgs 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
        $stub = $Target -eq 'macos' -and $attempt -eq 1 -and ($out -match 'shaders\.metal')
        if (-not $stub) { break }
        # The Metal stub, then once more: cargo keeps the build script's (empty) output.
        Get-ChildItem "target/$triple/debug/build" -Directory -Filter 'gpui-pre-apple-*' |
            ForEach-Object { Join-Path $_.FullName 'out' } | Where-Object { Test-Path $_ } |
            ForEach-Object {
                foreach ($f in 'stitched_shaders.metal', 'shaders.metallib') {
                    New-Item -ItemType File -Force (Join-Path $_ $f) | Out-Null
                }
            }
    }
    $out | Write-Output
    exit $code
} finally {
    Pop-Location
    foreach ($k in $set.Keys) { [Environment]::SetEnvironmentVariable($k, $saved[$k]) }
}
