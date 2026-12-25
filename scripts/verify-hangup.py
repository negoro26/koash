#!/usr/bin/env python3
import random

from verify_harness import *

work = tempfile.mkdtemp()


def end_sleeps(job, foreground):
    """Kills both sleeps of a case and returns the ones of its background job."""
    listed = subprocess.run(["pgrep", "-af", f"sleep ({job}|{foreground})$"], capture_output=True, text=True).stdout
    found = [line.split(" ", 1) for line in listed.splitlines()]
    for pid, _ in found:
        os.kill(int(pid), signal.SIGKILL)
    return [pid for pid, command in found if command.endswith(job)]


def tag():
    return f"{random.randint(30, 89)}.{random.randint(100000, 999999)}"


def close_terminal(line):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        os.execvpe("bash", ["bash", "--norc", "--noprofile", "-i"], {**os.environ, "HOME": work, "HISTFILE": "/dev/null"})
    time.sleep(0.5)
    os.write(fd, (line + "\r").encode())
    time.sleep(1.0)
    os.close(fd)
    time.sleep(1.0)
    reap(pid, kill=False)


def sigterm(line):
    proc = subprocess.Popen([koa, "-c", line], cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1.0)
    proc.send_signal(signal.SIGTERM)
    proc.wait()
    time.sleep(0.5)


def leader_ctrl_c(line):
    pid, fd = pty.fork()
    if pid == 0:
        os.chdir(work)
        os.execv(koa, [koa, "-c", line])
    time.sleep(1.0)
    os.write(fd, b"\x03")
    time.sleep(0.5)
    os.close(fd)
    reap(pid, kill=False)
    time.sleep(0.5)


def normal_exit(line):
    subprocess.run([koa, "-c", line], cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.5)


def nohup_hangup(line):
    proc = subprocess.Popen(
        ["/usr/bin/nohup", koa, "-c", line], cwd=work, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL
    )
    time.sleep(0.5)
    proc.send_signal(signal.SIGHUP)
    time.sleep(0.5)


cases = []
for job in ("/bin/sleep {t} &", "sleep {t} | ls > x.txt &"):
    for label, run, wrap in (
        ("terminal closed", close_terminal, lambda s: f"{koa} -c '{s}'"),
        ("SIGTERM to koa -c", sigterm, lambda s: s),
        ("Ctrl-C, koa -c leads the session", leader_ctrl_c, lambda s: s),
    ):
        t, f = tag(), tag()
        cases.append((label, run, wrap(f"{job.format(t=t)} /bin/sleep {f}"), t, f, run is sigterm))
t, f = tag(), tag()
cases.append(("normal exit", normal_exit, f"/bin/sleep {t} & /bin/sleep 0.{f.replace('.', '')}", t, f, True))
t, f = tag(), tag()
cases.append(("SIGHUP under nohup", nohup_hangup, f"/bin/sleep {t} & /bin/sleep {f}", t, f, True))


def left_running(case):
    _, run, line, t, f, _ = case
    run(line)
    return end_sleeps(t, f)


for (label, _, line, _, _, keep), left in zip(cases, parallel(left_running, cases, len(cases))):
    if bool(left) != keep:
        want = "keep running, as bash -c" if keep else "be ended, as bash does"
        bad.append(f"{label}: {line!r}: the background job must {want}, left running: {left}")

dispose(work)
finish(f"checked {len(cases)} hangup cases")
