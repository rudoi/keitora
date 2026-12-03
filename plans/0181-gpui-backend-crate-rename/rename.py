#!/usr/bin/env python3
"""Regenerate the GPUI backend crate rename against the current trunk.

One-off tooling for the backend crate rename (see the plan next to this directory). Run it
from the repo root with `python -I`:

    python -I plans/0181-gpui-backend-crate-rename/rename.py --phase all --commit \
        --trailer "Co-Authored-By: ..."

Phases (run in order; each leaves a tree that builds):

    1  move the mock backend out of gpui/backend into gpui/backend-mock (keitora-ui-backend-mock)
    2  rename the seam gpui/backend -> gpui/backend-api (keitora-ui-backend-api)
    3  rename the live crate gpui/backend-real -> gpui/backend (keitora-ui-backend)

The name `keitora_ui_backend` means the seam before phase 2 and the live crate after phase 3,
so the phases only run in order, and each one's rewrites are safe only in the state the
previous phase left.

`--rewrite-only --phase N` skips the moves and the code splits and runs only phase N's text
rewrites, for a lane rebased onto the phase-N commit. It is idempotent within that phase.

Files are discovered (git ls-files / git grep and small Rust-aware parsing), never listed by
hand. The code-level splits (World::scenario, ACTIVITY_POLL, the mock's contract runs) anchor
on item names and stop with an error when an anchor is missing, instead of guessing.

Every cargo call and commit waits for a quiet minute first (no UnrealBuildTool/cl/link for
60 s, and enough free RAM) unless `--no-gate` is given.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import time
from dataclasses import dataclass, field
from pathlib import Path

# --- layout ------------------------------------------------------------------------------

SEAM = "gpui/backend"  # before phase 2
API = "gpui/backend-api"
MOCK = "gpui/backend-mock"
REAL = "gpui/backend-real"  # before phase 3
LIVE = "gpui/backend"  # after phase 3

API_PKG = "keitora-ui-backend-api"
MOCK_PKG = "keitora-ui-backend-mock"
SEAM_CRATE = "keitora_ui_backend"  # the seam's crate ident until phase 2
MOCK_CRATE = "keitora_ui_backend_mock"

# Every module the seam's lib.rs declares must be classified here. A new module on trunk
# stops the run until someone puts it on one side: the script never guesses.
MOCK_MODULES = {"mock", "mock_diff", "mock_settings", "scenario", "folders"}
API_MODULES = {
    "backend",
    "contract",
    "contract_flows",
    "settings_contract",
    "timer",
    "updates",
    "updates_contract",
    "world",
}
# The new module in the mock crate that carries `Scenario::from_world`.
FROM_WORLD_MODULE = "world_scenario"

COMMITS = {
    1: (
        "refactor(gpui): move the mock backend into its own crate",
        "The mock backend, its scenarios and fixtures move out of the seam crate into\n"
        "gpui/backend-mock (keitora-ui-backend-mock). World::scenario becomes\n"
        "Scenario::from_world in the mock, ACTIVITY_POLL moves to the seam, and the mock's\n"
        "contract runs move with it.",
    ),
    2: (
        "refactor(gpui): rename the backend seam crate to keitora-ui-backend-api",
        "gpui/backend becomes gpui/backend-api, freeing the keitora-ui-backend name for the\n"
        "live crate.",
    ),
    3: (
        "refactor(gpui): make the live backend gpui/backend",
        "gpui/backend-real (keitora-ui-backend-real) becomes gpui/backend\n"
        "(keitora-ui-backend).",
    ),
}

DESCRIPTIONS = {
    "api": "The GPUI rail's backend seam: an async Backend trait, its event stream, the "
    "registry world both backends load, and the contract suites every backend runs.",
    "mock": "The GPUI rail's deterministic mock backend, driven by JSON scenarios: the demo "
    "world, screenshots, perf runs and the app's tests.",
    "live": "The GPUI app's live backend: the Backend seam over Keitora's backend core, and "
    "the sandbox home it runs on until the user signs off on live data.",
    "app": "Keitora's focus view as a native GPUI app: the rail, fed by a backend behind the "
    "keitora-ui-backend-api seam (the live one, or the mock for demos and tests), next to "
    "the selected lane's terminal pane.",
}

BUSY_IMAGES = {"unrealbuildtool.exe", "cl.exe", "link.exe"}


class Abort(Exception):
    pass


def die(msg: str) -> None:
    raise Abort(msg)


# --- summary -----------------------------------------------------------------------------


@dataclass
class Summary:
    moved: list[tuple[str, str]] = field(default_factory=list)
    edited: set[str] = field(default_factory=set)
    created: set[str] = field(default_factory=set)
    notes: list[str] = field(default_factory=list)

    def report(self, phase: int) -> None:
        print(f"\n== phase {phase} summary")
        print(f"   moved:   {len(self.moved)}")
        for a, b in self.moved:
            print(f"     {a} -> {b}")
        moved_to = {b for _, b in self.moved}
        edited = sorted(self.edited - self.created)
        in_place = [p for p in edited if not any(p == d or p.startswith(d + "/") for d in moved_to)]
        print(f"   edited:  {len(edited)} ({len(in_place)} in place, "
              f"{len(edited) - len(in_place)} also moved)")
        for p in edited:
            print(f"     {p}")
        print(f"   created: {len(self.created)}")
        for p in sorted(self.created):
            print(f"     {p}")
        for n in self.notes:
            print(f"   note: {n}")


S = Summary()

# --- process helpers ---------------------------------------------------------------------

ROOT = Path.cwd()
ARGS: argparse.Namespace


def run(cmd: list[str], *, check: bool = True, capture: bool = True, env=None) -> str:
    r = subprocess.run(
        cmd,
        cwd=ROOT,
        text=True,
        encoding="utf-8",
        capture_output=capture,
        env=env,
    )
    if check and r.returncode != 0:
        out = (r.stdout or "") + (r.stderr or "")
        die(f"command failed ({r.returncode}): {' '.join(cmd)}\n{out}")
    return r.stdout if capture else ""


def git(*a: str, check: bool = True) -> str:
    return run(["git", *a], check=check)


def tracked(prefix: str = "") -> list[str]:
    out = git("ls-files", "-z", *([prefix] if prefix else []))
    return [p for p in out.split("\0") if p]


def is_tracked_dir(d: str) -> bool:
    return bool(git("ls-files", d + "/").strip())


def read(p: str) -> str:
    with open(ROOT / p, encoding="utf-8", newline="") as f:
        return f.read()


def write(p: str, text: str) -> None:
    path = ROOT / p
    old = path.read_text(encoding="utf-8") if path.exists() else None
    if old == text:
        return
    path.parent.mkdir(parents=True, exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="") as f:
        f.write(text)
    if old is None:
        S.created.add(p)
    S.edited.add(p)


def git_mv(src: str, dst: str) -> None:
    (ROOT / dst).parent.mkdir(parents=True, exist_ok=True)
    git("mv", src, dst)
    S.moved.append((src, dst))


def cargo_env() -> dict:
    env = dict(os.environ)
    env["CARGO_BUILD_JOBS"] = str(ARGS.jobs)
    if ARGS.tmp:
        for k in ("TMP", "TEMP", "TMPDIR"):
            env[k] = ARGS.tmp
    return env


# --- quiet-minute gate -------------------------------------------------------------------


def free_ram_gb() -> float | None:
    if os.name == "nt":
        import ctypes

        class MEMORYSTATUSEX(ctypes.Structure):
            _fields_ = [
                ("dwLength", ctypes.c_ulong),
                ("dwMemoryLoad", ctypes.c_ulong),
                ("ullTotalPhys", ctypes.c_ulonglong),
                ("ullAvailPhys", ctypes.c_ulonglong),
                ("ullTotalPageFile", ctypes.c_ulonglong),
                ("ullAvailPageFile", ctypes.c_ulonglong),
                ("ullTotalVirtual", ctypes.c_ulonglong),
                ("ullAvailVirtual", ctypes.c_ulonglong),
                ("ullAvailExtendedVirtual", ctypes.c_ulonglong),
            ]

        st = MEMORYSTATUSEX()
        st.dwLength = ctypes.sizeof(MEMORYSTATUSEX)
        ctypes.windll.kernel32.GlobalMemoryStatusEx(ctypes.byref(st))
        return st.ullAvailPhys / 2**30
    try:
        for line in open("/proc/meminfo"):
            if line.startswith("MemAvailable:"):
                return int(line.split()[1]) / 2**20
    except OSError:
        pass
    return None


def busy_images() -> set[str]:
    if os.name == "nt":
        out = run(["tasklist", "/FO", "CSV", "/NH"], check=False)
        names = {line.split('","')[0].strip('"').lower() for line in out.splitlines() if line}
    else:
        out = run(["ps", "-A", "-o", "comm="], check=False)
        names = {os.path.basename(l.strip()).lower() + ".exe" for l in out.splitlines()}
    return names & BUSY_IMAGES


def quiet_minute(what: str) -> None:
    if ARGS.no_gate:
        return
    print(f"-- waiting for a quiet minute before {what}", flush=True)
    start = time.monotonic()
    while True:
        busy = busy_images()
        ram = free_ram_gb()
        reason = None
        if busy:
            reason = "busy: " + ", ".join(sorted(busy))
        elif ram is not None and ram < ARGS.min_ram_gb:
            reason = f"free RAM {ram:.1f} GB < {ARGS.min_ram_gb} GB"
        if reason:
            print(f"   {reason}; restarting the minute", flush=True)
            start = time.monotonic()
        elif time.monotonic() - start >= 60:
            return
        time.sleep(5)


def cargo(*a: str) -> None:
    quiet_minute("cargo " + " ".join(a))
    print(f"-- cargo {' '.join(a)}", flush=True)
    r = subprocess.run(["cargo", *a], cwd=ROOT, env=cargo_env())
    if r.returncode != 0:
        die(f"cargo {' '.join(a)} failed ({r.returncode})")


# --- Rust-aware scanning -----------------------------------------------------------------

CODE, STR, COMMENT = 0, 1, 2


class Src:
    """A Rust source text with a per-char kind (code, string, comment) and bracket pairs."""

    def __init__(self, text: str):
        self.text = text
        n = len(text)
        kind = bytearray(n)
        pairs: dict[int, int] = {}
        stack: list[int] = []
        i = 0
        ident = re.compile(r"[A-Za-z0-9_]")
        raw = re.compile(r'b?r(#*)"')
        while i < n:
            c = text[i]
            if c == "/" and text.startswith("//", i):
                j = text.find("\n", i)
                j = n if j < 0 else j
                kind[i:j] = b"\x02" * (j - i)
                i = j
                continue
            if c == "/" and text.startswith("/*", i):
                depth, j = 1, i + 2
                while j < n and depth:
                    if text.startswith("/*", j):
                        depth, j = depth + 1, j + 2
                    elif text.startswith("*/", j):
                        depth, j = depth - 1, j + 2
                    else:
                        j += 1
                kind[i:j] = b"\x02" * (j - i)
                i = j
                continue
            m = raw.match(text, i) if c in "rb" else None
            if m and (i == 0 or not ident.match(text[i - 1])):
                close = '"' + m.group(1)
                j = text.find(close, m.end())
                j = n if j < 0 else j + len(close)
                kind[i:j] = b"\x01" * (j - i)
                i = j
                continue
            if c == '"':
                j = i + 1
                while j < n and text[j] != '"':
                    j += 2 if text[j] == "\\" else 1
                j += 1
                kind[i:j] = b"\x01" * (j - i)
                i = j
                continue
            if c == "'":
                if i + 1 < n and text[i + 1] == "\\":
                    j = i + 3  # past the backslash and the escaped char ('\\', '\'')
                    while j < n and text[j] != "'":
                        j += 2 if text[j] == "\\" else 1
                    j += 1
                    kind[i:j] = b"\x01" * (j - i)
                    i = j
                    continue
                if i + 2 < n and text[i + 2] == "'" and text[i + 1] != "'":
                    kind[i : i + 3] = b"\x01" * 3
                    i += 3
                    continue
                i += 1  # a lifetime
                continue
            if c in "([{":
                stack.append(i)
            elif c in ")]}":
                if not stack:
                    die(f"unbalanced '{c}' at offset {i}")
                o = stack.pop()
                pairs[o] = i
                pairs[i] = o
            i += 1
        if stack:
            die(f"unclosed bracket at offset {stack[-1]}")
        self.kind = kind
        self.pairs = pairs

    def is_code(self, i: int) -> bool:
        return self.kind[i] == CODE

    def no_comments(self) -> str:
        """The text with comments blanked (same offsets)."""
        return "".join(c if k != COMMENT or c == "\n" else " " for c, k in zip(self.text, self.kind))

    def code_only(self) -> str:
        """The text with strings and comments blanked (same offsets)."""
        return "".join(c if k == CODE or c == "\n" else " " for c, k in zip(self.text, self.kind))


def line_of(text: str, i: int) -> int:
    return text.count("\n", 0, i) + 1


def split_top(inner: str, where: str) -> list[str]:
    """Split a use-tree brace body at its top-level commas."""
    if "//" in inner or "/*" in inner:
        die(f"{where}: a comment inside a use group; split it by hand")
    items, depth, cur = [], 0, []
    for c in inner:
        if c == "{":
            depth += 1
        elif c == "}":
            depth -= 1
        if c == "," and depth == 0:
            items.append("".join(cur))
            cur = []
        else:
            cur.append(c)
    items.append("".join(cur))
    return [" ".join(i.split()) for i in items if i.strip()]


def first_seg(item: str) -> str:
    m = re.match(r"\s*(?:::)?([A-Za-z_][A-Za-z0-9_]*)", item)
    if not m:
        die(f"cannot read the first path segment of {item!r}")
    return m.group(1)


def use_leaves(tree: str, where: str) -> list[tuple[str, str]]:
    """(name, full path) for every leaf of a use tree like `a::{b, c as d, e::{f}}`."""
    tree = " ".join(tree.split())
    if "{" in tree:
        k = tree.index("{")
        prefix = tree[:k]
        if not tree.endswith("}"):
            die(f"{where}: cannot parse use tree {tree!r}")
        out = []
        for item in split_top(tree[k + 1 : -1], where):
            for name, path in use_leaves(item, where):
                out.append((name, prefix + path if path != "self" else prefix.rstrip(":")))
        return out
    if " as " in tree:
        path, alias = tree.split(" as ")
        return [(alias.strip(), path.strip())]
    if tree.endswith("*"):
        die(f"{where}: glob import {tree!r}; the script never resolves globs")
    name = tree.rsplit("::", 1)[-1]
    return [(name, tree)]


# --- top-level items of a Rust file ------------------------------------------------------


@dataclass
class Item:
    start: int  # first char of its doc comments / attributes
    head: int  # first char of the item itself
    end: int  # one past its `;` or closing `}`
    text: str  # from head to end

    def full(self, src: str) -> str:
        return src[self.start : self.end]


def top_items(src: Src) -> tuple[int, list[Item]]:
    """The end of the leading `//!` header, and the top-level items after it."""
    text, n = src.text, len(src.text)
    i = 0
    header_end = 0
    while i < n:
        j = text.find("\n", i)
        j = n if j < 0 else j + 1
        if text[i:j].lstrip().startswith("//!") or (header_end and not text[i:j].strip()):
            if text[i:j].lstrip().startswith("//!"):
                header_end = j
            i = j
            continue
        break
    i = header_end
    items: list[Item] = []
    pending = None
    while i < n:
        while i < n and text[i] in " \t\r\n":
            i += 1
        if i >= n:
            break
        if text.startswith("//", i) and not text.startswith("///", i):
            i = text.find("\n", i)
            i = n if i < 0 else i + 1
            pending = None
            continue
        if text.startswith("///", i):
            pending = i if pending is None else pending
            i = text.find("\n", i)
            i = n if i < 0 else i + 1
            continue
        if text.startswith("#[", i) or text.startswith("#![", i):
            pending = i if pending is None else pending
            b = text.index("[", i)
            i = src.pairs[b] + 1
            continue
        head = i
        j = i
        semi_item = re.match(
            r"(?:pub(?:\([^)]*\))?\s+)?(?:use|const|static|type|extern\s+crate)\b",
            text[head : head + 64],
        )
        while j < n:
            if src.is_code(j):
                if text[j] == ";":
                    j += 1
                    break
                if text[j] == "{" and semi_item:
                    j = src.pairs[j] + 1
                    continue
                if text[j] == "{":
                    j = src.pairs[j] + 1
                    # `impl X { } ` and `mod m { }` end at the brace; a `struct S { };` is rare.
                    break
                if text[j] in "([":
                    j = src.pairs[j] + 1
                    continue
            j += 1
        items.append(Item(pending if pending is not None else head, head, j, text[head:j]))
        pending = None
        i = j
    return header_end, items


def remove_spans(text: str, spans: list[tuple[int, int]]) -> str:
    for a, b in sorted(spans, reverse=True):
        # take the item's own line break, and one blank line before it if that leaves two
        while b < len(text) and text[b] in " \t":
            b += 1
        if b < len(text) and text[b] == "\n":
            b += 1
        text = text[:a] + text[b:]
    return re.sub(r"\n{3,}", "\n\n", text)


def lib_exports(lib_text: str, src_dir: str) -> dict[str, str]:
    """name -> kind for everything a crate root makes nameable from outside."""
    src = Src(lib_text)
    _, items = top_items(src)
    out: dict[str, str] = {}
    for it in items:
        t = it.text
        if m := re.match(r"pub\s+mod\s+(\w+)\s*[;{]", t):
            out[m.group(1)] = "mod"
        elif m := re.match(r"pub\s+use\s+(.*);\s*$", t, re.S):
            for name, _ in use_leaves(m.group(1), f"{src_dir}/lib.rs"):
                out[name] = "use"
        elif m := re.match(
            r"pub\s+(?:const|static|fn|struct|enum|trait|type)\s+(\w+)", t
        ):
            out[m.group(1)] = "item"
    for p in tracked(src_dir):
        if p.endswith(".rs"):
            for m in re.finditer(r"#\[macro_export\]\s*macro_rules!\s*(\w+)", read(p)):
                out[m.group(1)] = "macro"
    return out


def private_imports(lib_text: str, crate: str) -> dict[str, bool]:
    """Names a crate root imports from `crate` with a plain `use`: name -> cfg(test) only."""
    src = Src(lib_text)
    _, items = top_items(src)
    out: dict[str, bool] = {}
    for it in items:
        m = re.match(rf"use\s+{crate}::(.*);\s*$", it.text, re.S)
        if m:
            test_only = "#[cfg(test)]" in lib_text[it.start : it.head]
            for name, _ in use_leaves(m.group(1), "lib.rs"):
                out[name] = test_only
    return out


def declared_modules(lib_text: str) -> dict[str, str]:
    """name -> the `mod` item text, for every `mod x;` in a crate root."""
    src = Src(lib_text)
    _, items = top_items(src)
    out = {}
    for it in items:
        if m := re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", it.text):
            out[m.group(1)] = it.text
    return out


def path_attr_files(text: str, base_dir: str) -> list[str]:
    """Files a module pulls in with `#[path = "..."]`, relative to the repo root."""
    return [f"{base_dir}/{m.group(1)}" for m in re.finditer(r'#\[path\s*=\s*"([^"]+)"\]', text)]


def test_ranges(src: Src) -> list[tuple[int, int]]:
    """Spans of items under `#[cfg(test)]` (top-level or nested), for test-only detection."""
    out = []
    for m in re.finditer(r"#\[cfg\(test\)\]", src.text):
        if not src.is_code(m.start()):
            continue
        j = m.end()
        n = len(src.text)
        while j < n:
            if src.is_code(j):
                c = src.text[j]
                if c == ";":
                    j += 1
                    break
                if c == "{":
                    j = src.pairs[j] + 1
                    break
                if c in "([":
                    j = src.pairs[j] + 1
                    continue
            j += 1
        out.append((m.start(), j))
    return out


# --- path rewriting ----------------------------------------------------------------------


def rewrite_crate_paths(path: str, text: str, token: str, classify) -> str:
    """Retarget `token::…` paths by their first segment, splitting `use token::{…};` groups.

    classify(seg) returns the crate token the segment belongs to, or None when unknown.
    """
    src = Src(text)
    if token == "crate":
        pat = re.compile(r"(?<![\w$])crate::")
    else:
        pat = re.compile(rf"(?<![\w$]){re.escape(token)}::")
    edits: list[tuple[int, int, str]] = []
    for m in pat.finditer(text):
        i, j = m.start(), m.end()
        kind = src.kind[i]
        if kind == STR:
            continue
        where = f"{path}:{line_of(text, i)}"
        nxt = text[j] if j < len(text) else ""
        if nxt == "*":
            die(f"{where}: glob import from {token}; split it by hand")
        if nxt == "{":
            if kind == COMMENT:
                continue
            close = src.pairs[j]
            items = split_top(text[j + 1 : close], where)
            targets = []
            for it in items:
                seg = first_seg(it)
                if seg == "self":
                    targets.append(token)
                    continue
                t = classify(seg)
                if t is None:
                    die(f"{where}: `{token}::{seg}` is on no side of the symbol table")
                targets.append(t)
            if all(t == token for t in targets):
                continue
            before = text[max(0, i - 300) : i]
            um = re.search(r"((?:pub(?:\([^)]*\))?\s+)?use\s+)(::)?$", before)
            after = re.match(r"\s*;", text[close + 1 :])
            if not um or not after:
                die(f"{where}: a `{token}::{{…}}` group that is not a whole use statement")
            stmt_start = i - len(before) + um.start()
            vis = um.group(1)
            semi = close + 1 + after.end()
            line_start = text.rfind("\n", 0, stmt_start) + 1
            indent = text[line_start:stmt_start]
            if indent.strip():
                die(f"{where}: a use statement that does not start its line")
            # attributes on the lines just above apply to every split statement
            attrs = []
            k = line_start
            while k > 0:
                prev_start = text.rfind("\n", 0, k - 1) + 1
                line = text[prev_start : k - 1].strip()
                if line.startswith("#[") and line.endswith("]"):
                    attrs.insert(0, line)
                    k = prev_start
                else:
                    break
            groups: dict[str, list[str]] = {}
            for it, t in zip(items, targets):
                groups.setdefault(t, []).append(it)
            stmts = []
            for t, its in groups.items():
                body = its[0] if len(its) == 1 and "{" not in its[0] else "{" + ", ".join(its) + "}"
                if len(its) == 1 and "{" in its[0]:
                    body = its[0]
                stmts.append(f"{vis}{t}::{body};")
            joiner = "\n" + "".join(f"{indent}{a}\n" for a in attrs) + indent
            edits.append((stmt_start, semi, joiner.join(stmts)))
            continue
        seg_m = re.match(r"[A-Za-z_][A-Za-z0-9_]*", text[j:])
        if not seg_m:
            continue
        seg = seg_m.group(0)
        t = classify(seg)
        if t is None:
            if kind == COMMENT:
                continue
            die(f"{where}: `{token}::{seg}` is on no side of the symbol table")
        if t != token:
            if t == "crate" and text[max(0, i - 2) : i] == "::":
                die(f"{where}: `::{token}::{seg}` cannot become a crate-relative path")
            edits.append((i, j - 2, t))
    for a, b, new in sorted(edits, reverse=True):
        text = text[:a] + new + text[b:]
    return text


def crate_refs(text: str, token: str) -> list[tuple[str, int]]:
    """(first segment, offset) of every `token::…` path in code, use groups included."""
    src = Src(text)
    pat = re.compile(r"(?<![\w$])crate::" if token == "crate" else rf"(?<![\w$]){token}::")
    out = []
    for m in pat.finditer(text):
        if not src.is_code(m.start()):
            continue
        j = m.end()
        if j < len(text) and text[j] == "{":
            for it in split_top(text[j + 1 : src.pairs[j]], "crate_refs"):
                out.append((first_seg(it), m.start()))
        elif sm := re.match(r"\w+", text[j:]):
            out.append((sm.group(0), m.start()))
    return out


def rewrite_scenario_calls(path: str, text: str, scenario_path: str) -> str:
    """`RECV.scenario()` -> `<scenario_path>::from_world(&RECV)` (no `&` for a `&World` param)."""
    src = Src(text)
    edits = []
    for m in re.finditer(r"\.\s*scenario\(\)", text):
        dot = m.start()
        if not src.is_code(dot):
            continue
        k = dot
        # walk back over the receiver: idents, `::`, `.`, call/index groups, line breaks in chains
        while True:
            p = k
            while p > 0 and text[p - 1] in " \t\r\n":
                p -= 1
            if p > 0 and text[p - 1] in ")]":
                o = src.pairs[p - 1]
                k = o
                if k > 0 and re.match(r"[\w>]", text[k - 1]):
                    if text[k - 1] == ">":
                        die(f"{path}:{line_of(text, dot)}: a turbofish in a scenario() receiver")
                    k2 = k
                    while k2 > 0 and re.match(r"\w", text[k2 - 1]):
                        k2 -= 1
                    k = k2
                elif k == o:
                    break
            elif p > 0 and re.match(r"\w", text[p - 1]):
                k2 = p
                while k2 > 0 and re.match(r"\w", text[k2 - 1]):
                    k2 -= 1
                k = k2
            else:
                break
            q = k
            while q > 0 and text[q - 1] in " \t\r\n":
                q -= 1
            if text[max(0, q - 2) : q] == "::":
                k = q - 2
                continue
            if q > 0 and text[q - 1] == ".":
                k = q - 1
                continue
            break
        recv = text[k:dot].strip()
        if not recv or recv == "self":
            die(f"{path}:{line_of(text, dot)}: cannot read the receiver of `.scenario()`")
        borrow = "&"
        if re.fullmatch(r"\w+", recv) and re.search(rf"\b{recv}\s*:\s*&", text):
            borrow = ""
        new = f"{scenario_path}::from_world({borrow}{recv})"
        edits.append((k, m.end(), new))
        S.notes.append(f"{path}:{line_of(text, dot)}: {recv}.scenario() -> {new.split('(')[0]}(…)")
    for a, b, new in sorted(edits, reverse=True):
        text = text[:a] + new + text[b:]
    return text


def prune_use_names(text: str, only: set[str] | None = None) -> str:
    """Drop names from top-level `use` statements that the rest of the file never uses."""
    src = Src(text)
    _, items = top_items(src)
    code = src.code_only()
    use_spans = [(it.head, it.end) for it in items if re.match(r"(?:pub\s+)?use\s", it.text)]

    def used(name: str) -> bool:
        for mm in re.finditer(rf"\b{re.escape(name)}\b", code):
            if not any(a <= mm.start() < b for a, b in use_spans):
                return True
        return False

    edits = []
    for it in items:
        m = re.match(r"use\s+(.*);\s*$", it.text, re.S)
        if not m:
            continue
        leaves = use_leaves(m.group(1), "prune")
        drop = [n for n, _ in leaves if (only is None or n in only) and not used(n)]
        if not drop:
            continue
        keep = [(n, p) for n, p in leaves if n not in drop]
        tree = " ".join(m.group(1).split())
        if not keep:
            edits.append((it.start, it.end, None))
            continue
        if "{" not in tree or tree.count("{") > 1:
            die(f"prune: cannot rewrite nested use tree {tree!r}")
        prefix = tree[: tree.index("{")]
        names = [p[len(prefix) :] for _, p in keep]
        body = names[0] if len(names) == 1 else "{" + ", ".join(names) + "}"
        edits.append((it.head, it.end, f"use {prefix}{body};"))
    for a, b, new in sorted(edits, key=lambda e: e[0], reverse=True):
        if new is None:
            text = remove_spans(text, [(a, b)])
        else:
            text = text[:a] + new + text[b:]
    return text


# --- state -------------------------------------------------------------------------------


def tree_state() -> int:
    mock, api, real = is_tracked_dir(MOCK), is_tracked_dir(API), is_tracked_dir(REAL)
    back = is_tracked_dir("gpui/backend")
    if back and real and not mock and not api:
        return 0
    if back and real and mock and not api:
        return 1
    if not back and real and mock and api:
        return 2
    if back and not real and mock and api:
        return 3
    die(f"unrecognised layout: backend={back} backend-real={real} backend-mock={mock} "
        f"backend-api={api}")
    return -1


def text_files(exclude_plans: bool = True) -> list[str]:
    out = []
    for p in tracked():
        if exclude_plans and p.startswith("plans/"):
            continue
        if p.startswith("gpui/vendor/") or p.startswith("spikes/"):
            continue
        out.append(p)
    return out


def grep_files(fixed: str) -> list[str]:
    """Tracked text files (outside plans/) that contain `fixed`."""
    out = git("grep", "-l", "-I", "-F", "-e", fixed, "--", ".", ":!plans", check=False)
    return [p for p in out.splitlines() if p and not p.startswith(("gpui/vendor/", "spikes/"))]


def rs_files() -> list[str]:
    return [p for p in text_files() if p.endswith(".rs")]


def crate_of(path: str, state: int) -> str:
    if path.startswith(MOCK + "/"):
        return "mock"
    if state >= 2 and path.startswith(API + "/"):
        return "api"
    if state < 2 and path.startswith(SEAM + "/"):
        return "api"
    if state < 3 and path.startswith(REAL + "/"):
        return "live"
    if state >= 3 and path.startswith(LIVE + "/"):
        return "live"
    return "other"


# --- phase 1 -----------------------------------------------------------------------------


def phase1_split() -> None:
    """Moves and the code-level splits: run on the state-0 tree."""
    lib_p = f"{SEAM}/src/lib.rs"
    lib = read(lib_p)
    mods = declared_modules(lib)
    unknown = set(mods) - MOCK_MODULES - API_MODULES
    if unknown:
        die(f"{lib_p} declares unclassified modules {sorted(unknown)}; add them to "
            f"MOCK_MODULES or API_MODULES in rename.py")
    missing = MOCK_MODULES - set(mods)
    if missing:
        die(f"{lib_p} no longer declares mock modules {sorted(missing)}; update MOCK_MODULES")

    # every tracked file under the seam crate must be accounted for
    seam_files = set(tracked(SEAM))
    mock_files, api_files = [], []
    for side, names in ((mock_files, MOCK_MODULES), (api_files, API_MODULES)):
        for name in sorted(names & set(mods)):
            f = f"{SEAM}/src/{name}.rs"
            if f not in seam_files:
                die(f"module {name} is not at {f}; directory modules need a script update")
            side.append(f)
            side.extend(path_attr_files(read(f), f"{SEAM}/src"))
    fixtures = sorted(p for p in seam_files if p.startswith(f"{SEAM}/fixtures/"))
    known = set(mock_files) | set(api_files) | set(fixtures) | {lib_p, f"{SEAM}/Cargo.toml"}
    stray = seam_files - known
    if stray:
        die(f"files in {SEAM} the script does not know where to put: {sorted(stray)}")
    for f in api_files:
        if f.endswith("lib.rs") or f.endswith("world.rs"):
            continue
        if "fixtures/" in Src(read(f)).no_comments():
            die(f"{f} reads the fixtures, which move to the mock crate")

    # --- carve lib.rs
    src = Src(lib)
    header_end, items = top_items(src)
    mock_leaves: list[tuple[str, str]] = []
    carried_uses, carried_decls, carried_blocks, kept = [], [], [], []
    for it in items:
        t = it.text
        if m := re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", t):
            (carried_decls if m.group(1) in MOCK_MODULES else kept).append(it)
        elif m := re.match(r"pub\s+use\s+(\w+)::(.*);\s*$", t, re.S):
            if m.group(1) in MOCK_MODULES:
                carried_uses.append(it)
                mock_leaves += use_leaves(m.group(1) + "::" + m.group(2), lib_p)
            else:
                kept.append(it)
        else:
            kept.append(it)
    mock_names = {n for n, _ in mock_leaves} | MOCK_MODULES
    mock_ref = re.compile(
        r"\bcrate::(?:%s)\b|\b(?:%s)\b|\.scenario\(\)"
        % ("|".join(sorted(MOCK_MODULES)), "|".join(sorted(mock_names - {"ACTIVITY_POLL"})))
    )
    still = []
    for it in kept:
        code = Src(it.text).code_only()
        if mock_ref.search(code):
            if re.match(r"mod\s+\w+\s*\{", it.text) and "#[cfg(test)]" in lib[it.start : it.head]:
                carried_blocks.append(it)
                continue
            die(f"{lib_p}:{line_of(lib, it.head)}: a seam item that uses the mock: "
                f"{it.text.splitlines()[0]}")
        still.append(it)
    kept = still
    if not carried_blocks:
        die(f"{lib_p}: found none of the mock's contract runs (cfg(test) mod blocks)")

    # ACTIVITY_POLL: the seam re-exports it from backend.rs
    if "ACTIVITY_POLL" not in {n for n, _ in mock_leaves}:
        die(f"{lib_p}: ACTIVITY_POLL is not re-exported from the mock any more")
    backend_use = [it for it in kept if re.match(r"pub\s+use\s+backend::\{", it.text)]
    if len(backend_use) != 1:
        die(f"{lib_p}: expected one `pub use backend::{{…}}` statement")

    header = lib[:header_end]
    bullet = re.search(r"//! - \[`MockBackend`\][^\n]*\n(?://!   [^\n]*\n)*", header)
    if not bullet:
        die(f"{lib_p}: the crate doc's MockBackend bullet is gone; update the doc edit")
    mock_bullet = bullet.group(0)
    api_header = header.replace(mock_bullet, "")
    api_header = api_header.replace(
        "//! No GPUI dependency.",
        "//! - [`ACTIVITY_POLL`]: the rail's activity poll period, which the mock also ticks on.\n"
        "//!\n"
        "//! The mock backend itself lives in `keitora-ui-backend-mock`.\n"
        "//!\n"
        "//! No GPUI dependency.",
    )
    if api_header == header.replace(mock_bullet, ""):
        die(f"{lib_p}: the crate doc no longer ends with 'No GPUI dependency.'")

    body = lib[header_end:]
    off = header_end
    spans = [(it.start - off, it.end - off) for it in carried_decls + carried_uses + carried_blocks]
    body = remove_spans(body, spans)
    body = body.replace("pub use backend::{", "pub use backend::{ACTIVITY_POLL, ", 1)
    new_api_lib = api_header + body

    # --- the mock crate's lib.rs (private api imports are filled in after the moves)
    mock_header = (
        "//! The GPUI rail's mock backend, for the demo world, screenshots, perf runs and tests.\n"
        "//!\n"
        + re.sub(r"^//! - ", "//! ", mock_bullet, count=1).replace("//!   ", "//! ")
        + "//!\n"
        "//! It implements the seam in `keitora-ui-backend`, and runs that crate's contract\n"
        "//! suites in its own tests.\n"
        "//!\n"
        "//! No GPUI dependency.\n"
    )
    decls = [it.full(lib) for it in carried_decls]
    decls.append(f"mod {FROM_WORLD_MODULE};")
    decls.sort(key=lambda d: re.search(r"mod\s+(\w+)", d).group(1))
    uses = []
    for it in carried_uses:
        t = it.full(lib)
        if "ACTIVITY_POLL" in t:
            t = re.sub(r"\s*ACTIVITY_POLL,", "", t, count=1)
            t = re.sub(r",\s*ACTIVITY_POLL\b", "", t, count=1)
        uses.append(t)
    blocks = [it.full(lib) for it in carried_blocks]

    # --- world.rs: World::scenario -> Scenario::from_world in the mock
    world_p = f"{SEAM}/src/world.rs"
    world = read(world_p)
    from_world_src, world = extract_from_world(world_p, world, lib)

    # --- ACTIVITY_POLL
    mock_p = f"{SEAM}/src/mock.rs"
    mock = read(mock_p)
    am = re.search(r"(?m)^((?:///[^\n]*\n)*)pub const ACTIVITY_POLL\s*:\s*([^=]+?)\s*=\s*([^;]+);\n",
                   mock)
    if not am:
        die(f"{mock_p}: `pub const ACTIVITY_POLL` not found")
    backend_p = f"{SEAM}/src/backend.rs"
    backend = read(backend_p)
    if "ACTIVITY_POLL" in backend:
        die(f"{backend_p} already has ACTIVITY_POLL")
    const = am.group(0)
    if not re.search(r"(?m)^use std::time::Duration;", backend):
        const = re.sub(r"\bDuration\b", "std::time::Duration", const)
    uses_end = list(re.finditer(r"(?ms)^use [^;]*;\n", backend))
    if not uses_end:
        die(f"{backend_p}: no use statements to anchor ACTIVITY_POLL after")
    at = uses_end[-1].end()
    backend = backend[:at] + "\n" + const + backend[at:]
    mock = mock[: am.start()] + mock[am.end() :]
    mock_src = Src(mock)
    tr = test_ranges(mock_src)
    code = mock_src.code_only()
    nontest = any(not any(a <= x.start() < b for a, b in tr)
                  for x in re.finditer(r"\bACTIVITY_POLL\b", code))
    in_tests = any("ACTIVITY_POLL" in read(f) for f in path_attr_files(mock, f"{SEAM}/src")) or bool(
        re.search(r"\bACTIVITY_POLL\b", code)
    )
    if nontest or in_tests:
        anchor = list(re.finditer(r"(?ms)^use crate::[^;]*;\n", mock))
        if not anchor:
            die(f"{mock_p}: no `use crate::…` statement to anchor the ACTIVITY_POLL import after")
        line = "use crate::backend::ACTIVITY_POLL;\n"
        if not nontest:
            line = "#[cfg(test)]\n" + line
        a = anchor[-1].end()
        mock = mock[:a] + line + mock[a:]
    mock = prune_use_names(mock, {"Duration"})

    # saved(): only the mock's own settings contract run calls it
    mock, n = re.subn(r'#\[cfg\(any\(test, feature = "contract"\)\)\](\s*pub fn saved\()',
                      r"#[cfg(test)]\1", mock)
    if n != 1:
        die(f"{mock_p}: the contract-gated `saved()` anchor was not found")

    # --- moves
    for f in mock_files:
        git_mv(f, f.replace(f"{SEAM}/", f"{MOCK}/", 1))
    if fixtures:
        git_mv(f"{SEAM}/fixtures", f"{MOCK}/fixtures")
    mock_p2 = mock_p.replace(SEAM, MOCK, 1)

    for f in mock_files:
        nf = f.replace(f"{SEAM}/", f"{MOCK}/", 1)
        if re.search(r'feature\s*=\s*"contract"', read(nf) if nf != mock_p2 else mock):
            die(f"{nf}: still gated on feature \"contract\", which the mock crate does not have")

    write(mock_p2, mock)
    write(backend_p, backend)
    write(world_p, world)
    write(lib_p, new_api_lib)
    write(f"{MOCK}/src/{FROM_WORLD_MODULE}.rs", from_world_src)

    # private api module imports: every `crate::<api module>` the mock side names
    mock_side = {p: read(p) for p in tracked(MOCK) if p.endswith(".rs")}
    mock_side[f"{MOCK}/src/{FROM_WORLD_MODULE}.rs"] = from_world_src
    test_files = set()
    for p, t in mock_side.items():
        test_files.update(path_attr_files(t, f"{MOCK}/src"))
    need: dict[str, bool] = {}  # module -> test only
    gated = {m for m in API_MODULES if re.search(
        r'#\[cfg\(any\(test, feature = "contract"\)\)\]\s*pub mod %s\s*;' % m, lib)}
    for p, t in list(mock_side.items()) + [("lib.rs blocks", "\n".join(blocks))]:
        s = Src(t)
        tr = test_ranges(s)
        for seg, pos in crate_refs(t, "crate"):
            if seg not in API_MODULES:
                continue
            test = p in test_files or p == "lib.rs blocks" or any(a <= pos < b for a, b in tr)
            if not test and seg in gated:
                die(f"{p}: non-test code names the contract-gated module `{seg}`")
            need[seg] = need.get(seg, True) and test
    plain = sorted(m for m, t in need.items() if not t)
    test_only = sorted(m for m, t in need.items() if t)
    imports = []
    if plain:
        imports.append(f"use {SEAM_CRATE}::{{{', '.join(plain)}}};")
    if test_only:
        imports.append(f"#[cfg(test)]\nuse {SEAM_CRATE}::{{{', '.join(test_only)}}};")
    mock_lib = (
        mock_header
        + "\n"
        + "\n".join(decls)
        + "\n\n// The seam's modules, privately, so the mock's `crate::backend::…` paths keep working.\n"
        + "\n".join(imports)
        + "\n\n"
        + "\n".join(uses)
        + "\n\n"
        + "\n\n".join(blocks)
        + "\n"
    )
    write(f"{MOCK}/src/lib.rs", mock_lib)

    # --- manifests
    seam_toml = read(f"{SEAM}/Cargo.toml")
    pkg = {k: re.search(rf'(?m)^{k} = (.*)$', seam_toml) for k in ("version", "edition", "license")}
    for k, v in pkg.items():
        if not v:
            die(f"{SEAM}/Cargo.toml has no package {k}")
    deps = re.search(r"(?ms)^\[dependencies\]\n(.*?)(?=^\[|\Z)", seam_toml)
    if not deps:
        die(f"{SEAM}/Cargo.toml has no [dependencies]")
    mock_toml = (
        "[package]\n"
        f'name = "{MOCK_PKG}"\n'
        f"version = {pkg['version'].group(1)}\n"
        f"edition = {pkg['edition'].group(1)}\n"
        f"license = {pkg['license'].group(1)}\n"
        f'description = "{DESCRIPTIONS["mock"]}"\n'
        "\n[dependencies]\n"
        + deps.group(1).rstrip("\n")
        + "\n"
        + 'keitora-ui-backend = { path = "../backend" }\n'
        "\n[dev-dependencies]\n"
        "# The seam's contract suites, which the mock runs in its own tests.\n"
        'keitora-ui-backend = { path = "../backend", features = ["contract"] }\n'
        "\n[lints]\nworkspace = true\n"
    )
    write(f"{MOCK}/Cargo.toml", mock_toml)
    seam_toml, n = re.subn(r'(?m)^description = ".*"$', f'description = "{DESCRIPTIONS["api"]}"',
                           seam_toml)
    if n != 1:
        die(f"{SEAM}/Cargo.toml: no description line")
    write(f"{SEAM}/Cargo.toml", seam_toml)

    root = read("Cargo.toml")
    if f'"{MOCK}"' not in root:
        root, n = re.subn(rf'(?m)^(\s*)"{SEAM}",\n', rf'\g<0>\1"{MOCK}",\n', root)
        if n != 1:
            die(f'Cargo.toml: workspace member "{SEAM}" not found')
        write("Cargo.toml", root)
    git("add", "-A", "--", MOCK, SEAM, "Cargo.toml")


def extract_from_world(world_p: str, world: str, lib: str) -> tuple[str, str]:
    """Cut World::scenario (and its tests) out of world.rs; return (new module, world.rs)."""
    src = Src(world)
    m = re.search(r"pub fn scenario\(&self\)\s*->\s*Scenario\s*\{", world)
    if not m or not src.is_code(m.start()):
        die(f"{world_p}: `pub fn scenario(&self) -> Scenario` not found")
    body_open = m.end() - 1
    body_close = src.pairs[body_open]
    # its doc comments
    start = world.rfind("\n", 0, m.start()) + 1
    while True:
        prev = world.rfind("\n", 0, start - 1) + 1
        if start > 0 and world[prev:start].strip().startswith("///"):
            start = prev
        else:
            break
    docs = world[start : world.rfind("\n", 0, m.start()) + 1]
    body = world[body_open + 1 : body_close]
    fn_span = (start, body_close + 1)

    # the tests: every one must be about scenario(), or the split is not mechanical
    tm = re.search(r"#\[cfg\(test\)\]\s*mod tests\s*\{", world)
    tests_text, tests_span = "", None
    if tm:
        close = src.pairs[tm.end() - 1]
        tests_text = world[tm.start() : close + 1]
        tests_span = (tm.start(), close + 1)
        chunks = re.split(r"#\[test\]", tests_text)[1:]
        stray = [re.search(r"fn\s+(\w+)", c).group(1) for c in chunks if ".scenario()" not in c]
        if stray:
            die(f"{world_p}: tests not about scenario() share its test module: {stray}; "
                f"split them by hand")
        if ".scenario()" not in tests_text:
            tests_text, tests_span = "", None

    # private items the body needs move along, if nothing else in world.rs uses them
    rest_src = world[: fn_span[0]] + world[fn_span[1] :]
    if tests_span:
        a, b = tests_span
        rest_src = rest_src.replace(world[a:b], "")
    priv = {}
    for pm in re.finditer(r"(?m)^((?:///[^\n]*\n)*)(?:const|static|fn)\s+(\w+)[^\n]*", world):
        priv[pm.group(2)] = pm
    body_code = Src("{" + body + "}").code_only()
    moved_items, spans = [], [fn_span]
    for name, pm in priv.items():
        # a private fn counts only where it is called: a local binding may share its name
        is_fn = re.match(r"(?:///[^\n]*\n)*fn\b", pm.group(0)) is not None
        use = rf"\b{name}\s*\(" if is_fn else rf"\b{name}\b"
        if re.search(use, body_code):
            item_end = world.find(";\n", pm.start())
            if item_end < 0 or "{" in world[pm.start() : item_end]:
                die(f"{world_p}: scenario() uses the private fn/item `{name}`; move it by hand")
            rest_code = Src(rest_src).code_only()
            uses = [x for x in re.finditer(rf"\b{name}\b", rest_code)]
            if len(uses) > 1:
                die(f"{world_p}: `{name}` is used by scenario() and by the rest of world.rs")
            moved_items.append(world[pm.start() : item_end + 2])
            spans.append((pm.start(), item_end + 2))
    if tests_span:
        spans.append(tests_span)
        tcode = Src(tests_text).code_only()
        for name in priv:
            if re.search(rf"\b{name}\b", tcode) and not any(
                f" {name}" in mi for mi in moved_items
            ):
                die(f"{world_p}: scenario()'s tests use the private item `{name}`")
    new_world = remove_spans(world, spans)
    new_world = prune_use_names(new_world)
    leftover = Src(new_world).code_only()
    if re.search(r"\bcrate::(?:%s)\b" % "|".join(MOCK_MODULES), leftover):
        die(f"{world_p}: still names a mock module after the split")
    new_world = re.sub(r"\n\n(\s*\}\n)", r"\n\1", new_world)  # no blank line before an impl's `}`

    # rewrite the body: self -> world, Self -> World
    bsrc = Src(body)
    out, i = [], 0
    for mm in re.finditer(r"\b(self|Self)\b", body):
        if not bsrc.is_code(mm.start()):
            continue
        out.append(body[i : mm.start()])
        out.append("world" if mm.group(1) == "self" else "World")
        i = mm.end()
    out.append(body[i:])
    body = "".join(out)

    # import pool: world.rs's own imports, plus the seam's root re-exports of world items
    pool: dict[str, str] = {}
    wsrc = Src(world)
    _, witems = top_items(wsrc)
    for it in witems:
        um = re.match(r"use\s+(.*);\s*$", it.text, re.S)
        if um:
            for name, path in use_leaves(um.group(1), world_p):
                if path.startswith("crate::"):
                    seg = path.split("::")[1]
                    if seg in API_MODULES:
                        path = SEAM_CRATE + path[len("crate") :]
                pool[name] = path
    api_lib = Src(lib)
    _, litems = top_items(api_lib)
    for it in litems:
        if um := re.match(r"pub\s+use\s+world::(.*);\s*$", it.text, re.S):
            for name, _ in use_leaves("world::" + um.group(1), "lib.rs"):
                pool[name] = f"{SEAM_CRATE}::{name}"
    pool.setdefault("World", f"{SEAM_CRATE}::World")
    pool["Scenario"] = "crate::scenario::Scenario"

    def imports_for(code: str, have: set[str]) -> list[str]:
        names = sorted(n for n in pool if n not in have and re.search(rf"\b{re.escape(n)}\b", code))
        groups: dict[str, list[str]] = {}
        for n in names:
            path = pool[n]
            prefix, leaf = path.rsplit("::", 1)
            groups.setdefault(prefix, []).append(leaf if leaf == n else f"{leaf} as {n}")
        lines = []
        for prefix in sorted(groups):
            ls = sorted(groups[prefix])
            lines.append(f"use {prefix}::{ls[0]};" if len(ls) == 1 else
                         f"use {prefix}::{{{', '.join(ls)}}};")
        return lines

    impl_code = Src("{" + body + "}").code_only() + " World Scenario " + " ".join(
        Src(mi).code_only() for mi in moved_items)
    top = imports_for(impl_code, set())
    have = {l for line in top for l in re.findall(r"\b(\w+)\b", line)}
    doc_lines = docs.replace("    ///", "    ///")
    module = (
        "//! A registry [`World`] as a mock scenario, for the contract runs and the tests that\n"
        "//! load the shared world.\n\n"
        + "\n".join(top)
        + "\n\n"
        + "".join(moved_items)
        + ("\n" if moved_items else "")
        + "impl Scenario {\n"
        + doc_lines
        + "    pub fn from_world(world: &World) -> Scenario {"
        + body
        + "}\n}\n"
    )
    if tests_text:
        tests_text = rewrite_scenario_calls(world_p + " (tests)", tests_text, "Scenario")
        tcode = Src(tests_text).code_only()
        extra = imports_for(tcode, have | {"Scenario"})
        if extra:
            tests_text = tests_text.replace(
                "use super::*;", "use super::*;\n" + "\n".join("    " + e for e in extra), 1
            )
            if "use super::*;" not in tests_text:
                die(f"{world_p}: the scenario tests do not start with `use super::*;`")
        module += "\n" + tests_text + "\n"
    return module, new_world


def phase1_rewrite(state: int) -> None:
    """Phase 1's text rewrites, on a tree that already has the mock crate (state 1)."""
    api_dir = SEAM
    api_lib = read(f"{api_dir}/src/lib.rs")
    mock_lib = read(f"{MOCK}/src/lib.rs")
    api = lib_exports(api_lib, f"{api_dir}/src")
    mock = lib_exports(mock_lib, f"{MOCK}/src")
    live = lib_exports(read(f"{REAL}/src/lib.rs"), f"{REAL}/src")
    check_disjoint(api, mock, live)
    mock_local = set(mock) | set(declared_modules(mock_lib)) | set(private_imports(mock_lib, SEAM_CRATE))

    def outside(seg):
        if seg in mock:
            return MOCK_CRATE
        if seg in api:
            return SEAM_CRATE
        return None

    def inside_mock_ext(seg):
        if seg in mock:
            return "crate"
        if seg in api:
            return SEAM_CRATE
        return None

    def inside_mock_crate(seg):
        if seg in mock_local:
            return "crate"
        if seg in api:
            return SEAM_CRATE
        return None

    for p in rs_files():
        side = crate_of(p, state)
        old = read(p)
        text = old
        if side == "api":
            for seg, pos in crate_refs(text, "crate"):
                if seg in MOCK_MODULES:
                    die(f"{p}:{line_of(text, pos)}: the seam names the mock module `{seg}`")
            continue
        if side == "mock":
            text = rewrite_crate_paths(p, text, SEAM_CRATE, inside_mock_ext)
            text = rewrite_crate_paths(p, text, "crate", inside_mock_crate)
            if re.search(r"\.\s*scenario\(\)", text):
                text = rewrite_scenario_calls(p, text, "crate::Scenario")
        else:
            if SEAM_CRATE + "::" in text:
                text = rewrite_crate_paths(p, text, SEAM_CRATE, outside)
            if re.search(r"\.\s*scenario\(\)", text) and re.search(r"\bWorld\b", text):
                text = rewrite_scenario_calls(p, text, f"{MOCK_CRATE}::Scenario")
            if side == "live" and MOCK_CRATE in Src(text).code_only():
                die(f"{p}: the live crate would depend on the mock")
        if text != old:
            write(p, text)

    # fixture paths
    for p in grep_files("backend/fixtures"):
        if p.startswith(MOCK + "/"):
            continue
        old = read(p)
        new = re.sub(r"(?<![\w-])backend/fixtures", "backend-mock/fixtures", old)
        if new != old:
            write(p, new)

    # every crate that now names the mock depends on it
    for toml in [p for p in tracked() if p.endswith("Cargo.toml") and not p.startswith(
            ("plans/", "gpui/vendor/", "spikes/"))]:
        d = os.path.dirname(toml)
        if d in ("", MOCK) or not d:
            continue
        refs = [p for p in rs_files() if p.startswith(d + "/") and MOCK_CRATE in read(p)]
        if not refs:
            continue
        t = read(toml)
        if re.search(rf"(?m)^{MOCK_PKG}\s*=", t):
            continue
        if d == REAL or d == API:
            die(f"{toml}: its sources name the mock, which it must never depend on")
        dep_line = re.search(r'(?m)^keitora-ui-backend = \{ path = "\.\./backend" \}\n', t)
        dev_only = all("/tests/" in p or "/benches/" in p for p in refs)
        if not dep_line:
            die(f"{toml}: no `keitora-ui-backend = {{ path = \"../backend\" }}` line to add the "
                f"mock dependency after")
        sec = t.rfind("\n[", 0, dep_line.start())
        section = t[sec + 1 : t.index("]", sec + 1) + 1] if sec >= 0 else ""
        want = "[dev-dependencies]" if dev_only else "[dependencies]"
        if section != want:
            die(f"{toml}: the seam dependency sits in {section}, the mock needs {want}")
        line = f'{MOCK_PKG} = {{ path = "../backend-mock" }}\n'
        t = t[: dep_line.end()] + line + t[dep_line.end() :]
        write(toml, t)


