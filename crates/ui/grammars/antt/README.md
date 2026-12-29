# Grammar for AnTT (`.antt`), the proof language of Rattle

From https://github.com/anthropics/rattle, `antt/editors/tree-sitter` at commit 3237c1496 (2026-12-17),
Copyright 2026 Anthropic PBC, Apache-2.0 (the text of `LICENSE-APACHE` in our root). `scanner.c` and
`highlights.scm` are unchanged. `parser.c` and `tree_sitter/` are what `tree-sitter generate`
(tree-sitter-cli 0.25 or later) writes there; upstream does not keep them in its tree.

To update: run `tree-sitter generate && tree-sitter test` in that folder and copy the same files.
