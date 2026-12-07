# Keitora

Keitora is a desktop workspace for running coding agents across many git worktrees, with each agent
living in a terminal that a separate terminal server (herdr) keeps alive.

## Language

### Terminals

**Session**:
A Keitora-owned terminal running in a worktree (an agent or a shell), which Keitora tracks and can resume.
_Avoid_: herdr session, tab

**herdr server**:
The long-lived terminal server that keeps every Pane alive across Keitora restarts; one is shared by all Sessions.
_Avoid_: daemon (ambiguous), backend

**Workspace**:
herdr's container for Panes; each one Keitora or an experiment creates starts with a single root Pane.
_Avoid_: project (a Keitora concept), tab

**Pane**:
A terminal on the herdr server, usually behind a Session: it owns the process, the screen and the history.
_Avoid_: terminal (when you mean the herdr object), PTY

**Controller**:
The single client currently driving a Pane: its size becomes the Pane's size and its input reaches the process.
_Avoid_: viewer, attachment, bridge (the code's name for the process that acts as Controller)

**Takeover**:
Becoming a Pane's Controller, which ends the previous Controller's stream.
_Avoid_: attach (when the eviction matters), steal

**Frame**:
One screenful of output sent to a Controller, either a full redraw or a change since the last Frame.
_Avoid_: chunk, output packet

**Byte stream**:
A Pane's output delivered to its Controller as the bytes the process wrote, in order, for the client to
render itself; the alternative to Frames.
_Avoid_: raw frames, tee, passthrough

**Snapshot**:
A Pane's complete terminal state (screens, cursor, modes, colors) at one Stream offset, from which a Byte
stream continues with nothing missing or repeated.
_Avoid_: dump, screen read (a `pane read` is a lossy text capture, not a Snapshot)

**Stream offset**:
The position of a byte in a Pane's Byte stream, counted from the Pane's start; used to join a Snapshot to
the bytes after it and to detect loss.
_Avoid_: seq (a Frame's counter), cursor

**Live tail**:
The newest part of a Pane's output, where the view sits unless the user has scrolled back into history.
_Avoid_: bottom, follow mode

### Layout

**Rail**:
The side list of worktrees and their Sessions, used to switch what is shown.
_Avoid_: sidebar, nav

**Focus view**:
The layout that shows one Session's terminal at a time, switched from the Rail.
_Avoid_: single view, zoom

### Review

**Diff base**:
What a worktree's diff view compares its working tree against: the worktree's own override, else the project's default, else Auto (`origin/main`, then `main`, at the merge-base).
_Avoid_: base branch (where new worktrees start), merge base (one way of comparing, not the setting)

### Experiments

**Scratch pane**:
A Pane created by an experiment for its own use, never backing a Session, and closed when the experiment exits.
_Avoid_: test pane, temp session

**Reference app**:
The app an experiment is compared against, usually the installed Keitora running a matching number of
Sessions.
_Avoid_: control group, baseline build

### Running and testing

**Run settings**:
What a Keitora process is told when it starts: which Keitora home, registry, data folder and herdr server to use, which user profile and Claude and Codex folders the agents see, where pane env comes from, and how to find agent CLIs. Resolved once at startup; nothing below that reads the environment or picks a mode.
_Avoid_: mode, sandbox, live/sandbox switch

**Test home**:
A throwaway Keitora home seeded with placeholder git projects, which tests and manual checks launch Keitora against by passing Run settings. Only test code knows a home is a test home; Keitora itself treats it like any other.
_Avoid_: sandbox, sandbox home, staging config

**Fake agent**:
A stand-in for an agent CLI (claude, codex, agy) that tests put on a Test home's path, so Keitora launches it through the same code that launches a real agent.
_Avoid_: sandbox fake, mock agent

**Surface**:
One area of what the app's views can ask of Keitora (sessions, tasks, projects, diff, settings, agent updates, updates, perf), reached through its own interface.
_Avoid_: backend (for the whole), API, service

**Keitora handle**:
The one value the views hold: it bundles every Surface and the single event stream, and is built over a Test home, the user's home or the Demo world. Cheap to clone.
_Avoid_: backend, service locator, context

**App model**:
The one entity holding the app's shared state, which views subscribe to and act on through Intents. It holds no rules. Inside it sits `RailStore`, the plain store whose folds are tested without a window.
_Avoid_: global state, app state, view model

**Intent**:
One user action as a value (remove a project, claim a task, save settings), run by a controller through a Surface and folded once into the App model, or into the view that asked, by plain code.
_Avoid_: command, message, action (an Action is the Demo world's record of a Surface call)

**Demo world**:
An in-memory stand-in for every Surface, used for demos, screenshots, perf baselines and UI tests; it holds state, not rules.
_Avoid_: mock backend, fake backend

**Contract suite**:
The tests that run unchanged against both the Demo world and Keitora over a Test home, so the two can't drift apart.
_Avoid_: integration tests, parity tests

**Core**:
The library crate (`keitora-core`) holding Keitora's domain logic: registry, worktrees, sessions, status, transfer, diff.
_Avoid_: backend core, engine (the turn engine is one module inside it)