def check_disjoint(api: dict, mock: dict, live: dict) -> None:
    sets = {"api": set(api), "mock": set(mock), "live": set(live)}
    bad = []
    for a in sets:
        for b in sets:
            if a < b and sets[a] & sets[b]:
                bad.append(f"{a} & {b}: {sorted(sets[a] & sets[b])}")
    if bad:
        die("the crate symbol sets overlap, so a stale path could bind silently:\n  "
            + "\n  ".join(bad))
    print(f"-- symbol table: api {len(api)}, mock {len(mock)}, live {len(live)} names, disjoint")
    print(f"   mock: {', '.join(sorted(mock))}")


# --- phases 2 and 3: plain renames -------------------------------------------------------


def regex_rewrite(rules: list[tuple[str, str]], probes: list[str]) -> None:
    files = sorted({p for probe in probes for p in grep_files(probe)})
    for p in files:
        old = read(p)
        new = old
        for pat, rep in rules:
            new = re.sub(pat, rep, new)
        if new != old:
            write(p, new)


def set_description(toml: str, text: str) -> None:
    t = read(toml)
    t2, n = re.subn(r'(?m)^description = ".*"$', f'description = "{text}"', t)
    if n != 1:
        die(f"{toml}: no description line")
    if t2 != t:
        write(toml, t2)


