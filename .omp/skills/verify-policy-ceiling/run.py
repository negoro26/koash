#!/usr/bin/env python3
"""Check koash's session policy ceiling.

    python3 .omp/skills/verify-policy-ceiling/run.py [--drift] [--deep] [--mutants] [--known] [--breaks] [--all] [--sync] [--no-extract] [--no-replay]

Default run: report covered code that changed since sync.json, rebuild the
kernel tables from the real shell-core, probe what Landlock does on this machine,
replay scenarios against a built koa, then model-check the ceiling. Exit 0 = passes and nothing drifted, 1 = a property
is violated (a finding), 2 = the tooling or the model is broken, 3 = passes but
covered code changed since sync.json.
"""

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = Path(subprocess.check_output(["git", "-C", str(HERE), "rev-parse", "--show-toplevel"], text=True).strip())
MODEL = HERE / "model"
SKILL = HERE / "SKILL.md"
SYNC = HERE / "sync.json"
STATE = HERE / ".state"
TLA_VERSION = "v1.8.0"
TLA_SHA256 = "b6cd3c359d6b9f5ee8af6699fb8e0e87606cbbff644954fbe79fd8f4b68da6f7"
TLA_URL = f"https://github.com/tlaplus/tlaplus/releases/download/{TLA_VERSION}/tla2tools.jar"
JAR = Path(os.environ.get("TLA2TOOLS_JAR", Path.home() / ".local/lib" / f"tla2tools-{TLA_VERSION[1:]}.jar"))
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", REPO / "target" / "verify-policy-ceiling"))
BREAK_TARGET = TARGET / "breaks"

# name -> (constant overrides, properties any of which may be the first TLC reports, what it models)
KNOWN = {
    "landlock-abi-3": ({"Abi": "3"}, {"NoEscalationByReach"},
                       "I1: from ABI 3 a restricted exec runs, and below ABI 6 it can kill its supervisor and reach the server socket"),
    "landlock-abi-5": ({"Abi": "5"}, {"NoEscalationByReach"},
                       "I1 at the last ABI before the signal scope"),
}

# name -> (constant overrides, what must hold)
HOLDS = {
    "landlock-abi-0": ({"Abi": "0"}, "no Landlock: every confining exec is refused, so no confined command exists"),
    "landlock-abi-6": ({"Abi": "6"}, "from the signal scope on, the monitor refuses a confined peer"),
    "landlock-abi-8": ({"Abi": "8"}, "the last ABI before the unix socket scope: the monitor refuses a confined peer"),
    "landlock-abi-2": ({"Abi": "2"}, "ABI 2 cannot confine writes: the exec is refused"),
    "admission-skips-the-kernel-check": ({"Abi": "3", "SocketsClosed": "TRUE", "Variant": '"admission_skips_enforceable"'},
                                         "the spawn refuses the external program when the admission check is gone"),
    "spawn-skips-the-kernel-check": ({"Abi": "3", "SocketsClosed": "TRUE", "Variant": '"spawn_skips_enforceable"'},
                                     "the admission check refuses the exec when the spawn check is gone"),
}

