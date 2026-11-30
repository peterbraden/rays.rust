"""What every benchmark shares: the repository, the machine, renders' logs and results files."""
import csv
import hashlib
import io
import os
import platform
import re
import signal
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
BENCH = os.path.join(ROOT, "demo/benchmarks")
OUT = os.path.join(ROOT, "target/benchmark")
RAYS = os.path.join(ROOT, "target/release/rays")
ANSI = re.compile(r"\x1b\[[0-9;]*m")

# Who measured: on every row of every results file.
MACHINE_FIELDS = ["run", "commit", "dirty", "machine", "cpu", "threads", "gpu", "model", "os",
                  "rustc", "power", "ram_gib"]


def git(*args, cwd=ROOT):
    return subprocess.run(["git", *args], cwd=cwd, capture_output=True, text=True).stdout.strip()


def now_utc():
    return time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime())


def dirty_tree():
    """1 if the renderer's sources differ from HEAD's (images and statistics don't count)."""
    r = subprocess.run(["git", "diff", "--quiet", "HEAD", "--", "src", "shaders", "Cargo.toml",
                        "Cargo.lock", "build.rs"], cwd=ROOT)
    return "1" if r.returncode else "0"


def sysctl(name):
    return subprocess.run(["sysctl", "-n", name], capture_output=True, text=True).stdout.strip()


def cpu_name():
    try:
        with open("/proc/cpuinfo") as f:
            for line in f:
                if line.startswith("model name"):
                    return line.split(":", 1)[1].strip()
    except OSError:
        pass
    if sys.platform == "darwin" and (name := sysctl("machdep.cpu.brand_string")):
        return name
    return platform.processor() or platform.machine()


def machine_model():
    """The hardware's model name (MacBookPro18,3; a Linux board's product name)."""
    if sys.platform == "darwin":
        return sysctl("hw.model")
    try:
        with open("/sys/devices/virtual/dmi/id/product_name") as f:
            return f.read().strip()
    except OSError:
        return ""


def power_source():
    """ac or battery: a laptop on battery may run slower."""
    if sys.platform == "darwin":
        out = subprocess.run(["pmset", "-g", "batt"], capture_output=True, text=True).stdout
        return "battery" if "Battery Power" in out else "ac" if "AC Power" in out else ""
    supplies = "/sys/class/power_supply"
    try:
        for name in sorted(os.listdir(supplies)):
            path = os.path.join(supplies, name, "online")
            if os.path.exists(path):
                with open(path) as f:
                    return "ac" if f.read().strip() == "1" else "battery"
    except OSError:
        pass
    return ""


def rustc_version():
    try:
        return subprocess.run(["rustc", "-V"], cwd=ROOT, capture_output=True, text=True).stdout.split(" (")[0]
    except OSError:
        return ""


def ram_gib():
    try:
        if sys.platform == "darwin":
            return f"{int(sysctl('hw.memsize')) / 2**30:.0f}"
        return f"{os.sysconf('SC_PAGE_SIZE') * os.sysconf('SC_PHYS_PAGES') / 2**30:.0f}"
    except (ValueError, OSError):
        return ""


def machine_columns(run, commit, dirty):
    """The MACHINE_FIELDS of a row. RAYS_BENCH_MACHINE names the machine; otherwise it is known
    by its CPU (see machine_key)."""
    return {
        "run": run, "commit": commit, "dirty": dirty,
        "machine": os.environ.get("RAYS_BENCH_MACHINE", ""), "cpu": cpu_name(),
        "threads": os.cpu_count(), "gpu": "", "model": machine_model(),
        "os": platform.platform(terse=True), "rustc": rustc_version(), "power": power_source(),
        "ram_gib": ram_gib(),
    }


def machine_key(row):
    return row.get("machine") or row["cpu"]


def keep_awake():
    """On a Mac, hold off sleep while this process lives: a sleeping machine pauses renders
    and throttles them in its maintenance wakes, which spoils their times (`-s` needs AC)."""
    if sys.platform == "darwin":
        try:
            subprocess.Popen(["caffeinate", "-ims", "-w", str(os.getpid())])
        except OSError:
            pass


def build(log, gpu=True, cwd=ROOT, target_dir=None):
    """cargo build --release (with the GPU unless asked not to); True if it built."""
    env = dict(os.environ)
    if target_dir:
        env["CARGO_TARGET_DIR"] = target_dir
    os.makedirs(os.path.dirname(log), exist_ok=True)
    with open(log, "w") as f:
        r = subprocess.run(["cargo", "build", "--release", "--quiet", *(["--features", "gpu"] if gpu else [])],
                           cwd=cwd, env=env, stdout=f, stderr=subprocess.STDOUT)
    return r.returncode == 0


# The render in progress, so that stopping the benchmark stops it too.
_child = None


def _stop(signum, frame):
    if _child is not None and _child.poll() is None:
        try:
            os.killpg(_child.pid, signal.SIGTERM)
        except OSError:
            pass
    print("Stopped", flush=True)
    sys.exit(143)


