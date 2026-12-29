"""Finds the single tests in what a test command printed."""
import re

_GOOD, _SKIPPED = ("ok", "pass", "passed", "✓", "√"), ("skip", "skipped", "ignored", "xfail", "todo")
_LINES = [
    # unittest -v:  test_a (test_x.Parse.test_a) ... ok        Rust:  test a::b ... FAILED
    re.compile(r"^(?:test )?(?P<name>\S+(?: \([\w.]+\))?) \.\.\. (?P<how>ok|FAILED|FAIL|ERROR|ignored|skipped)\b"),
    # pytest -v:  test_x.py::Parse::test_a PASSED
    re.compile(r"^(?P<name>\S+::\S.*?) (?P<how>PASSED|FAILED|ERROR|SKIPPED|XFAIL)\b"),
    # Go -v:  --- FAIL: TestA (0.00s)
    re.compile(r"^\s*--- (?P<how>PASS|FAIL|SKIP): (?P<name>\S+)"),
    # TAP:  not ok 3 - reads days
    re.compile(r"^\s*(?P<how>not ok|ok) \d+ (?:- )?(?P<name>.+)"),
    # Jest, Vitest, Mocha:  ✓ reads days (2 ms)
    re.compile(r"^\s*(?P<how>[✓√✕✗×]) (?P<name>.+?)(?: \(?\d+ ?ms\)?)?$"),
]
_HEAD = re.compile(r"^(?:=+ ?)?(?:FAIL|ERROR): (\S+)|^_{3,} (\S+) _{3,}$|^---- (\S+) stdout ----$")
_WHY = re.compile(r"^(?:E\s+)?((?:[\w.]*(?:Error|Exception|Exit|Interrupt)\b|assert).*)|^.*panicked at (.*)")


def read(text):
    """(passed, name, why) of each. `passed` is None for a skipped one."""
    found, why, head = {}, {}, None
    lines = text.splitlines()
    for n, line in enumerate(lines):
        start = _HEAD.match(line)
        if start:
            head = next(filter(None, start.groups())).split(".")[-1]
        reason = _WHY.match(line)
        if head and reason:
            said = reason[1] or (lines[n + 1] if n + 1 < len(lines) else reason[2])
            # Of a test file that cannot be loaded, the reason comes after this.
            if why.get(head, "ImportError: Failed to import").startswith("ImportError: Failed to import"):
                why[head] = said.replace("AssertionError: ", "")
        for pattern in _LINES:
            m = pattern.match(line)
            if m:
                how = m["how"].lower()
                name = re.sub(r"^(\S+) \(([\w.]+)\)$", lambda p: p[2] if p[2].endswith(p[1]) else f"{p[2]}.{p[1]}", m["name"])
                found[name] = None if how in _SKIPPED else how in _GOOD
                break
    return [(ok, name, "" if ok else why.get(re.split(r"\.|::", name)[-1], why.get(name, ""))) for name, ok in found.items()]