# variant -> (constant overrides, properties any of which may be reported, the real-code edit it stands for)
MUTANTS = {
    "confined_peer_admitted": ({"Abi": "8"}, {"NoEscalationByReach"}, "serve_socket: a confined command's connection is served"),
    "narrow_drops_net_and": ({}, {"ExecWithinCeiling"}, "narrow_sandbox: allow_network ignores the ceiling"),
    "narrow_drops_dry_or": ({}, {"ExecWithinCeiling"}, "narrow_sandbox: dry_run ignores the ceiling"),
    "narrow_drops_path_check": ({}, {"ExecWithinCeiling"}, "narrow_sandbox: no check that requested paths sit inside the ceiling"),
    "narrow_empty_paths_widens": ({}, {"ExecWithinCeiling"}, "narrow_sandbox: an empty request path list replaces the ceiling's"),
    "narrow_ignores_request": ({}, {"ExecWithinRequest"}, "narrow_sandbox: a request is ignored and the ceiling is used"),
    "finish_rewrites_ceiling": ({}, {"CeilingNeverChanges"}, "release_sandbox: assigns the ceiling from the sandbox instead of the sandbox from the ceiling"),
    "restore_skips_ceiling": ({}, {"PinnedOrRefused"}, "birth: the restore's policy is not pinned"),
    "create_skips_ceiling": ({}, {"PinnedOrRefused"}, "birth: session.create's policy is not pinned"),
    "auto_create_skips_ceiling": ({}, {"PinnedOrRefused"}, "birth: the policy of an exec with auto_create is not pinned"),
    "pin_failure_ignored": ({}, {"PinnedOrRefused"}, "confine: a refused pin_ceiling leaves the session without a ceiling"),
    "fork_child_unpinned": ({}, {"ForkNeverWidens"}, "from_fork_image: the child does not keep the parent's ceiling"),
    "fork_trusts_image": ({}, {"ForkNeverWidens"}, "adopt: the child does not use the monitor's ceiling"),
    "rebirth_pins_request": ({}, {"RebirthKeepsCeiling"}, "claim: a reborn session id ignores its tombstone and pins the request"),
    "check_before_narrow": ({}, {"AdmissionChecksTheEffectivePolicy"}, "vet: check_policy runs before narrow_sandbox"),
    "install_first_no_release": ({}, {"SandboxWithinCeiling"}, "admit_policy installs before it checks and finish does not release"),
    "refusal_keeps_narrowed": ({}, {"SandboxWithinCeiling"}, "admit_policy leaves a failed policy instead of falling back to deny_all"),
    "no_peer_check": ({}, {"OnlyOwner"}, "serve_socket: no same_user check on the peer"),
    "attach_falls_back_when_constrained": ({}, {"FailClosed"}, "try_attach_socket: runs locally although a policy variable is set"),
    "restricted_ignores_dry_run": ({}, {"RestrictedMeansNarrowerThanDefault"}, "SandboxPolicy::restricted: dry_run does not count"),
    "fds_carried_across_policies": ({}, {"HeldDescriptorsStayInScope"}, "reconcile_descriptors: descriptors survive a change of write scope"),
    "kernel_refusal_removed": ({"Abi": "3", "SocketsClosed": "TRUE"}, {"EffectsWithinCeiling", "EffectsWithinEffective"},
                               "check_policy and ruleset_at both stop refusing what the kernel cannot confine"),
    "close_keeps_isolated": ({}, {"CloseReleasesIsolated"}, "session.close leaves an isolated child in the table, so a closed session keeps a live worker"),
    "ending_admits_work": ({}, {"EndingRefusesWork"}, "a worker whose control stream closed admits work although its session is ending"),
}

SENSITIVE = re.compile(
    r"admit_policy\(|set_ceiling\(|end_exec\(|Confinement::pin\(|Confinement::pin_under\(|\.narrow\(|deny_all\(|seal_deny_all\(|"
    r"reconcile_descriptors\(|fork_image\(|from_fork_image\(|adopt_handoff\(|\.handoff\(\)|"
    r"Session::(?:new|restore|blank)\(|\.active\s*=[^=]|\.ceiling\s*=[^=]|ceiling:|sandbox:|"
    r"ruleset(?:_at)?\(|landlock_ruleset\(|\.gate\(\)|enforceable(?:_at)?\(|SandboxPolicy\s*\{|"
    r"\.restricted\(\)|permits_write\(|same_user\(|check_server\(|policy_variable_set\(|"
    r"refuse_unattachable\(|try_attach_socket\(|Order::(?:Birth|Adopt)|\.claim\(|\.retire\(|"
    r"\.allocate\(|start_worker\(|CeilingText|tombstone\("
)

def say(text=""):
    print(text, flush=True)


# ---------------------------------------------------------------- source map

def read_skill():
    text = SKILL.read_text()
    rows = []
    for line in text.splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if line.startswith("| `crates/") and len(cells) >= 3:
            path = cells[0].strip("`")
            items = re.findall(r"`([^`]+)`", cells[1])
            rows.append((path, items, cells[2]))
    if not rows:
        raise SystemExit("SKILL.md has no coverage rows: each starts with | `crates/...`")
    return rows