def stop_with_children():
    signal.signal(signal.SIGTERM, _stop)
    signal.signal(signal.SIGINT, _stop)


def timed(cmd, log, timing=None, cwd=ROOT, timeout=None):
    """Run cmd with its output to log, under /usr/bin/time (its report to timing) when given
    and available. Returns (exit status, wall seconds); a timeout is status -1."""
    global _child
    timer = []
    if timing and os.path.exists("/usr/bin/time"):
        timer = ["/usr/bin/time", "-l" if sys.platform == "darwin" else "-v", "-o", timing]
    start = time.perf_counter()
    with open(log, "w") as f:
        _child = subprocess.Popen(timer + cmd, cwd=cwd, stdout=f, stderr=subprocess.STDOUT,
                                  start_new_session=True)
        try:
            status = _child.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(_child.pid, signal.SIGTERM)
            _child.wait()
            status = -1
    _child = None
    return status, time.perf_counter() - start


def duration(text):
    """Rust's Debug format for a Duration: 1.5s, 759.29ms, 12.3µs."""
    m = re.match(r"([0-9.]+)\s*(s|ms|µs|us|ns)$", text.strip())
    if not m:
        return None
    return float(m.group(1)) * {"s": 1, "ms": 1e-3, "µs": 1e-6, "us": 1e-6, "ns": 1e-9}[m.group(2)]


def log_lines(text):
    # The terminal preview is coloured blocks; progress bars rewrite lines with \r.
    lines = [ANSI.sub("", l).strip() for l in re.split(r"[\r\n]", text)]
    return [l for l in lines if l and "█" not in l]


