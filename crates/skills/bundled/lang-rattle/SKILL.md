---
name: lang-rattle
description: Rattle (.rt), Anthropic's Rust-like verified language, and AnTT (.antt), its proof language - crate layout, contracts, the proof loop and what differs from Rust. Use when writing, reviewing, proving or debugging Rattle or AnTT code.
---

# Rattle and AnTT

Rattle is a research preview from December 2026, younger than most models' training. Do not write it from memory of Rust, Lean or Agda: look things up in a checkout of https://github.com/anthropics/rattle. If there is none, ask the user where it is.

## Read first
- `skills/rattle/SKILL.md` and `skills/antt/SKILL.md` in that checkout: the authors' own, longer instructions. Where they differ from this page, they win.
- `rattle/docs/GUIDE.md` for the language, `antt/docs/primer.md` for proofs. The other documents are long: search them by heading.
- `rattle/docs/THREAT_MODEL.md` for what a proof does and does not promise.

## Layout of a crate
- `src/`: code with its contracts (`.rt`; code without contracts may be `.rs`), root `lib.rt` or `main.rt`.
- `specs/`: the AnTT definitions that contracts use. `proofs/`: the proofs, loop invariants in `Invariants.antt`. `lemmas/`: proofs for other crates.
- `BUILD.bazel`: a `rattle_library` or `rattle_binary` rule. There is no Cargo and no package manager. Only x86-64 Linux is supported.

## Contracts
```rattle
#[total]
pub fn max(x: u8, y: u8) -> u8
    ensures { result ≡ specs.larger x y }
{
    if x < y { y } else { x }
}
```
- The text in the braces of `requires` and `ensures` is AnTT, not Rattle: application without parentheses, spaces around operators, `≡` for equality.
- `result` is the return value. For `x: &T` write `x.now`; for `x: &mut T`, `x.old` and `x.new`.
- `#[total]`: no panic and it ends. `#[never_panics]`: may run forever. `#[unconfined]`: may do IO.

## Not like Rust
- `+`, `-`, `*`, `/`, `<<`, `a[i]` and `as` each need a proof that nothing goes wrong. For wrapping, use `wrapping_add` and the like.
- Types must be consumed exactly once unless they implement `Drop`; `#[derive(Drop)]` gives Rust's behavior. Generic code that drops a `T` needs `T: Drop`.
- A panic ends the process; nothing unwinds.
- `#![dialect(Rust)]` (or a `.rs` file) panics on overflow and bad indices instead of asking for proofs: a good start before contracts.

## The loop
1. Write the spec, then the code with its contract, then give every loop an invariant and a measure.
2. `bazel run //PACKAGE:NAME.dev` after each edit; add `-- --only PREFIX` for some functions. It prints the open goals and the facts that may be used. Copy names from there, do not guess them.
3. For an open goal, first ask whether it is true. If not, strengthen an invariant or a callee's `ensures`; if so, add a lemma.
4. For AnTT outside a Rattle crate: `antt check --allow-holes FILE` while working, `antt check src` to finish, `antt info FILE:LINE:COL` for a goal or a type.

## Before finishing
- Only a passing `bazel build` is a verdict; `.dev` is not.
- Never get there by weakening a contract, adding to a `requires`, or using `proved = False`, `--unproved` or `axioms`, unless the user asked for it. If a goal stays open, say which one and why.