IMPL = re.compile(r"^(?:impl(?:<[^>]*>)?\s+(?:[\w:]+(?:<[^>]*>)?\s+for\s+)?|(?:pub )?trait )(\w+)")
CLOSE_BRACE = r"^\}"
CLOSE_CONST = r"^[\]\}]"
TOP_FN = re.compile(r"^(?:pub(?:\([a-z]+\))? )?(?:const |unsafe |async )*fn (\w+)")
TOP_TYPE = re.compile(r"^(?:pub(?:\([a-z]+\))? )?(struct|enum) (\w+)")
TOP_CONST = re.compile(r"^(?:pub(?:\([a-z]+\))? )?(?:const|static) (\w+)")
METHOD = re.compile(r"^    (?:pub(?:\([a-z]+\))? )?(?:const |unsafe |async )*fn (\w+)")


def block_end(lines, start, closer):
    if lines[start].rstrip().endswith((";", "}")):
        return start
    for j in range(start + 1, len(lines)):
        if re.match(closer, lines[j]):
            return j
    return len(lines) - 1


def attributes_above(lines, start, indent):
    first = start
    while first > 0 and lines[first - 1].startswith((indent + "#[", indent + "///")):
        first -= 1
    return first


def rust_items(text):
    """Map `Type::method`, `fn name`, `struct Name`, `enum Name`, `const NAME` to their source text."""
    lines = text.split("\n")
    cut = next((i for i, l in enumerate(lines) if l.startswith("#[cfg(test)]")), len(lines))
    lines = lines[:cut]
    items = {}

    def put(key, first, last):
        items.setdefault(key, "\n".join(l.rstrip() for l in lines[first:last + 1]))

    for i, line in enumerate(lines):
        if m := TOP_FN.match(line):
            put(f"fn {m[1]}", attributes_above(lines, i, ""), block_end(lines, i, CLOSE_BRACE))
        elif m := TOP_TYPE.match(line):
            put(f"{m[1]} {m[2]}", attributes_above(lines, i, ""), block_end(lines, i, CLOSE_BRACE))
        elif m := TOP_CONST.match(line):
            put(f"const {m[1]}", attributes_above(lines, i, ""), block_end(lines, i, CLOSE_CONST))
        elif m := IMPL.match(line):
            end = block_end(lines, i, r"^\}")
            for j in range(i + 1, end):
                if mm := METHOD.match(lines[j]):
                    put(f"{m[1]}::{mm[1]}", attributes_above(lines, j, "    "), min(block_end(lines, j, r"^    \}"), end))
    return items


def item_hashes(rows, read):
    """Map each covered path to {item: sha256 of its source}, or None when the file is missing."""
    out = {}
    for path, items, _ in rows:
        text = read(path)
        if text is None:
            out[path] = None
            continue
        found = rust_items(text)
        out[path] = {item: hashlib.sha256(found[item].encode()).hexdigest()[:16] for item in items if item in found}
    return out


def drift_items(rows, old, new):
    """Return [(path, item, status, model part)] for covered items whose hash differs between two snapshots."""
    found = []
    for path, items, part in rows:
        a, b = old.get(path), new.get(path)
        if a is None or b is None:
            found.append((path, "(file)", "missing at " + ("sync" if a is None else "now"), part))
            continue
        for item in items:
            if item not in a and item not in b:
                found.append((path, item, "not found in either version: fix the coverage table", part))
            elif item not in b:
                found.append((path, item, "gone (renamed or deleted)", part))
            elif item not in a:
                found.append((path, item, "new since sync", part))
            elif a[item] != b[item]:
                found.append((path, item, "changed", part))
    return found


def call_sites():
    sites = []
    for p in sorted((REPO / "crates").rglob("*.rs")):
        rel = str(p.relative_to(REPO))
        if "/tests/" in rel or "/target/" in rel or "/benches/" in rel or rel.endswith("/tests.rs"):
            continue
        lines = p.read_text().split("\n")
        cut = next((i for i, l in enumerate(lines) if l.startswith("#[cfg(test)]")), len(lines))
        for line in lines[:cut]:
            if SENSITIVE.search(line) and not line.lstrip().startswith(("//", "///")):
                sites.append([rel, line.strip()])
    return sorted(sites)


def read_now(path):
    return (REPO / path).read_text() if (REPO / path).exists() else None


def current_record(rows):
    return {"items": item_hashes(rows, read_now), "call_sites": call_sites()}


def state_hash(rows):
    files = [p for d in ("model", "extract/src") for p in sorted((HERE / d).rglob("*")) if p.is_file()]
    files.append(HERE / "breaks.json")
    blob = json.dumps([current_record(rows), [[str(p.relative_to(HERE)), hashlib.sha256(p.read_bytes()).hexdigest()] for p in files]], sort_keys=True)
    return hashlib.sha256(blob.encode()).hexdigest()