def read_text(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return f.read()
    except OSError:
        return ""


def parse_log(text):
    """What a render's log says: its size, samples, rays, times, integrator, FLIP."""
    lines = log_lines(text)
    row = {}
    gpu_refused = wavefront_refused = None
    for l in lines:
        if m := re.match(r"- Output: (\d+)x(\d+) @ (?:\d+ to )?(\d+) samples", l):
            row["width"], row["height"], row["samples"] = m.groups()
        elif m := re.match(r"- Scene Objects: \d+, Primitives: (\d+)", l):
            row["primitives"] = m.group(1)
        elif m := re.match(r"- Built in ([0-9.]+) s(?:, peak memory (\d+) MiB)?", l):
            row["build_s"] = m.group(1)
            row["peak_build_mib"] = m.group(2) or ""
        elif m := re.match(r"- Integrator: (.+)", l):
            row["integrator"] = ("gpu" if "GPU" in m.group(1) else "wavefront"
                                 if "wavefront" in m.group(1) else "path-tracer")
        elif m := re.match(r"- GPU: (.+)", l):
            row["gpu"] = m.group(1)
        elif m := re.match(r"- GPU set up in ([0-9.]+) ms(?::.*?the shader ([0-9.]+) ms)?", l):
            row["setup_s"] = f"{float(m.group(1)) / 1e3:.3f}"
            row["shader_s"] = f"{float(m.group(2)) / 1e3:.3f}" if m.group(2) else ""
        elif m := re.match(r"\|\s*on the device, stages together: ([0-9.]+) s", l):
            row["device_s"] = m.group(1)
        elif m := re.match(r"- The GPU can't render this scene \((.*)\); rendering with", l):
            gpu_refused = m.group(1)
        elif m := re.match(r"- The wavefront integrator (?:can't render this scene \((.*)\)|doesn't sample adaptively); rendering with the path tracer", l):
            wavefront_refused = m.group(1) or "adaptive sampling"
        # Old commits printed these without the leading bar.
        elif m := re.match(r"\|?\s*Rays Cast: (\d+)", l):
            row["rays"] = m.group(1)
        elif m := re.match(r"\|?\s*Elapsed Time( \(s\))?: (.+)", l):
            # In 2022, the seconds alone under a label naming the unit.
            seconds = duration(m.group(2) + ("s" if m.group(1) else ""))
            row["render_s"] = "" if seconds is None else f"{seconds:.3f}"
        elif m := re.match(r"\|?\s*Rays per sec: ([0-9.]+)", l):
            row["mrays_per_s"] = f"{float(m.group(1)) / 1e6:.3f}"
        elif m := re.match(r"- Mean FLIP error: ([0-9.]+)", l):
            row["flip"] = m.group(1)
    if "integrator" in row:
        pass
    elif "gpu" in row:
        # Logs before rays named its integrator.
        row["integrator"] = "gpu"
    elif any(l.startswith("- Wavefront integrator: ") for l in lines) and wavefront_refused is None:
        row["integrator"] = "wavefront"
    elif "render_s" in row:
        row["integrator"] = "path-tracer"
    if row.get("render_s"):
        # The render's clock starts before the GPU is set up: its own time is the rest.
        setup = float(row["setup_s"]) if row.get("setup_s") else 0.0
        if setup or row.get("integrator") != "gpu":
            row["trace_s"] = f"{max(float(row['render_s']) - setup, 0.0):.3f}"
    row["note"] = "; ".join(r for r in [gpu_refused, wavefront_refused] if r)
    row["last_line"] = lines[-1] if lines else ""
    return row


def parse_time(text):
    """What /usr/bin/time says of a render: `-l` on macOS, `-v` on Linux."""
    row = {}
    mib = lambda n, scale: f"{int(n) * scale / 2**20:.0f}"
    if m := re.search(r"(\d+)\s+maximum resident set size", text):
        row["peak_rss_mib"] = mib(m.group(1), 1)
    if m := re.search(r"(\d+)\s+peak memory footprint", text):
        row["peak_footprint_mib"] = mib(m.group(1), 1)
    if m := re.search(r"(\d+)\s+page faults", text):
        row["major_faults"] = m.group(1)
    if m := re.search(r"([0-9.]+) real\s+([0-9.]+) user\s+([0-9.]+) sys", text):
        row["cpu_s"] = f"{float(m.group(2)) + float(m.group(3)):.1f}"
    if m := re.search(r"Maximum resident set size \(kbytes\): (\d+)", text):
        row["peak_rss_mib"] = mib(m.group(1), 1024)
    if m := re.search(r"Major \(requiring I/O\) page faults: (\d+)", text):
        row["major_faults"] = m.group(1)
    user = re.search(r"User time \(seconds\): ([0-9.]+)", text)
    system = re.search(r"System time \(seconds\): ([0-9.]+)", text)
    if user and system:
        row["cpu_s"] = f"{float(user.group(1)) + float(system.group(1)):.1f}"
    return row


def png_pixels(data):
    from PIL import Image
    import numpy as np
    return np.asarray(Image.open(io.BytesIO(data)).convert("RGB"), dtype=np.float64)


def can_diff_images():
    """Why images can't be compared here (Pillow or numpy missing), or None."""
    try:
        import numpy  # noqa: F401
        import PIL  # noqa: F401
    except ImportError as e:
        return f"{e.name} is missing: run with `uv run --with pillow --with numpy scripts/benchmark.py ...`"
    return None


DIFF_FIELDS = ["diff_mean", "diff_rmse", "diff_bias", "diff_coarse"]
COARSE = 8  # pixels a side of the blocks diff_coarse averages


def image_diff(a, b):
    """Two PNGs (bytes), `a` the newer, compared in 8-bit levels: their mean and RMS difference,
    which noise alone makes large at a few samples; the mean signed difference (a change in
    brightness); and the RMS difference of COARSE-pixel block averages, which averages most
    noise away and leaves what changed in the picture."""
    import numpy as np
    x, y = png_pixels(a), png_pixels(b)
    if x.shape != y.shape:
        return {k: "size" for k in DIFF_FIELDS}
    d = x - y
    n = COARSE if min(d.shape[:2]) >= COARSE else 1
    h, w = d.shape[0] // n * n, d.shape[1] // n * n
    blocks = d[:h, :w].reshape(h // n, n, w // n, n, -1).mean(axis=(1, 3))
    return {"diff_mean": f"{np.abs(d).mean():.3f}", "diff_rmse": f"{np.sqrt((d * d).mean()):.3f}",
            "diff_bias": f"{d.mean():.3f}", "diff_coarse": f"{np.sqrt((blocks * blocks).mean()):.3f}"}


def file_hash(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()[:12]


def find_scene(name):
    for f in [f"demo/scenes/{name}.json", f"demo/scenes/{name}.nff", f"demo/{name}.json",
              f"demo/benchmarks/{name}.json", f"demo/reference/{name}.json"]:
        if os.path.exists(os.path.join(ROOT, f)):
            return os.path.join(ROOT, f)
    return None


def scene_name(path):
    return os.path.splitext(os.path.basename(path))[0]


def read_rows(path):
    if not os.path.exists(path):
        return []
    with open(path, newline="") as f:
        return list(csv.DictReader(f))


def append_row(path, row, fields):
    """Append a row; a file whose columns differ is rewritten with the new ones, blank."""
    new = not os.path.exists(path)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    if not new:
        with open(path, newline="") as f:
            header = next(csv.reader(f), [])
        if header != fields:
            rows = read_rows(path)
            with open(path + ".tmp", "w", newline="") as f:
                w = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
                w.writeheader()
                w.writerows(rows)
            os.replace(path + ".tmp", path)
    with open(path, "a", newline="") as f:
        w = csv.DictWriter(f, fieldnames=fields, extrasaction="ignore")
        if new:
            w.writeheader()
        w.writerow(row)


def num(row, key):
    try:
        return float(row[key])
    except (KeyError, ValueError, TypeError):
        return None


def hours(s):
    if s >= 3600:
        return f"{int(s // 3600)}h {int(s % 3600 // 60):02d}m"
    return f"{s / 60:.0f}m" if s >= 120 else f"{s:.0f}s" if s >= 10 else f"{s:.2f}s"


def relative(path):
    path = os.path.abspath(path)
    return os.path.relpath(path, ROOT) if path.startswith(ROOT + os.sep) else path
