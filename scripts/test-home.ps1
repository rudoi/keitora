# Build a Test home: placeholder projects as real git repos with their own registry,
# Keitora home, herdr home, fake agent CLIs and the `keitora` CLI its hooks run (in its `bin`,
# named by its registry's `[cli] path`), under %TEMP%\keitora-test-home by default.
#
#   pwsh scripts/test-home.ps1                    # build it (or refresh the existing one)
#   pwsh scripts/test-home.ps1 -Reset             # delete and rebuild it
#   pwsh scripts/test-home.ps1 -Dir D:\scratch\th
#   pwsh scripts/test-home.ps1 -Launch app --herdr-bin D:\scratch\keitora-herdr\keitora-herdr.exe
#   pwsh scripts/test-home.ps1 -Launch harness screenshot out.png --view rail
#   pwsh scripts/test-home.ps1 -Launch harness session-smoke --lane proj/proj --herdr-bin <exe>
#
# -Launch starts the exe with an environment built only from `keitora-test-home env`
# (nothing else of this shell's) and `--home <the Test home>`, passes any further
# arguments on, and prints its PID. It never touches a process it did not start. A harness
# launch also sets KEITORA_SERVER_LIFE=kill-on-close, so its keitora-herdr server ends with
# the run; an app launch leaves the server detached, for the next launch to adopt.
#
# A debug build has no bundled keitora-herdr beside it, so a run that starts terminals
# (-Launch app, a harness session smoke) needs
# `--herdr-bin <path to a keitora-herdr build at the commit scripts/herdr-fork.json pins>`
# (with its `conpty\` folder beside it); without one the run fails with "no bundled
# keitora-herdr beside the app", so for -Launch app this script refuses first. Nothing is copied: the run uses
# that build where it lies.
#
# This script never deletes anything itself: the keitora-test-home binary deletes a
# folder only when it holds the Test home marker and lies clear of every real Keitora,
# herdr or agent CLI home.

param(
    [switch]$Reset,                        # delete and rebuild the Test home first
    [string]$Dir = '',                     # default: %TEMP%\keitora-test-home (the scale world has none: give a Dir or set KEITORA_SCALE_HOME_DIR)
    [ValidateSet('', 'standard', 'tasks', 'bare', 'scale')]
    [string]$World = '',                   # '' = the tasks world; scale = 11 projects, 62 worktrees, wide trees
    [ValidateSet('', 'app', 'harness')]
    [string]$Launch = '',                  # '' = just build and print; app/harness = then start it on the Test home
    [Parameter(ValueFromRemainingArguments)] [string[]]$Rest = @()   # passed to the launched exe
)

$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$exe = if ($env:OS -eq 'Windows_NT') { '.exe' } else { '' }

# A cheap early echo of the rails (the binary stays the authority): never a folder under
# the real app data or one of the real homes.
function Test-UnderRealHome([string] $dir) {
    $full = [IO.Path]::GetFullPath($dir).TrimEnd('\', '/') + '\'
    $homes = @()
    if ($env:APPDATA) { $homes += $env:APPDATA }
    if ($env:LOCALAPPDATA) { $homes += (Join-Path $env:LOCALAPPDATA 'keitora') }
    if ($env:USERPROFILE) {
        foreach ($h in '.keitora', '.herdr', '.claude', '.codex') {
            $homes += (Join-Path $env:USERPROFILE $h)
        }
    }
    foreach ($h in $homes) {
        $h = [IO.Path]::GetFullPath($h).TrimEnd('\', '/') + '\'
        if ($full.StartsWith($h, [StringComparison]::OrdinalIgnoreCase)) { return $h }
    }
    $null
}

if ($Dir) {
    $hit = Test-UnderRealHome $Dir
    if ($hit) {
        Write-Error "refusing ${Dir}: it lies under the real home $hit" -ErrorAction Continue
        exit 1
    }
}

$dirArgs = @()
if ($Dir) { $dirArgs += $Dir }
$createArgs = @('create')
if ($Reset) { $createArgs += '--reset' }
if ($World) { $createArgs += @('--world', $World) }

Push-Location $root
try {
    # The fake agent CLIs and the keitora CLI are built beside keitora-test-home, which
    # installs them.
    cargo build -q -p keitora-fake-agents -p keitora-cli -p keitora-test-home
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    cargo run -q -p keitora-test-home -- @createArgs @dirArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    if (-not $Launch) { exit 0 }

    $json = cargo run -q -p keitora-test-home -- env --json @dirArgs
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $launchEnv = ($json -join "`n") | ConvertFrom-Json

    # The harness's runs (screenshot, perf, smoke, session-smoke) need its features.
    switch ($Launch) {
        'app' { $package = 'keitora-app'; $exeName = "keitora-app$exe"; $features = @() }
        'harness' {
            $package = 'keitora-harness'; $exeName = "keitora-harness$exe"
            $features = @('--features', 'perf,screenshot')
        }
    }
    cargo build -q -p $package @features
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
    $exePath = Join-Path (Join-Path $target 'debug') $exeName
    if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
        Write-Error "no $exePath after the build" -ErrorAction Continue
        exit 1
    }
    # The app's terminal server: a keitora-herdr build named on the command line, else the
    # bundled one beside the exe (`herdr\keitora-herdr.exe`), which a debug build does not
    # have. Only the app is checked here: a harness run that starts no terminals (a rail
    # screenshot) refuses --herdr-bin, and one that needs a server says so itself.
    $herdrFlag = $Rest | Where-Object { $_ -in '--herdr-bin', '--herdr-patched-bin' }
    $bundled = Join-Path (Join-Path (Split-Path -Parent $exePath) 'herdr') "keitora-herdr$exe"
    if ($Launch -eq 'app' -and -not $herdrFlag -and -not (Test-Path -LiteralPath $bundled -PathType Leaf)) {
        Write-Error ("no bundled keitora-herdr beside the app: pass --herdr-bin <path to a " +
            "keitora-herdr build at the commit scripts/herdr-fork.json pins>") -ErrorAction Continue
        exit 1
    }

    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $launchEnv.root
    # Only the Test home's environment: nothing of this shell's reaches the run.
    $psi.Environment.Clear()
    foreach ($p in $launchEnv.env.PSObject.Properties) { $psi.Environment[$p.Name] = [string]$p.Value }
    # A harness run's server ends with the run (it starts in a kill-on-close Job and never
    # adopts one already running); the app's stays detached, so its next launch adopts it.
    if ($Launch -eq 'harness') { $psi.Environment['KEITORA_SERVER_LIFE'] = 'kill-on-close' }
    # The harness's command comes first: its Run settings' flags follow the command's name.
    $argv = if ($Launch -eq 'harness') { @($Rest) + @($launchEnv.args) } else { @($launchEnv.args) + $Rest }
    foreach ($a in $argv) { $psi.ArgumentList.Add([string]$a) }
    $proc = [Diagnostics.Process]::Start($psi)
    Write-Output "started $exeName on $($launchEnv.root): PID $($proc.Id)"
    exit 0
}
finally {
    Pop-Location
}