def report_drift(rows):
    new = current_record(rows)
    if not SYNC.exists():
        say("== Drift: sync.json does not exist, so nothing has been confirmed against this code")
        say("run --all, then --sync, once the model describes the code.")
        return True
    old = json.loads(SYNC.read_text())
    changed = drift_items(rows, old["items"], new["items"])
    added = [s for s in new["call_sites"] if s not in old["call_sites"]]
    removed = [s for s in old["call_sites"] if s not in new["call_sites"]]
    say("== Drift against sync.json")
    if not changed and not added and not removed:
        say("covered code and policy call sites are unchanged since the last sync")
        return False
    for path, item, status, part in changed:
        say(f"  {status.upper():<9} {path} :: {item}\n            model part: {part}")
    for path, line in added:
        say(f"  NEW CALL SITE  {path}: {line}")
    for path, line in removed:
        say(f"  GONE CALL SITE {path}: {line}")
    say("Read each change against its model part. If the model still describes the code,")
    say("run --all, then --sync; otherwise update the model first (SKILL.md, 'When the code changes').")
    return True


def write_sync(rows):
    stamp = STATE / "passed"
    if not stamp.exists() or stamp.read_text() != state_hash(rows):
        say("refusing to sync: run.py --all has not passed on this exact content; run it first")
        return 2
    SYNC.write_text(json.dumps(current_record(rows), indent=1, sort_keys=True) + "\n")
    say(f"sync.json rewritten: {sum(len(v) for v in current_record(rows)['items'].values() if v)} items, {len(call_sites())} call sites")
    return 0


# ------------------------------------------------------------------ tooling

def ensure_jar():
    if JAR.exists() and hashlib.sha256(JAR.read_bytes()).hexdigest() == TLA_SHA256:
        return
    say(f"== Fetching TLA+ tools {TLA_VERSION} to {JAR}")
    JAR.parent.mkdir(parents=True, exist_ok=True)
    data = urllib.request.urlopen(TLA_URL).read()
    if hashlib.sha256(data).hexdigest() != TLA_SHA256:
        raise SystemExit(f"tla2tools.jar {TLA_VERSION} does not match the pinned sha256 {TLA_SHA256}")
    JAR.write_bytes(data)


def cargo(args, cwd, target=None):
    env = dict(os.environ, CARGO_TARGET_DIR=str(target or TARGET))
    for offline in (["--offline"], []):
        r = subprocess.run(["cargo", "run", "--release", "-q", *offline, "--", *args], cwd=cwd, env=env, capture_output=True, text=True)
        if r.returncode == 0:
            return r.stdout
    raise SystemExit(f"extract failed (exit {r.returncode}):\n{r.stderr[-3000:]}")


def prepare_extract(root):
    extract = root / ".omp/skills/verify-policy-ceiling/extract"
    shutil.copy(root / "Cargo.lock", extract / "Cargo.lock")
    return extract


def extract_tables(root, out_model, target=None):
    say("== Building kernel tables from the real shell-core")
    text = cargo(["tables"], prepare_extract(root), target)
    (out_model / "RealKernel.tla").write_text(text)


def probe(root, target=None):
    out = cargo(["probe"], prepare_extract(root), target)
    return dict(line.split("=", 1) for line in out.split())


def build_koa(root, target=None):
    target = target or TARGET
    env = dict(os.environ, CARGO_TARGET_DIR=str(target))
    for offline in (["--offline"], []):
        r = subprocess.run(["cargo", "build", "-q", *offline, "-p", "shell-cli"], cwd=root, env=env, capture_output=True, text=True)
        if r.returncode == 0:
            return target / "debug" / "koa"
    raise SystemExit(f"cargo build -p shell-cli failed:\n{r.stderr[-3000:]}")


def replay(root):
    sys.path.insert(0, str(HERE))
    import replay as scenarios

    koa = build_koa(root)
    return scenarios.run(str(koa))


def report_replay(root):
    say("== Replay against the real koa server")
    ok = True
    for scenario, passed, got in replay(root):
        say(f"  {'ok  ' if passed else 'FAIL'} {scenario}" + ("" if passed else f"\n         got: {got}"))
        if scenario.startswith("R11") or "I1" in got:
            say(f"       {got}")
        ok &= passed
    return ok


