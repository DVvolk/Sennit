#!/usr/bin/env python3
"""Prints a key for the compiled libraries: it changes when a library, the compiler or the build
settings change, but not when only our own code or version does. See .github/actions/libraries."""
import hashlib
import pathlib
import re


def libraries(lock: str) -> list[str]:
    """The packages of Cargo.lock that come from elsewhere; ours have no `source`."""
    packages = lock.split("[[package]]")[1:]
    return sorted(p.strip() for p in packages if re.search(r"^source = ", p, re.M))


def settings(manifest: str) -> str:
    """Cargo.toml without the version of the app."""
    return re.sub(r'^version = ".*"$', "", manifest, count=1, flags=re.M)


def key(root: pathlib.Path) -> str:
    text = lambda p: (root / p).read_text(encoding="utf-8")
    parts = libraries(text("Cargo.lock"))
    parts += [settings(text("Cargo.toml")), text("rust-toolchain.toml"), text(".cargo/config.toml")]
    # Which features of a library are built is decided here.
    crates = sorted(root.glob("crates/*/Cargo.toml"))
    parts += [c.read_text(encoding="utf-8") for c in crates]
    return hashlib.sha256("\0".join(parts).encode()).hexdigest()[:16]


if __name__ == "__main__":
    print(key(pathlib.Path(__file__).resolve().parent.parent))