def phase2_rewrite() -> None:
    regex_rewrite(
        [
            (r"\bkeitora_ui_backend\b(?!_)", "keitora_ui_backend_api"),
            (r"\bkeitora-ui-backend\b(?![-\w])", "keitora-ui-backend-api"),
            (r"(?<![\w-])gpui/backend(?![\w-])", "gpui/backend-api"),
            (r"(?<![\w-])\.\./backend(?![\w-])", "../backend-api"),
        ],
        ["keitora_ui_backend", "keitora-ui-backend", "gpui/backend", "../backend"],
    )


def phase3_rewrite() -> None:
    regex_rewrite(
        [
            (r"\bkeitora_ui_backend_real\b", "keitora_ui_backend"),
            (r"\bkeitora-ui-backend-real\b(?![-\w])", "keitora-ui-backend"),
            (r"(?<![\w-])backend-real(?![\w-])", "backend"),
        ],
        ["keitora_ui_backend_real", "keitora-ui-backend-real", "backend-real"],
    )


# --- driver ------------------------------------------------------------------------------


def rustfmt_changed() -> None:
    files = sorted(p for p in S.edited if p.endswith(".rs") and (ROOT / p).exists())
    if not files:
        return
    print(f"-- rustfmt {len(files)} files")
    r = subprocess.run(["rustfmt", "--edition", "2021", *files], cwd=ROOT)
    if r.returncode != 0:
        die("rustfmt failed")