def report_probe(root):
    say("== Landlock on this machine (real spawn path, child processes)")
    facts = probe(root)
    abi = int(facts["abi"])
    say(f"  landlock ABI {abi}; writes confined: {facts['fs_confined']}; TCP confined: {facts['net_confined']}; "
        f"unix sockets scoped: {facts['sock_scoped']}; external refused under dry_run: {facts['dry_refuses_external']}")
    bad = []
    for needs, key, claim in ((3, "fs_confined", "a restricted exec cannot write outside writable_paths"),
                              (4, "net_confined", "allow_network false stops TCP")):
        wanted = "true" if abi >= needs else "refused"
        if facts[key] != wanted:
            bad.append(f"ABI {abi}: {claim} should read {wanted}, the probe says {facts[key]}")
    sock = facts["sock_scoped"]
    if abi >= 9 and sock != "true":
        bad.append(f"ABI {abi} >= 9 but a restricted exec connected to a unix socket")
    if facts["dry_refuses_external"] != "true":
        bad.append("an external program started under dry_run")
    if 3 <= abi < 6:
        say(f"  I1 is OPEN on this machine (ABI {abi} < 6): a confined command can kill its supervisor and reach the server socket. Run --known to see the trace.")
    return bad


# ----------------------------------------------------------------------- TLC

def make_cfg(dest, overrides, sessions=2):
    text = (MODEL / "PolicyCeiling.cfg").read_text()
    for key, value in overrides.items():
        text, n = re.subn(rf"^(\s*{key} = ).*$", rf"\g<1>{value}", text, flags=re.M)
        if n != 1:
            raise SystemExit(f"cfg has no constant {key}")
    if sessions == 3:
        text = text.replace("{s1, s2}", "{s1, s2, s3}").replace("MaxCreated = 2", "MaxCreated = 3").replace("MaxExecs = 2", "MaxExecs = 3")
    dest.write_text(text)


def tlc(model_dir, overrides=None, sessions=2):
    """Many workers find a violation fast; one worker re-finds it as the shortest path."""
    res = tlc_once(model_dir, overrides, sessions, "auto")
    if res["violated"]:
        res = tlc_once(model_dir, overrides, sessions, "1")
    return res


def tlc_once(model_dir, overrides, sessions, workers):
    ensure_jar()
    with tempfile.TemporaryDirectory(prefix="ceiling-tlc-") as tmp:
        tmp = Path(tmp)
        cfg = tmp / "run.cfg"
        make_cfg(cfg, overrides or {}, sessions)
        r = subprocess.run(
            ["java", "-XX:+UseParallelGC", "-cp", str(JAR), "tlc2.TLC", "-noGenerateSpecTE", "-workers", workers, "-metadir", str(tmp / "meta"),
             "-config", str(cfg), str(model_dir / "PolicyCeiling.tla")],
            cwd=tmp, capture_output=True, text=True)
    out = r.stdout + r.stderr
    spec_lines = (model_dir / "PolicyCeiling.tla").read_text().split("\n")
    states = re.findall(r"(\d+) distinct states found", out)
    result = {"output": out, "states": int(states[-1]) if states else None, "violated": None, "ok": False}
    if "No error has been found" in out:
        result["ok"] = True
    elif m := re.search(r"Error: (?:Invariant|Action property) (\w+) is violated", out):
        result["violated"] = m[1]
    elif m := re.search(r"Error: Assumption line (\d+), col \d+ .* is false", out):
        name = re.match(r"ASSUME (\w+)", spec_lines[int(m[1]) - 1])
        result["violated"] = name[1] if name else f"assumption at line {m[1]}"
    return result


def trace_steps(out):
    steps = []
    for block in re.split(r"\n(?=State \d+:)", out):
        head = re.match(r"State (\d+): <(\w+)", block)
        if not head:
            continue
        step = re.search(r"/\\ step = (.*)", block)
        steps.append(f"  {head[1]}. {head[2]}: {step[1] if step else ''}")
    return steps


def show_violation(res):
    say(f"  VIOLATED: {res['violated']}")
    for s in trace_steps(res["output"]):
        say(s)
    say("  The `step` field of each state is the request that moved it; read the states in order")
    say("  as the request sequence and replay it by hand against `koa --rpc` or `koa --socket`.")


