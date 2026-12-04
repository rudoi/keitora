# Read-only before/after check for a GPUI live run on an isolated herdr server.
# Windows only: reads Win32_Process through CIM.
# (the Test home a live run uses comes from scripts/test-home.ps1).
#
#   pwsh scripts/live-snapshot.ps1 -Out $env:TEMP\kgp-check\before.json [-HerdrFolders]
#   pwsh scripts/live-snapshot.ps1 -Out $env:TEMP\kgp-check\after.json  [-HerdrFolders]
#   pwsh scripts/live-snapshot.ps1 -Compare $env:TEMP\kgp-check\before.json $env:TEMP\kgp-check\after.json
#   pwsh scripts/live-snapshot.ps1 -SelfTest    # the fixture rule on fixed strings only
#
# A snapshot records:
#   - every herdr.exe / keitora-herdr.exe process: PID, start time, full path, server or not;
#   - the live registry (%APPDATA%\keitora\keitora.toml): its modified time and size;
#   - the Keitora home's own state (top-level files, herdr\, logs\, <project>\shared\):
#     size and modified time of every file. Worktree checkouts are counted, not walked;
#   - with -HerdrFolders: names and modified times in %USERPROFILE%\.herdr (top level),
#     %APPDATA%\herdr and %LOCALAPPDATA%\herdr.
#
# -Compare exits 1, printing each finding, when:
#   - the before snapshot holds no live herdr server, a live server from before is gone
#     or has another start time, or a server appeared during the run;
#   - a process runs from a herdr-stock\ or herdr-build\ folder after the run (an
#     isolated leftover);
#   - a Keitora-home file the live processes don't write changed, appeared or vanished
#     (the live Keitora and herdr keep writing their databases, logs and session
#     snapshots: those changes are listed, not failed);
#   - the registry vanished, shrank below half its size, or changed and now holds a
#     Test-home fixture (proj, other-proj, shared-tools, a scale world's proj-NN, or a
#     temp path); any other change (the live Keitora writes it too) is listed only;
#   - herdr's folders differ.
# Exit 2 on bad usage or an unreadable snapshot. -SelfTest reads nothing: it runs the
# fixture rule on fixed strings and exits 0 when every case holds, 1 otherwise.
#
# It never writes outside -Out, never opens the registry for writing, and never
# selects or stops a process. Its output holds real paths: keep it under %TEMP%.

[CmdletBinding(DefaultParameterSetName = 'Out')]
param(
    [Parameter(ParameterSetName = 'Out', Mandatory)] [string] $Out,
    [Parameter(ParameterSetName = 'Out')] [switch] $HerdrFolders,
    [Parameter(ParameterSetName = 'Compare', Mandatory, Position = 0)] [string] $Compare,
    [Parameter(ParameterSetName = 'Compare', Mandatory, Position = 1)] [string] $After,
    [Parameter(ParameterSetName = 'SelfTest', Mandatory)] [switch] $SelfTest
)

$ErrorActionPreference = 'Stop'

# Keitora-home paths (relative, backslashes) the live Keitora or herdr write on their own.
$LiveChurn = @(
    '\.db$', '\.db-wal$', '\.db-shm$', '\.db-journal$',
    '^logs\\',
    '^herdr\\config\\herdr\\herdr-(server|client)\.log',
    '^herdr\\config\\herdr\\session\.json$',
    '^herdr\\config\\herdr\\session-snapshots\\',
    '^herdr\\keymap\.json$'
)

function Get-Stamp([datetime] $t) { $t.ToUniversalTime().ToString('o') }

# The same resolution as the Run settings in keitora_core::run: a blank
# (empty or whitespace-only) or relative KEITORA_HOME counts as unset. Absolute means
# X:\ or a UNC \\ path (either slash), as Path::is_absolute judges it on Windows.
function Test-UsableHome([string] $value) {
    -not [string]::IsNullOrWhiteSpace($value) -and $value -match '^([A-Za-z]:[\\/]|[\\/]{2})'
}

function Get-KeitoraHome {
    if (Test-UsableHome $env:KEITORA_HOME) { return $env:KEITORA_HOME }
    Join-Path $env:USERPROFILE '.keitora'
}