def checks() -> None:
    if ARGS.no_cargo:
        return
    if ARGS.no_check:
        cargo("metadata", "--offline", "--format-version", "1", "-q")  # refreshes Cargo.lock
        return
    cargo("check", "--workspace", "--all-targets")
    cargo("check", "-p", "keitora-gpui", "--features", "main-identity")
    cargo("check", "-p", "keitora-gpui", "--features", "perf,screenshot")


def commit(phase: int) -> None:
    git("add", "-A")
    subject, body = COMMITS[phase]
    msg = subject + "\n\n" + body + "\n"
    if ARGS.trailer:
        msg += "\n" + "\n".join(ARGS.trailer) + "\n"
    quiet_minute("git commit (the hook runs clippy)")
    r = subprocess.run(["git", "commit", "-q", "-F", "-"], cwd=ROOT, input=msg, text=True,
                       env=cargo_env())
    if r.returncode != 0:
        die(f"phase {phase} commit failed (the pre-commit hook output is above)")
    sha = git("rev-parse", "--short", "HEAD").strip()
    print(f"-- phase {phase} committed: {sha} {subject}")


def leftovers() -> None:
    out = git("grep", "-nE", "backend-real|keitora_ui_backend_real|keitora-ui-backend-real",
              "--", ".", ":!plans", check=False)
    out2 = git("grep", "-n", "gpui/backend/fixtures", "--", ".", ":!plans", check=False)
    if out.strip() or out2.strip():
        die("leftovers after phase 3:\n" + out + out2)
    print("-- no leftovers of the old names outside plans/")