def conformance(model_dir):
    """The hand copy of narrow_sandbox must equal the real one; the variants are built on it."""
    res = tlc(model_dir, {"Conformance": "TRUE", "MaxCreated": "0", "MaxExecs": "0"})
    if res["violated"] == "HandMatchesReal":
        say("  STALE: the hand copy of narrow_sandbox (HandNarrow) no longer equals the real one; the model variants are not trustworthy until it is updated")
        return False
    if not res["ok"]:
        say("  conformance run failed:\n" + res["output"][-1500:])
        return False
    return True


def run_check(model_dir, label, overrides=None, sessions=2):
    res = tlc(model_dir, overrides, sessions)
    if res["ok"]:
        say(f"  {label}: all properties hold ({res['states']} distinct states)")
    elif res["violated"]:
        say(f"  {label}:")
        show_violation(res)
    else:
        say(f"  {label}: TLC did not finish:\n" + res["output"][-2500:])
    return res


def expect(label, res, allowed, meaning):
    if res["ok"]:
        say(f"  FAIL {label}: expected a violation of {sorted(allowed)} ({meaning}), the check passed")
        return False
    if res["violated"] in allowed:
        say(f"  caught {label}: {res['violated']}  [{meaning}]")
        return True
    say(f"  FAIL {label}: expected {sorted(allowed)}, got {res['violated']!r}  [{meaning}]")
    say(res["output"][-1500:])
    return False


def holds(label, res, meaning):
    if res["ok"]:
        say(f"  holds {label}  [{meaning}]")
        return True
    say(f"  FAIL {label}: expected every property to hold, got {res['violated']!r}  [{meaning}]")
    say(res["output"][-1500:])
    return False


# ------------------------------------------------------------ real-code breaks

def scratch_copy():
    tmp = Path(tempfile.mkdtemp(prefix="ceiling-break-"))
    for name in ("Cargo.toml", "Cargo.lock", "rust-toolchain.toml"):
        shutil.copy(REPO / name, tmp / name)
    fresh = shutil.copyfile  # new mtimes: cargo must rebuild the copy, never reuse an earlier copy's artifacts
    shutil.copytree(REPO / "crates", tmp / "crates", ignore=shutil.ignore_patterns("target"), copy_function=fresh)
    skill = tmp / ".omp/skills/verify-policy-ceiling"
    shutil.copytree(HERE, skill, ignore=shutil.ignore_patterns("target", "__pycache__"), copy_function=fresh)
    return tmp


def failed_scenarios(root):
    sys.path.insert(0, str(HERE))
    import replay as scenarios

    koa = root / "koa-under-test"
    shutil.copy(build_koa(root, BREAK_TARGET), koa)
    return {name.split()[0] for name, ok, _ in scenarios.run(str(koa)) if not ok}


def run_breaks(rows, replay_too):
    ok = True
    breaks = json.loads((HERE / "breaks.json").read_text())
    say("== Real-code breaks, each applied to a scratch copy of the working tree")
    for b in breaks:
        root = scratch_copy()
        try:
            before = {}
            for edit in b["edits"]:
                path = root / edit["file"]
                text = path.read_text()
                before.setdefault(edit["file"], text)
                if text.count(edit["old"]) != 1:
                    say(f"  FAIL {b['name']}: the text to break is not in {edit['file']} exactly once; the code moved, update breaks.json")
                    ok = False
                    break
                path.write_text(text.replace(edit["old"], edit["new"]))
            else:
                flagged = drift_items(
                    rows,
                    item_hashes(rows, lambda p: before.get(p) or (REPO / p).read_text()),
                    item_hashes(rows, lambda p: (root / p).read_text()),
                )
                items = sorted({i for _, i, s, _ in flagged if s == "changed"})
                say(f"  {b['name']}: drift flags {items or 'NOTHING'}")
                if not items:
                    ok = False
                if b["catch"] == "probe":
                    facts = probe(root, BREAK_TARGET)
                    if int(facts["abi"]) < 9:
                        say(f"  skipped {b['name']}: this machine's Landlock ABI is {facts['abi']}, below 9")
                        continue
                    caught = facts[b["expect"][0]] != "true"
                    say(f"  {'caught' if caught else 'FAIL'} {b['name']}: probe reports {b['expect'][0]}={facts[b['expect'][0]]}  [{b['says']}]")
                    ok &= caught
                elif b["catch"] == "tables":
                    model = root / ".omp/skills/verify-policy-ceiling/model"
                    extract_tables(root, model, BREAK_TARGET)
                    res = tlc(model, b.get("consts", {}))
                    ok &= expect(b["name"], res, set(b["expect"]), b["says"])
                else:
                    res = tlc(MODEL, {**b.get("consts", {}), "Variant": f'"{b["variant"]}"'})
                    ok &= expect(f"{b['name']} (model variant {b['variant']})", res, set(b["expect"]), b["says"])
                if replay_too and b.get("replay"):
                    failed = failed_scenarios(root)
                    caught = set(b["replay"]) <= failed
                    say(f"  {'caught' if caught else 'FAIL'} {b['name']}: the real server breaks {sorted(failed) or 'nothing'}, expected {b['replay']}")
                    ok &= caught
        finally:
            shutil.rmtree(root, ignore_errors=True)
    return ok


