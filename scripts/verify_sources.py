#!/usr/bin/env python3
"""Compare every cited constant with the pinned upstream file. Needs network.

Usage: verify_sources.py [directory of already downloaded files]

A directory holds files named by path with '/' replaced by '_'.
"""

import pathlib
import re
import subprocess
import sys
import tempfile
import urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
REPOS = {"linux": "torvalds/linux", "xnu": "apple-oss-distributions/xnu"}
SIZES = {"__u8": 1, "__le16": 2, "__le32": 4}
cache = {}


def pinned_commit(repo):
    text = (ROOT / "docs/SOURCES.md").read_text()
    return re.search(rf"{re.escape(REPOS[repo])}` at `([0-9a-f]{{40}})`", text)[1]


def fetch(repo, path):
    if path not in cache:
        if len(sys.argv) > 1:
            cache[path] = (pathlib.Path(sys.argv[1]) / path.replace("/", "_")).read_text()
        else:
            url = f"https://raw.githubusercontent.com/{REPOS[repo]}/{pinned_commit(repo)}/{path}"
            with urllib.request.urlopen(url, timeout=60) as r:
                cache[path] = r.read().decode()
    return cache[path]


def define(text, name, depth=0):
    m = re.search(rf"^#define\s+{name}\s+(.+?)\s*(?:/\*.*)?$", text, re.M)
    if not m or depth > 5:
        raise LookupError(f"{name} is not defined")
    expr = re.sub(
        r"\b[A-Z][A-Z0-9_]+\b", lambda s: str(define(text, s[0], depth + 1)), m[1]
    )
    expr = re.sub(r"\b(0[xX][0-9a-fA-F]+|\d+)[uUlL]+\b", r"\1", expr)
    if not re.fullmatch(r"[0-9a-fA-FxX|()<>*\s]+", expr):
        raise LookupError(f"{name} has an unexpected value {m[1]!r}")
    return eval(expr, {"__builtins__": {}})


def field_offset(text, struct, field):
    """With no field, the size of the whole struct."""
    body = re.search(rf"^struct {struct} \{{(.*?)^\}}", text, re.M | re.S)[1]
    offset = 0
    for kind, name in re.findall(r"\b(__u8|__le16|__le32)\s+(\w+)\s*;", body):
        if name == field:
            return offset
        offset += SIZES[kind]
    if field is None:
        return offset
    raise LookupError(f"{struct} has no field {field}")


def table_entry(text, literal):
    if literal not in text:
        raise LookupError(f"{literal} is not in the match table")
    args = re.sub(r"/\*.*?\*/", "", literal[literal.index("(") + 1 : -1]).split(",")
    return tuple(int(a.strip(), 0) if not a.strip().startswith("0x0") else int(a, 16) for a in args[1:])


def quoted(text, literal):
    """The first numbers in a line of code that has no symbol to look up."""
    if literal not in text:
        raise LookupError(f"{literal!r} does not appear")
    nums = [int(n) for n in re.findall(r"\b\d+\b", literal)]
    return nums[0] if len(nums) == 1 else tuple(nums)


def sdk_value(header, symbol):
    """The compiler's own value for a macro in the installed macOS SDK."""
    source = f"""#include <stdio.h>
#include <sys/types.h>
#include <sys/socket.h>
#include <sys/ioctl.h>
#include <net/if.h>
#include <netinet/in_systm.h>
#include <netinet/in.h>
#include <netinet/ip.h>
#include <{header}>
int main(void) {{ printf("%llu", (unsigned long long)({symbol})); }}"""
    with tempfile.TemporaryDirectory() as d:
        c, exe = pathlib.Path(d, "v.c"), pathlib.Path(d, "v")
        c.write_text(source)
        subprocess.run(["clang", "-o", exe, c], check=True)
        return int(subprocess.run([exe], check=True, capture_output=True).stdout)


def expected(repo, path, symbol):
    if repo == "sdk":
        return sdk_value(path, symbol)
    text = fetch(repo, path)
    if symbol.startswith("products "):
        return table_entry(text, symbol.removeprefix("products "))
    if m := re.fullmatch(r"sizeof\((\w+)\)", symbol):
        return field_offset(text, m[1], None)
    if symbol.startswith("text "):
        return quoted(text, symbol.removeprefix("text "))
    if "." in symbol:
        return field_offset(text, *symbol.split("."))
    if m := re.search(rf"^\s*{symbol}\s*=\s*(\d+),", text, re.M):
        return int(m[1])
    return define(text, symbol)


def ours(value):
    nums = [int(n.replace("_", ""), 0) for n in re.findall(r"0x[0-9A-Fa-f_]+|\d+", value)]
    return nums[0] if len(nums) == 1 else tuple(nums)


failures = total = 0
pattern = re.compile(
    r"^// Source: (\S+) (\S+) (.+)\npub const (\w+): [^=]+ = (.+);$", re.M
)
for file in sorted(ROOT.glob("crates/*/src/consts.rs")):
    text = file.read_text()
    found = pattern.findall(text)
    if len(found) != len(re.findall(r"^pub const", text, re.M)):
        print(f"FAIL {file}: some constants have no readable source")
        failures += 1
    for repo, path, symbol, name, value in found:
        total += 1
        try:
            want = expected(repo, path, symbol)
        except (LookupError, TypeError) as e:
            want = e
        if want != ours(value):
            print(f"FAIL {file.parent.parent.name} {name}: have {value}, {symbol} gives {want}")
            failures += 1
print(f"{total} constants checked, {failures} failures")
sys.exit(bool(failures))
