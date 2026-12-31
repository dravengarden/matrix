"""Read the upload host's monotonic deadlines. Missing or inconsistent data blocks the switch."""
import subprocess
import sys
import time

NAME = "matrix-next-upload"
TIMER = "/org/freedesktop/systemd1/unit/matrix_2dnext_2dupload_2etimer"
MARGIN = 180_000_000

def read(*args):
    return subprocess.check_output(args, text=True, timeout=8).strip()

def timer(field):
    kind, value = read("busctl", "get-property", "org.freedesktop.systemd1", TIMER,
                       "org.freedesktop.systemd1.Timer", field).split()
    if kind != "t":
        raise ValueError("expected a monotonic timestamp")
    return int(value)

def state(unit, field="ActiveState"):
    return read("systemctl", "show", NAME+"."+unit, "-p", field, "--value")

def safe(now, due, last, started, idle):
    return (idle and now + MARGIN < due <= now + 3600_000_000
            and all(t == 0 or 0 < t < now - MARGIN for t in (last, started)))

def check():
    due = timer("NextElapseUSecMonotonic")
    last = timer("LastTriggerUSecMonotonic")
    started = int(state("service", "ExecMainStartTimestampMonotonic"))
    idle = (state("timer") == "active" and state("service") == "inactive"
            and state("service","Result") == "success" and timer("NextElapseUSecMonotonic")==due)
    now = time.monotonic_ns() // 1000
    if not safe(now,due,last,started,idle):
        print("wait for an idle, successful uploader outside three minutes of its trigger",file=sys.stderr)
        return 9
    print(f"upload idle, next timer in {(due-now)//1000000} s")
    return 0

if __name__=="__main__":
    sys.exit(check())