# ---------------------------------------------------------------------- main

def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--deep", action="store_true", help="also check with 3 sessions (about 3 minutes)")
    ap.add_argument("--mutants", action="store_true", help="every model variant must be caught")
    ap.add_argument("--known", action="store_true", help="known kernel gaps must reproduce their counterexample")
    ap.add_argument("--breaks", action="store_true", help="apply the real-code breaks in breaks.json to a scratch copy")
    ap.add_argument("--all", action="store_true", help="--mutants --known --breaks")
    ap.add_argument("--sync", action="store_true", help="rewrite sync.json; refused unless --all passed on this exact content")
    ap.add_argument("--no-replay", action="store_true", help="skip building koa and replaying scenarios against it")
    ap.add_argument("--no-extract", action="store_true", help="skip cargo; use the committed RealKernel.tla")
    ap.add_argument("--drift", action="store_true", help="only report covered code that changed since sync.json (exit 3 if any)")
    args = ap.parse_args()
    if args.all:
        args.mutants = args.known = args.breaks = True

    rows = read_skill()
    if args.drift:
        return 3 if report_drift(rows) else 0
    if args.sync:
        return write_sync(rows)
    status = 0
    drifted = report_drift(rows)

    if not args.no_extract:
        before = (MODEL / "RealKernel.tla").read_text()
        extract_tables(REPO, MODEL)
        if (MODEL / "RealKernel.tla").read_text() != before:
            say("  RealKernel.tla changed: the real kernel behaves differently from the committed tables (git diff shows how)")
        for problem in report_probe(REPO):
            say(f"  FINDING {problem}")
            status = 1

    if not args.no_replay and not report_replay(REPO):
        say("  FINDING the real server does not behave as the model says")
        status = 1

    say("== Model check: Landlock ABI 11, 2 sessions")
    if not conformance(MODEL):
        status = 2
    res = run_check(MODEL, "ceiling")
    if not res["ok"]:
        status = 1 if res["violated"] else 2
    if args.deep:
        say("== Model check: 3 sessions")
        res = run_check(MODEL, "ceiling, 3 sessions", sessions=3)
        if not res["ok"]:
            status = 1 if res["violated"] else 2
    if args.known:
        say("== Known gaps: each must reproduce")
        for name, (consts, allowed, meaning) in KNOWN.items():
            if not expect(name, tlc(MODEL, consts), allowed, meaning):
                status = 2
        say("== Kernels that refuse instead of leaking: every property must hold")
        for name, (consts, meaning) in HOLDS.items():
            if not holds(name, tlc(MODEL, consts), meaning):
                status = 2
    if args.mutants:
        say("== Model variants: each must be caught")
        for name, (consts, allowed, meaning) in MUTANTS.items():
            if not expect(name, tlc(MODEL, {**consts, "Variant": f'"{name}"'}), allowed, meaning):
                status = 2
    if args.breaks and not run_breaks(rows, not args.no_replay):
        status = 2
    if status == 0 and drifted:
        status = 3
    full = args.all and not args.no_extract and not args.no_replay
    if full and status in (0, 3):
        STATE.mkdir(exist_ok=True)
        (STATE / "passed").write_text(state_hash(rows))
    say({0: "RESULT: pass", 1: "RESULT: a property is violated (see above)", 2: "RESULT: tooling, model or expectations are broken (see above)",
         3: "RESULT: pass, but covered code changed since sync.json"}[status])
    return status


if __name__ == "__main__":
    sys.exit(main())
