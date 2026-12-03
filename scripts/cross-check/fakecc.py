"""A check-only stand-in for a C compiler and archiver, for `scripts/cross-check.ps1`.

`cargo check` for macOS or Linux from Windows type-checks every Rust crate but still runs the
build scripts of C dependencies (ring, libsqlite3-sys), which need a C toolchain and SDK for the
target. Nothing they build is ever linked by a check, so this stands in for both tools:

- as the compiler, it answers cc-rs's family probe as clang (stdout markers; refuses `-?`, the
  cl-style probe) and writes an empty object for `-o`;
- as the archiver (`ar cq <lib> <objs>`, `ar s <lib>`), it writes an empty archive.

Never use it for a build that links.
"""
import sys

AR_OPS = {"cq", "crs", "rcs", "cr", "rc", "s", "q", "r"}


def main(args: list[str]) -> int:
    if args and args[0] in AR_OPS:
        if len(args) > 1:
            open(args[1], "ab").close()
        return 0
    if args == ["-?"]:
        return 1
    if "-E" in args:
        print('"clang"')
        print('"gcc"')
    for i, a in enumerate(args):
        if a == "-o" and i + 1 < len(args):
            open(args[i + 1], "wb").close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
