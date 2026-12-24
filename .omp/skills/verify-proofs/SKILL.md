---
name: verify-proofs
description: "Check that koa's Lean proofs and differential tests still describe the code: the glob matcher (shell_core::sys::pattern) and the fusion fast paths (cat | first/last/skip, cat | grep, ls late materialization). Use before and after changing a file listed in coverage.tsv or anything under proofs/."
disable-model-invocation: true
---

# Verify the glob and fusion proofs

Lean proves each law for a model. The Rust is only compared with the model by differential tests. `scripts/check.sh` runs the Rust-only halves, never the Lean builds or `differential.py`, and fails while any covered file differs from `sync.tsv`. A change to covered code therefore needs the steps below before it can merge.

1. `bash .omp/skills/verify-proofs/run.sh drift` exits 1 and names the covered files whose content differs from `sync.tsv` (paths in `coverage.tsv`). Read `git diff` for them. A step now split in two, a new branch, a moved check or a new path to the guarded state means the model or harness changes. Formatting and comments do not.
2. `run.sh all` (about 45 s). Never weaken a property or a test to get green. Change a property only for a promise that changed on purpose, citing the doc comment, test or commit.
3. After editing a model or harness, `break.py list` and `break.py <id>` for that check must print CAUGHT.
4. `run.sh sync` rewrites `sync.tsv`; it refuses unless `run.sh all` and `break.py all` both passed on this exact content. Commit verification changes apart from product changes. A property the code breaks is a finding: never edit product code to pass a proof.

## Checks

- **glob-match**: `Pattern::matches` equals the match relation. A bug misroutes `case`, `[[ ]]`, `${v^^pat}` and globs. Proved for all inputs: the greedy matcher equals the relation `M` (`Basic.lean`). Only tested: the Rust code, and `Pattern::compile` and `parse_class` (unit tests). If Rust fails against `spec.rs`, evaluate by hand against `M` to learn which side is wrong. If only the Lean reference fails, replay the printed request through `globref`. A bug in a helper both Rust sides share (`accepts`, `Class::contains`) is real and only Lean sees it. A mismatch in the token encoding (`tokens_text`, `parseTok`) is a modelling error.
- **glob-scan**: `match_prefix`, `match_suffix` and `find` equal testing every char boundary with `matches`. A bug silently cuts the wrong text in `${v#pat}`, `${v%%pat}`, `${v/pat/x}`. Proved: the Lean NFA scans equal the boundary specs. Only tested: that Rust `scan` and `find` mirror those Lean functions, and `probe` (first 16 boundaries), which Lean does not model. Read a failure as for glob-match. A tag mismatch in `find` means the tag minimum or `retain_upto` differs from `findLoop`, `upd` or `prune` in `Find.lean`.
- **window**: `cat F.. | first/last/skip N` (and `head`, `tail`) gives the rows of a full `cat` then the window, line numbers and hashes included. A bug makes `patch` edit the wrong line. Proved for any files, count, hash and any cut function meeting `LastCut`, `FirstCut` or `SkipCut`. Only tested: that `last_lines_start`, `skip_lines` and `ReadBound::Lines` meet those conditions, hash values, lossy UTF-8. Rerun a `MISMATCH` script with `| cat` after `cat F..` and with `fusion-ref`: fused differs from unfused is a fused-path bug; fused equals unfused but not `fusion-ref` means Lean `lines` and Rust `text_lines` disagree.
- **grep**: `cat F.. | grep PAT [| window]` equals `cat`, `grep`, then the window. A bug drops or misnumbers hits. Proved for any line predicate, so any regex, and any files. Only tested, and only against koa's own unfused path, never Lean: the chunked scanner (chunk edges, the CR and invalid UTF-8 row path, BOM) and that the plan's flag parser agrees with `parse_grep_opts`. Fused wrong, unfused right: fused bug. Both wrong: a plain `grep` bug, report it apart.
- **late**: `ls | where/sort-by/first/last/skip` stats only the survivors yet equals the full `ls` then the chain. A bug changes entries, order or sizes. Proved: if every predicate and sort key reads only base columns (`Reads`), mapping rows to their full form commutes with the chain. Only tested: that `reads_only`/`sorts_only` over `BASE_COLUMNS` is what makes `Reads` hold, that Rust sorting is stable, and files changing between listing and stat. A chain that fused but reads a column outside `BASE_COLUMNS`, or an `ls` flag missing from `PLAIN_LISTING`, is a bug in the fusion rule.

## Not covered

- Extended patterns (`@(a|b)`, `!(x)`): `sys/pattern/extended.rs` matches them beside the proved matcher, which it does not change. `tests/unit/sys/extended_pattern.rs` compares it with the definition on every small input.
- Pathname expansion's directory walk and `**`; `globset` (`ls --filter`, `grep --include`).
- `Pattern::folded` (nocasematch, nocaseglob): Lean sees a folded pattern only as the character sets koa's own predicate accepts, so the predicate itself is checked by the table in `equiv.rs` against bash. Folding applies to literals and ranges, never to POSIX classes, as in bash.
- Bounded pipe reads for `cmd | first N` and `head` (`read_bounded`): `FirstCut` describes them, no differential runs them.
- `cat -r -L -`, non-regular files, `grep -q -l -r`, and the `ls` flags that stop fusion.