def run_phase(phase: int) -> None:
    global S
    S = Summary()
    state = tree_state()
    if ARGS.rewrite_only:
        if state != phase:
            die(f"--rewrite-only --phase {phase} needs the phase-{phase} layout; the tree is at "
                f"phase {state}. Rebase onto the phase-{phase} commit first.")
    else:
        if state >= phase:
            print(f"-- phase {phase}: already done (tree is at phase {state}); skipping")
            return
        if state != phase - 1:
            die(f"phase {phase} needs phase {phase - 1} first (tree is at phase {state})")
    print(f"== phase {phase}{' (rewrite only)' if ARGS.rewrite_only else ''}")
    if phase == 1:
        if not ARGS.rewrite_only:
            phase1_split()
        phase1_rewrite(1)
    elif phase == 2:
        if not ARGS.rewrite_only:
            git_mv(SEAM, API)
        phase2_rewrite()
    elif phase == 3:
        if not ARGS.rewrite_only:
            git_mv(REAL, LIVE)
        phase3_rewrite()
        set_description(f"{LIVE}/Cargo.toml", DESCRIPTIONS["live"])
        set_description("gpui/app/Cargo.toml", DESCRIPTIONS["app"])
    rustfmt_changed()
    S.report(phase)
    if phase == 3:
        leftovers()
    checks()
    if ARGS.commit:
        commit(phase)


