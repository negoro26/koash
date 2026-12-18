# koa verification map

Index of what a user of `koa` sees, one file per feature. Every sub-feature ID listed in a file is asserted by `koactl.py verify FEATURE` (`journeys.py`); `koactl.py lint` fails when this map, the journeys and the documented commands disagree.

## Baseline

- `koactl.py doctor` exits 0 for the binary under test.
- Each journey runs in its own scratch directory, which is the working directory and `HOME` of every koa it starts.
- Never drive a koa you did not start in this run.

## Proof

- Prove a write with a second view that does not go through koa. Prove a refusal twice: the error and the unchanged file.
- Report an unreachable journey with the failing command and the unmet precondition (for example Landlock ABI below 3). Do not report it verified through another path.

## Features

- [Hashline cat and patch](./hashline.md)
- [Undo and redo](./undo-redo.md)
- [RPC exec under a policy](./rpc-policy.md)
- [Worker processes](./workers.md)
- [Table pipelines and fusion](./tables-fusion.md)
- [Interactive prompt](./prompt.md)
- [Exit statuses, pipes and patterns](./status-and-pipes.md)
- [Secret redaction](./redaction.md)
