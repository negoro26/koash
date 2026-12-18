---
name: verify-proofs
description: "Check that koa's Lean proofs and differential tests still describe the code they guard: the glob matcher (shell_kernel::pattern, behind case, [[ ]], pathname expansion and ${v#pat} ${v%pat} ${v/pat/x}) and the fusion fast paths (cat | first/last/skip windows, cat | grep, ls late materialization). Use before and after changing crates/shell-kernel/src/pattern*, crates/shell-builtins/src/fuse/, cat.rs, slice.rs, grep.rs, ls.rs, where_.rs, sort_by.rs, first/last/skip/head/tail, ReadBound, or anything under proofs/."
disable-model-invocation: true
---

# Verify the glob and fusion proofs

`proofs/glob` and `proofs/fusion` are Lean 4 projects. Lean proves each law for every input of a model. The Rust code is not proved. It is compared with the model by differential tests, up to a count. `scripts/check.sh` and CI run only the Rust halves of the differentials (`equiv.rs` without the Lean reference, and the cli `fusion::` tests against koa's own unfused path). Nothing builds the Lean proofs, runs `differential.py` or compares with a Lean reference, so a change can leave a proof describing code that no longer exists while everything stays green. This skill is the only trigger.

## Procedure

1. `bash .omp/skills/verify-proofs/run.sh drift` lists the covered files, new files and other users of the covered symbols changed since each check's sync commit (table at the end). Read each diff. A step that was one action and is now two, a new branch, a moved check or a new path to the guarded state means the model or harness must change. Formatting, comments and the check's own non-covered paths do not.
2. `bash .omp/skills/verify-proofs/run.sh all` (about 45 s once built; `glob`, `window`, `grep` or `late` for one). Exit 0 means every Lean build is clean (no `sorry`, only `propext`, `Classical.choice`, `Quot.sound`, and every `#print axioms` report present) and every differential passed. It scrubs `KOA_*` from the environment: with `KOA_SOCK` set, `koa -c` runs on that server and tests the wrong binary. Run any command by hand with `env -u KOA_SOCK`.
3. Failure: see "Bug or modelling error" under the check. Do not weaken a property or a test to get green. Fix the model only for a promise that changed on purpose, and cite the evidence (doc comment, test, commit message).
4. After updating a model or harness, show each updated check can still fail: `python3 .omp/skills/verify-proofs/break.py list`, then `break.py <id>` for the breaks of that check. Each applies a scratch edit to the real code, runs the check, restores the file, and prints CAUGHT or MISSED. `break.py all` runs every break (about 2 min). A break whose text no longer appears means the code moved: rewrite it from the new code.
5. Move a row's sync commit forward only for a check you reran green at that commit. Commit verification changes separately from product changes. Never edit product code to make a proof pass; a property the current code breaks is a finding.

Needs `~/.elan/bin` (toolchains pinned by `proofs/*/lean-toolchain`), cargo with `rust-toolchain.toml`, python3.

## glob-match

- Property: `Pattern::matches(s)` is true exactly when the tokens (`*` any run, `?` one char, `[..]` one char of a class, literals) match all of `s`.
- Harm: `case`, `[[ x == pat ]]`, `${v^^pat}` and pathname expansion take the wrong branch, change the wrong letters or list the wrong files.
- Rust: `crates/shell-kernel/src/pattern.rs` `Pattern::matches`, `accepts`, `Class::contains`. The spec is `pattern/spec.rs` `spec_relation` (test only).
- Lean: `proofs/glob/Glob/Basic.lean` (`Tok`, the relation `M`), `Greedy.lean` (`g0`, `g1`), `Theorems.lean` `greedy_correct`.
- Proved for all token lists and strings: the greedy star-backtracking matcher equals `M`. Not proved: the Rust code, and `Pattern::compile` and `parse_class` (pattern text to tokens), which only unit tests cover.
- Tested: `pattern/equiv.rs` `fast_equals_spec_on_random_pairs` (100,000 random pairs, `KOA_PAIRS` for more) compares Rust with the Rust spec. `lean_reference_agrees_when_available` sends 200,000 pairs (`KOA_LEAN_PAIRS`) to `proofs/glob/.lake/build/bin/globref`, built from the Lean functions. Patterns have up to 3 segments of up to 4 pieces from 21; subjects are under 8 chars (1 pair in 128: under 24) over 13 distinct chars including `é` and `日`. The seed is fixed: a rerun repeats the same pairs, only a larger count adds new ones.
- Run: `run.sh glob`. Without `KOA_LEAN_REF` (an absolute path) the Lean test returns early and passes. `run.sh` sets it.
- Bug or modelling error: the failure message names the op, segments and subject. Evaluate the pattern by hand against `M`. If `fast_equals_spec_on_random_pairs` fails, the fast path or `spec.rs` is wrong, and hand evaluation says which. If only the Lean test fails, copy the printed request line (`op<TAB>tokens<TAB>subject<TAB>arg`) into `globref` and compare. `accepts` and `Class::contains` serve both Rust sides, so a bug there is real and only Lean sees it. A mismatch on the token encoding (`tokens_text` in `equiv.rs`, `parseTok` in `Main.lean`) is a modelling error.
- Shown failing (`break.py`): `match-tail` (both tests fail), `lit-case-fold` (only the Lean test fails), `lean-parse-negation` (proofs build, Rust vs Lean fails).
- Sync: see the table.

## glob-scan

- Property: `match_prefix`, `match_suffix` and `find` return what testing every char boundary with `matches` would: shortest or longest prefix, shortest or longest suffix, leftmost-longest match from an offset (rounded up to a char boundary). The 16-boundary `probe` and the position-set NFA do not change the answer.
- Harm: `${v#pat}`, `${v%%pat}`, `${v/pat/x}`, `${v//pat/x}` trim or replace the wrong text without an error.
- Rust: `pattern.rs` `probe`, `Frontier`, `Walk::{token, close, step}`, `Pattern::{scan, nfa_prefix, nfa_suffix, match_prefix, match_suffix, find}`; spec `pattern/spec.rs` `cut`, `spec_prefix`, `spec_suffix`, `spec_find`. Users: `crates/shell-builtins/src/expand.rs` `replace` and the `#` `%` operators.
- Lean: `Nfa.lean` (`clo`, `stepI`, `stepS`), `Scan.lean` (`firstAcc`, `longAcc`, `specPrefix`, `fastPrefix`), `Rev.lean` and `Suffix.lean` (`fastSuffix` runs the prefix scan on reversed tokens and subject), `Tags.lean`, `Find.lean`, `FindProof.lean` (`fastFind`, `specFind`), `Theorems.lean` `prefix_correct`, `suffix_correct`, `find_correct`.
- Proved for all tokens and strings: the Lean NFA scans equal the boundary-testing specs. Not proved: that the Rust `scan` and `find` implement those Lean functions (they mirror them line by line; the differential is the only link), and `probe`, which Lean does not model. Subjects of 16 or more chars, where `probe` gives up and the NFA runs, are about 1 pair in 400 of the random pairs.
- Tested: the same two tests as glob-match (`match_prefix`, `match_suffix`, `nfa_*` and `find` against spec; `ps pl ss sl f` against `globref`).
- Run: `run.sh glob`.
- Bug or modelling error: as for glob-match. A `find` mismatch in a tag (`left "0 7" right "4 7"`) means the tag minimum or `retain_upto` bound differs from `findLoop`/`upd`/`prune` in `Find.lean`; compare them line by line. A `lake build` failure after editing `Find.lean`, `Nfa.lean` or `Tags.lean` means the proof no longer holds for the new definition.
- Shown failing: `tag-last-wins`, `probe-order` (both Rust tests), `lean-find-tie` (the proof stops building in `FindProof.lean`).

## window

- Property: `cat F1..Fk | first N` (also `last`, `skip`, `head -n N`, `tail -n N`, `tail -n +N`) gives the rows of a full `cat` followed by the window: same file, line number, hash and text, including CRLF, a missing final newline, empty files and counts larger than the input.
- Harm: the agent reads the wrong or missing lines, or wrong line numbers, so `patch` anchors an edit on the wrong line.
- Rust: `crates/shell-builtins/src/fuse/mod.rs` `apply`, `window_of`, `absorb`, `is_plain_cat`; `builtins/cat.rs` `read`, `windowed`, `skipped_whole`, `file_rows`; `builtins/slice.rs` `select`, `select_lines`; `builtins/common.rs` `last_lines_start`, `skip_lines`, `count_newlines`, `text_lines`, `Opened`; `builtin.rs` `ReadBound::read`; `first.rs`, `last.rs`, `skip.rs`, `head.rs`. `pipeline.rs` calls `fuse::apply`.
- Lean: `proofs/fusion/Fusion/Basic.lean` (`rowsFrom`, `first`, `last`, `skip`), `Bytes.lean` (`lines`, `splitNL`, `NlTerminated`), `Files.lean` (`catRows`, `fusedFirst`, `fusedLast`, `fusedSkip` and their `_eq_` theorems), `Main.lean` (`LastCut`, `FirstCut`, `SkipCut`, `fuse*Bytes_eq`, `cat_*_fusion`, `*_hashes_at_most`), `Audit.lean`, `Ref.lean` (the `fusion-ref` executable).
- Proved for any list of files, any count, any hash function and any cut function meeting `LastCut`/`FirstCut`/`SkipCut`: the fused window equals `cat` then the window, and it hashes at most N rows. Not proved: that `last_lines_start`, `skip_lines` and `ReadBound::Lines` meet those cut conditions, hash values, UTF-8 lossy text.
- Tested: `proofs/fusion/differential.py KOA [CASES [SEED]]` compares `koa -c 'cat f.. | verb N | select file line text | to tsv'` with `fusion-ref` (`lake build fusion-ref`): 300 cases per seed, 1 to 4 files, each empty, short, medium, 2,000 to 6,000 lines, or 1 to 4 lines of up to 150 KB, LF or CRLF, N from 0 to 9,000; ASCII only; `run.sh` runs seeds 1 and 2. `fusion::fused_windows_*` in `crates/shell-cli/tests/cli/fusion.rs` compare 22 file sets (missing files, directories, invalid UTF-8) x 7 counts x 6 verbs with the unfused twin (`| cat` between the stages), as text and as JSON.
- Run: `run.sh window`.
- Bug or modelling error: `MISMATCH case N: <script>` prints the script. Recreate its files, run it, run the same script with `| cat` after `cat F..`, and run `fusion-ref verb N F..`. Fused differs from unfused: real bug in the fused path. Fused equals unfused but differs from `fusion-ref`: `cat` itself or the Lean `lines` (`Bytes.lean` `stripCR`, trailing newline) disagrees with `text_lines`; read both. `lake build` failing means the Lean definition no longer supports the theorem.
- Shown failing: `last-off-by-one`, `skip-miscount`, `last-line-number` (differential.py and the cli tests), `lean-skip-boundary` (`Files.lean` stops building). A boundary mutant that only changes what an empty remainder produces (`skip > rows` for `skip >= rows` in `skipped_whole`) is equivalent and cannot be caught.

## grep

- Property: `cat F.. | grep [flags] PAT [| first/last/skip N]` equals `cat` then `grep` then the window: same hits, same file and line numbers from `cat`, same hashes, same `-c` count, with the search running over 256 KiB chunks and a trailing `first` stopping the scan early.
- Harm: `grep` shows hits missing, duplicated or on the wrong line number; `patch` then edits the wrong line.
- Rust: `fuse/grep_rule.rs` `apply`, `plan`, `is_plain_grep`; `builtins/grep.rs` `grep_files`, `Scan::{file, chunk, by_row}`, `Keep`; `cat.rs` `grepped`; `common.rs` `GrepPlan`, `Pattern::matcher`, `basic_to_extended_regex`.
- Lean: `proofs/fusion/Fusion/Grep.lean` (`hits`, `fused`, `unfused`, `cat_grep_fusion`, `cat_grep_invert`, `cat_grep_count`, `cat_grep_first/last/skip`, `hitsFirst_eq`, `first_hitsFrom`, `scanLen_le`).
- Proved for any line predicate (so for any regex) and any files: filtering while reading equals reading then filtering, `-v` and `-c` included, and each window law and the early stop. Not proved: that the chunked scanner finds those hits (line numbers across chunk edges, the per-row path for CR and invalid UTF-8, BOM), that the plan's flag parser agrees with `parse_grep_opts`, or the regex engine.
- Tested only against koa's own unfused path (`cat F | cat | grep`), not against Lean: `fusion::fused_grep_matches_unfused_pipelines` (12 file sets x 12 patterns x 5 flag sets x 4 tails), `fused_grep_flag_dialects_match_unfused_pipelines` (4 file sets x 9 patterns x 25 flag spellings incl. `-E -G -P -F -n -H` and long forms x 3 tails), `fused_grep_keeps_hashes_and_line_numbers`.
- Run: `run.sh grep`.
- Bug or modelling error: the failure prints both outputs. Run each form by hand and compare with GNU `grep -n`. Fused wrong and unfused right: bug in the fused path. Both wrong: a bug in plain `grep`, report it separately. A `lake build` failure after a `Grep.lean` edit means the model changed.
- Shown failing: `grep-window-from` (`Keep::offer` off by one), `grep-dialect-G` (the plan parses `-G` as extended; only the dialect test catches it), `lean-hit-line` (`Grep.lean` stops building).

## late

- Property: `ls [-a -r] | where / sort-by / first / last / skip ...` lists names first, applies the chain on `name ext kind`, and stats only the survivors, yet equals the full `ls` followed by the chain.
- Harm: `ls` in a big folder with a filter prints different entries, order or sizes than the plain pipeline.
- Rust: `fuse/ls_rule.rs` `apply`, `bare`, `fusable`; `builtins/ls.rs` `fuses_args`, `fuses_stage`, `narrows`, `BASE_COLUMNS`, `catalog`, `narrow`, `materialize`, `stat_survivors_only`, `run_fused`; `where_.rs` `parse`, `reads_only`; `sort_by.rs` `sorts_only`; the stable `order_by_index` in `crates/shell-value/src/batch.rs`.
- Lean: `proofs/fusion/Fusion/Late.lean` (`Op`, `runAll`, `Reads`, `runAll_map`, `late_first/last/skip_(sort_)filter`, `length_runAll_*_le`).
- Proved: if every filter predicate and sort key reads only base columns (`Reads`), mapping each row to its full form commutes with filter, stable sort, first, last and skip. Not proved: that `reads_only`/`sorts_only` over `BASE_COLUMNS` is what makes `Reads` hold, that Rust sorting is stable, and what happens when a file changes or vanishes between the listing and the stat.
- Tested against the unfused twin (`KOA_TWIN=1 ls ...`): `fusion::late_materialized_ls_*` (23 `ls` spellings including flags that must not fuse, about 1,200 where/sort/window chains each, plus compound `and`/`or` where, as text, tables, JSON, RPC, and an unreadable folder).
- Run: `run.sh late`.
- Bug or modelling error: diff fused against `KOA_TWIN=1`. A chain that fused but reads a column outside `BASE_COLUMNS`, or an `ls` flag that changes the listing but is missing from `PLAIN_LISTING` in `fuses_args`, is a real bug in the fusion rule. A `Late.lean` build failure means `Reads` or `Op` changed.
- Shown failing: `compound-where` (`reads_only` checks only the first clause; the old tests had no compound `where` and missed it), `lean-reads` (`Late.lean` stops building).

## Coverage record

The sync commit is the commit whose covered code the check was last confirmed against, after `run.sh` passed and each break above was caught. `run.sh drift` reads this table.

| check | sync | covered paths | symbols to grep elsewhere |
|---|---|---|---|
| `glob-match` | `f52d67a` | `crates/shell-kernel/src/pattern.rs` `crates/shell-kernel/src/pattern` | `Pattern::compile` `shell_kernel::pattern` |
| `glob-scan` | `f52d67a` | `crates/shell-kernel/src/pattern.rs` `crates/shell-kernel/src/pattern` | `match_prefix` `match_suffix` `Pattern::find` |
| `window` | `f52d67a` | `crates/shell-builtins/src/fuse/mod.rs` `crates/shell-builtins/src/builtins/cat.rs` `crates/shell-builtins/src/builtins/slice.rs` `crates/shell-builtins/src/builtins/common.rs` `crates/shell-builtins/src/builtins/first.rs` `crates/shell-builtins/src/builtins/last.rs` `crates/shell-builtins/src/builtins/skip.rs` `crates/shell-builtins/src/builtins/head.rs` `crates/shell-builtins/src/builtin.rs` | `Window::` `Fused::Window` `ReadBound` `last_lines_start` `skip_lines` `fuse::apply` |
| `grep` | `f52d67a` | `crates/shell-builtins/src/fuse/grep_rule.rs` `crates/shell-builtins/src/builtins/grep.rs` `crates/shell-builtins/src/builtins/cat.rs` `crates/shell-builtins/src/builtins/common.rs` | `GrepPlan` `Fused::Grep` `grep_files` `basic_to_extended_regex` |
| `late` | `f52d67a` | `crates/shell-builtins/src/fuse/ls_rule.rs` `crates/shell-builtins/src/builtins/ls.rs` `crates/shell-builtins/src/builtins/where_.rs` `crates/shell-builtins/src/builtins/sort_by.rs` `crates/shell-value/src/batch.rs` | `LsPlan` `Fused::Ls` `reads_only` `sorts_only` `order_by_index` |

## Not covered

- Pathname expansion's directory walk and `**` (`pathname.rs`), and `globset`, which `ls --filter` and `grep --include` use. Only `Pattern::matches` per name is covered.
- Bounded reads of a pipe (`cmd | first N`, `head`) in `wiring.rs` `read_bounded` and `pipeline.rs` `builtin_input`. The `FirstCut` law in `Main.lean` describes them, but no differential runs them.
- `cat -r`, `-L`, `-` and non-regular files; `grep -q -l -r`; `ls -t -S`, `-R`, `--filter` and the other flags that stop fusion.
- Hash values: the model takes the hash as a parameter, so no layer checks them.
- `docs/ARCHITECTURE.md` describes the window and glob proofs only, and calls `spec.rs` "the old boundary-testing code".
- `crates/shell-cli/tests/cli/common.rs` `koa_cmd` does not remove `KOA_SOCK`: `cargo test` run by hand with it set tests a server, not the build. `run.sh` avoids this.