function Get-HomeState([string] $root) {
    if (-not (Test-Path -LiteralPath $root -PathType Container)) { return $null }
    # The spelling the walk reports (dot segments, short names and links resolved),
    # so the relative keys line up.
    $root = (Get-Item -LiteralPath $root -Force).FullName.TrimEnd([char]92, [char]47)
    $files = [ordered]@{}
    function Add-Files([string] $dir, [switch] $Recurse) {
        Get-ChildItem -LiteralPath $dir -File -Force -Recurse:$Recurse -ErrorAction SilentlyContinue |
            ForEach-Object {
                $rel = $_.FullName.Substring($root.Length).TrimStart('\', '/')
                $files[$rel] = @($_.Length, (Get-Stamp $_.LastWriteTimeUtc))
            }
    }
    Add-Files $root
    $worktrees = 0
    foreach ($d in Get-ChildItem -LiteralPath $root -Directory -Force) {
        if ($d.Name -in @('herdr', 'logs')) { Add-Files $d.FullName -Recurse; continue }
        foreach ($sub in Get-ChildItem -LiteralPath $d.FullName -Directory -Force -ErrorAction SilentlyContinue) {
            if ($sub.Name -eq 'shared') { Add-Files $sub.FullName -Recurse } else { $worktrees++ }
        }
        Add-Files $d.FullName
    }
    [ordered]@{ root = $root; worktrees_skipped = $worktrees; files = $files }
}

function Get-Folders {
    $dirs = @(
        (Join-Path $env:USERPROFILE '.herdr'),
        (Join-Path $env:APPDATA 'herdr'),
        (Join-Path $env:LOCALAPPDATA 'herdr')
    )
    $out = [ordered]@{}
    foreach ($d in $dirs) {
        $entries = [ordered]@{}
        if (Test-Path -LiteralPath $d) {
            Get-ChildItem -LiteralPath $d -Force | Sort-Object Name |
                ForEach-Object { $entries[$_.Name] = Get-Stamp $_.LastWriteTimeUtc }
        }
        $out[$d] = $entries
    }
    $out
}

function New-Snapshot {
    $procs = @(Get-CimInstance Win32_Process -Filter "Name='herdr.exe' OR Name='keitora-herdr.exe'" |
        Sort-Object ProcessId | ForEach-Object {
            [ordered]@{
                pid       = [int] $_.ProcessId
                start_utc = Get-Stamp $_.CreationDate
                path      = $_.ExecutablePath
                server    = [bool] ($_.CommandLine -match '\sserver\s*$')
            }
        })
    $reg = Join-Path $env:APPDATA 'keitora\keitora.toml'
    $regItem = if (Test-Path -LiteralPath $reg) { Get-Item -LiteralPath $reg } else { $null }
    [ordered]@{
        taken_utc     = Get-Stamp (Get-Date)
        processes     = $procs
        registry      = [ordered]@{
            path      = $reg
            mtime_utc = if ($regItem) { Get-Stamp $regItem.LastWriteTimeUtc } else { $null }
            size      = if ($regItem) { $regItem.Length } else { $null }
        }
        keitora_home  = Get-HomeState (Get-KeitoraHome)
        herdr_folders = if ($HerdrFolders) { Get-Folders } else { $null }
    }
}

# Whether a registry text holds a Test-home fixture: a placeholder project name (the
# standard world's, or a scale world's proj-NN) as a whole path or quoted component, or a
# path under the temp folder.
function Test-Fixture([string] $text) {
    if ($text -match '(?im)["''/\\](proj|other-proj|shared-tools|proj-\d{2})["''/\\]') { return $true }
    $tmp = [IO.Path]::GetTempPath().TrimEnd('\')
    foreach ($spelling in @($tmp, $tmp.Replace('\', '/'), $tmp.Replace('\', '\\'))) {
        if ($text.IndexOf($spelling, [StringComparison]::OrdinalIgnoreCase) -ge 0) { return $true }
    }
    $false
}

function Compare-Snapshot($a, $b) {
    $fail = [System.Collections.Generic.List[string]]::new()
    $note = [System.Collections.Generic.List[string]]::new()

    $before = @($a.processes | Where-Object { $_.server })
    if ($before.Count -eq 0) {
        $fail.Add('no live herdr server in the before snapshot: nothing to check the run against')
    }
    foreach ($q in @($b.processes | Where-Object { $_.server })) {
        if (-not ($before | Where-Object { $_.pid -eq $q.pid })) {
            $fail.Add("a herdr server appeared during the run: PID $($q.pid) ($($q.path))")
        }
    }
    foreach ($p in $before) {
        $q = @($b.processes | Where-Object { $_.pid -eq $p.pid })
        if ($q.Count -eq 0) { $fail.Add("live server PID $($p.pid) is gone") }
        elseif ($q[0].start_utc -ne $p.start_utc) { $fail.Add("PID $($p.pid) has another start time") }
    }
    foreach ($q in @($b.processes)) {
        if ($q.path -match '\\herdr-(stock|build)\\') {
            $fail.Add("PID $($q.pid) still runs from an isolated binary folder: $($q.path)")
        }
    }

    $ka = $a.keitora_home; $kb = $b.keitora_home
    if ($null -eq $ka -or $null -eq $kb) {
        $fail.Add('no Keitora home in one of the snapshots')
    } else {
        $fa = $ka.files; $fb = $kb.files
        $names = @($fa.PSObject.Properties.Name) + @($fb.PSObject.Properties.Name) | Sort-Object -Unique
        foreach ($n in $names) {
            $x = $fa.$n; $y = $fb.$n
            $what = if ($null -eq $x) { 'appeared' } elseif ($null -eq $y) { 'vanished' }
                    elseif ($x[0] -ne $y[0] -or $x[1] -ne $y[1]) { 'changed' } else { $null }
            if (-not $what) { continue }
            $churn = $false
            foreach ($re in $LiveChurn) { if ($n -match $re) { $churn = $true; break } }
            if ($churn) { $note.Add("keitora home: $n $what (live writer)") }
            else { $fail.Add("keitora home: $n $what") }
        }
    }

    if ($a.registry.mtime_utc -ne $b.registry.mtime_utc) {
        $path = $b.registry.path
        if ($null -ne $a.registry.mtime_utc -and -not ($path -and (Test-Path -LiteralPath $path))) {
            $fail.Add("REGISTRY $path vanished during the run")
        } elseif ($a.registry.size -gt 0 -and $b.registry.size -lt [math]::Ceiling($a.registry.size / 2)) {
            # A real Keitora edits a project or two; a clobber writes a near-empty default.
            $fail.Add("REGISTRY $path shrank from $($a.registry.size) to $($b.registry.size) bytes")
        } elseif (Test-Fixture ([IO.File]::ReadAllText($path))) {
            $fail.Add("REGISTRY $path changed and holds a Test-home fixture")
        } else {
            $note.Add("registry changed ($($a.registry.mtime_utc) -> $($b.registry.mtime_utc)), no fixtures")
        }
    }

    if ($null -ne $a.herdr_folders -or $null -ne $b.herdr_folders) {
        $ja = $a.herdr_folders | ConvertTo-Json -Depth 5 -Compress
        $jb = $b.herdr_folders | ConvertTo-Json -Depth 5 -Compress
        if ($ja -ne $jb) { $fail.Add("herdr's folders differ") }
    }

    foreach ($n in $note) { Write-Output "note: $n" }
    foreach ($f in $fail) { Write-Output "FAIL: $f" }
    if ($fail.Count -eq 0) { Write-Output 'ok: live servers, the Keitora home and herdr folders unchanged' }
    $script:failed = $fail.Count -gt 0
}

if ($PSCmdlet.ParameterSetName -eq 'SelfTest') {
    $cases = @(
        @('D:\scratch\scale\repos\proj-01\x', $true),
        @('path = "D:/scratch/scale/repos/proj-11"', $true),
        @('D:\scratch\std\repos\proj\x', $true),
        @('D:\scratch\scale\repos\proj-1\x', $false),
        @('D:\scratch\scale\repos\proj-001\x', $false),
        @('D:\src\harbor-tools\x', $false)
    )
    $bad = 0
    foreach ($c in $cases) {
        $got = [bool](Test-Fixture $c[0])
        $mark = if ($got -eq $c[1]) { 'ok' } else { $bad++; 'FAIL' }
        Write-Output "${mark}: Test-Fixture '$($c[0])' is $got (want $($c[1]))"
    }
    exit $(if ($bad -eq 0) { 0 } else { 1 })
}

if ($PSCmdlet.ParameterSetName -eq 'Out') {
    $snap = New-Snapshot
    $dir = Split-Path -Parent $Out
    if ($dir -and -not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    $snap | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $Out -Encoding utf8
    $servers = @($snap.processes | Where-Object { $_.server } | ForEach-Object { "$($_.pid)@$($_.start_utc)" })
    Write-Output "servers=$($servers -join ',')"
    Write-Output "registry_mtime=$($snap.registry.mtime_utc)"
    Write-Output "keitora_home_files=$(if ($snap.keitora_home) { @($snap.keitora_home.files.Keys).Count } else { missing })"
    exit 0
}

try {
    $a = Get-Content -LiteralPath $Compare -Raw | ConvertFrom-Json
    $b = Get-Content -LiteralPath $After -Raw | ConvertFrom-Json
} catch {
    Write-Error "cannot read a snapshot: $_" -ErrorAction Continue
    exit 2
}
Compare-Snapshot $a $b
exit $(if ($script:failed) { 1 } else { 0 })
