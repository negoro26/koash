# Working on koash

## The job

- Do what was asked. List other problems you notice at the end and leave them alone.
- Before you start, say in a sentence or two what you will do. Give a short update when you start a major part, change the plan, or launch something slow.
- Ask only when the answer changes what you build. Put the question at the end, with your recommendation.
- Fix the cause for the whole class of bug, not the one case that was reported.
- Think for yourself. A reviewer, another agent or a tool can be wrong: check its claim before you act on it.

## Checking

- Run the tests for what you changed, once. Run `cargo nextest run --workspace` once, at the end. CI runs the full gate.
- Do not benchmark, compare old and new, or re-run passing tests unless asked.
- Check as much as you need for the sandbox, the policy ceiling, session processes, undo, and any bug that is hard to reproduce.
- When `scripts/check.sh --lint-only` reports proof or model drift, follow the skill it names. Do that last, because every later edit to a covered file needs it again.
- Before you trust a benchmark, show that a known good answer passes and an empty one fails. Report attempts that were not graded separately from failures.
- Report what you measured, what you did not check, and what you got wrong.

## Tests

- No test code in `crates/*/src`. `scripts/hard-constraints.sh` enforces it.
- Tests of private code: `crates/<crate>/tests/unit/<path of the source file>.rs`. The source file ends with `#[cfg(test)] #[path = "..."] mod tests;`, so nothing becomes `pub` for a test.
- Tests of the public API or the built `koa`: `crates/<crate>/tests/`. Shell behaviour goes in `crates/shell-cli/tests/cases/*.txt`.
- When bash or a GNU program defines the right output, compare with that program.
- A bug fix starts with a test that fails.

## Changes

- Read `docs/ARCHITECTURE.md` before you add a module or move code.
- Move code and change behaviour in separate pull requests.
- Work on a branch and open a pull request. Never push to `main`. Merge when the owner says so and CI is green, with a squash merge.
- Comments only for what the code cannot say.