def main() -> int:
    global ARGS, ROOT
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--phase", choices=["1", "2", "3", "all"], default="all")
    ap.add_argument("--rewrite-only", action="store_true",
                    help="only this phase's text rewrites (a lane rebased onto its commit)")
    ap.add_argument("--no-check", action="store_true",
                    help="skip the cargo checks (still refreshes Cargo.lock offline)")
    ap.add_argument("--no-cargo", action="store_true",
                    help="no cargo calls at all (text only; Cargo.lock is left to the next build)")
    ap.add_argument("--commit", action="store_true", help="commit each phase")
    ap.add_argument("--trailer", action="append", default=[], help="commit trailer line")
    ap.add_argument("--allow-dirty", action="store_true")
    ap.add_argument("--no-gate", action="store_true", help="skip the quiet-minute gate")
    ap.add_argument("--jobs", type=int, default=2)
    ap.add_argument("--min-ram-gb", type=float, default=12.0)
    ap.add_argument("--tmp", help="TMP/TEMP/TMPDIR for cargo and commits")
    ARGS = ap.parse_args()

    top = subprocess.run(["git", "rev-parse", "--show-toplevel"], text=True,
                         capture_output=True).stdout.strip()
    if not top:
        print("rename.py: not in a git repo", file=sys.stderr)
        return 2
    ROOT = Path(top)
    try:
        if not ARGS.allow_dirty and git("status", "--porcelain").strip():
            die("the tree is not clean; commit your work first (never a bare stash)")
        if ARGS.rewrite_only and ARGS.phase == "all":
            die("--rewrite-only takes one phase at a time (rebase onto each phase's commit)")
        if ARGS.phase == "all" and not ARGS.commit:
            print("-- note: --phase all without --commit leaves all three phases uncommitted")
        print(f"-- HEAD {git('rev-parse', '--short', 'HEAD').strip()}, layout at phase "
              f"{tree_state()}")
        phases = [1, 2, 3] if ARGS.phase == "all" else [int(ARGS.phase)]
        for ph in phases:
            run_phase(ph)
    except Abort as e:
        print(f"\nrename.py: ABORT: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
