#!/usr/bin/env python3
"""Offline Cargo and overlayfs experiment for an unprivileged Linux user."""

import argparse
import itertools
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
from contextlib import contextmanager


def run(*args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


def emit(label, value):
    print(label, json.dumps(value, separators=(",", ":")), flush=True)


def blocks(*paths):
    output = subprocess.check_output(["du", "-s", "-B1", *paths], text=True)
    return sum(int(line.split()[0]) for line in output.splitlines())


def global_memory():
    fields = ("MemAvailable", "Cached", "Shmem", "SReclaimable")
    data = dict(line.split(":", 1) for line in Path("/proc/meminfo").read_text().splitlines())
    return [int(data[field].split()[0]) for field in fields]


def cgroup_memory(group):
    stats = dict(line.split() for line in (group / "memory.stat").read_text().splitlines())
    return [int((group / "memory.current").read_text()), int(stats["anon"]), int(stats["file"])]


@contextmanager
def isolated_cgroup(high=None):
    """Use a sibling of the current group if its parent already delegates memory."""
    mount = Path("/sys/fs/cgroup")
    membership = next(
        (line[3:] for line in Path("/proc/self/cgroup").read_text().splitlines()
         if line.startswith("0::")),
        None,
    )
    group = None
    if membership and membership != "/":
        original = mount / membership.lstrip("/")
        try:
            group = Path(tempfile.mkdtemp(prefix="toryo-overlay-", dir=original.parent))
            # Preserve the current scope's limits when measuring in a sibling.
            for name in ("memory.max", "memory.swap.max", "memory.high"):
                setting = original / name
                if setting.exists():
                    (group / name).write_text(setting.read_text().strip())
            limit = group / "memory.high"
            if high is not None:
                limit.write_text(str(high))
            readback = limit.read_text().strip()
            if high is not None and readback != str(high):
                raise RuntimeError("memory.high readback differs from requested value")
            (group / "cgroup.procs").write_text(str(os.getpid()))
        except (OSError, RuntimeError) as err:
            if group is not None:
                group.rmdir()
            emit("CGROUP_UNAVAILABLE", {"errno": getattr(err, "errno", None),
                                        "reason": getattr(err, "strerror", None) or str(err)})
            group = None
    else:
        emit("CGROUP_UNAVAILABLE", {"reason": "no non-root cgroup v2 membership"})
    if group is None:
        yield None, None
        return
    try:
        yield group, readback
    finally:
        (original / "cgroup.procs").write_text(str(os.getpid()))
        group.rmdir()


def mount_layer(lower, slot, name, view, mode):
    if mode == "bind":
        run("mount", "-n", "--bind", slot / name, view)
        return
    run("mount", "-n", "-t", "overlay", "overlay", "-o",
        f"lowerdir={lower},upperdir={slot}/{name}.upper,workdir={slot}/{name}.work,userxattr",
        view)


def worker(root, slot, source_mode, target_mode, view_name, edit):
    view = root / view_name
    mount_layer(root / "source", slot, "source", view, source_mode)
    mount_layer(root / "seed-target", slot, "target", view / "target", target_mode)
    if edit:
        main = view / "src/main.rs"
        main.write_text(main.read_text().replace("baseline", edit))
    print("READY", flush=True)
    if sys.stdin.readline() != "build\n":
        return

    start = time.monotonic()
    result = run("cargo", "build", "--offline", "-j", "1", "--message-format=json",
                 cwd=view, capture_output=True, text=True)
    finish = time.monotonic()
    fresh = {}
    for line in result.stdout.splitlines():
        event = json.loads(line)
        if event.get("reason") == "compiler-artifact":
            fresh[event["target"]["name"]] = event["fresh"]
    marker, compiled_path = subprocess.check_output(
        [view / "target/debug/bench-small"], text=True
    ).strip().split(" ", 1)
    if (marker != (edit or "baseline") or set(fresh) != {"bench-small", "bench_dep"}
            or (view_name == "view" and Path(compiled_path).name != view_name)):
        raise RuntimeError("unexpected binary output or Cargo artifacts")
    emit("JOB", [finish, round(finish - start, 4), fresh["bench_dep"], fresh["bench-small"],
                 Path(compiled_path).name])
    # The parent reaps each worker and then inspects the backing directories.
    # All mounts disappear with this private mount namespace, including target.


def prepare_layer(lower, slot, name, kind):
    if kind == "overlay":
        (slot / f"{name}.upper").mkdir()
        (slot / f"{name}.work").mkdir()
    elif kind == "copy":
        run("cp", "-a", "--reflink=never", lower, slot / name)
    else:
        (slot / name).mkdir()


def sample(group, global_peak, group_peak):
    now = global_memory()
    # Minimum available memory and maxima of the other global counters.
    global_peak[:] = [min(global_peak[0], now[0]),
                      *map(max, global_peak[1:], now[1:])]
    if group:
        group_peak[:] = list(map(max, group_peak, cgroup_memory(group)))


def jobs_run(root, slots, source, target, view, edited, env, group):
    workers = []
    try:
        for index, slot in enumerate(slots):
            workers.append(subprocess.Popen(
                ["unshare", "--user", "--map-root-user", "--mount", "--propagation",
                 "private", sys.executable, Path(__file__).resolve(), "worker", root,
                 slot, source, target, view, f"edited-{index}" if edited else ""],
                env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
            ))
        for proc in workers:
            if proc.stdout.readline().strip() != "READY":
                raise RuntimeError("worker failed before build")
        ready = cgroup_memory(group) if group else None
        global_peak = global_memory()
        group_peak = ready.copy() if group else None
        start = time.monotonic()
        for proc in workers:
            proc.stdin.write("build\n")
            proc.stdin.close()
        while any(proc.poll() is None for proc in workers):
            sample(group, global_peak, group_peak)
            time.sleep(0.01)
        sample(group, global_peak, group_peak)
        results = []
        finishes = []
        for proc in workers:
            output = proc.stdout.read().strip()
            if proc.returncode != 0 or not output.startswith("JOB "):
                raise RuntimeError("worker failed during build")
            finish, *job = json.loads(output[4:])
            finishes.append(finish)
            results.append(job)
        wall = round(max(finishes) - start, 4)
        return wall, results, ready, global_peak, group_peak
    finally:
        for proc in workers:
            proc.stdin.close()
        for proc in workers:
            proc.wait()
            proc.stdout.close()


def restore_work_access(slots):
    # Overlayfs can leave its own mode-000 work directory behind.
    for slot in slots:
        for internal in slot.glob("*.work/work"):
            internal.chmod(0o700)


def measure(root, count, source, target, view, edited, env):
    with isolated_cgroup() as (group, _):
        slots = [root / f"job-{i}" for i in range(count)]
        before = global_memory()
        group_before = cgroup_memory(group) if group else None
        try:
            for slot in slots:
                slot.mkdir()
                prepare_layer(root / "source", slot, "source", source)
                prepare_layer(root / "seed-target", slot, "target", target)
            prepared_bytes = blocks(*slots)
            prepared_group = cgroup_memory(group) if group else None
            wall, jobs, ready, global_peak, group_peak = jobs_run(
                root, slots, "overlay" if source == "overlay" else "bind",
                "overlay" if target == "overlay" else "bind", view, edited, env, group,
            )
            after = global_memory()
            group_after = cgroup_memory(group) if group else None
            peak_file = group / "memory.peak" if group else None
            peak_bytes = int(peak_file.read_text()) if peak_file and peak_file.exists() else None
            restore_work_access(slots)
            emit("CASE", [count, source, target, view, edited,
                          [prepared_bytes, blocks(*slots)], wall, jobs,
                          [before, global_peak, after],
                          [group_before, prepared_group, ready, group_peak, group_after, peak_bytes]])
        finally:
            restore_work_access(slots)
            for slot in slots:
                if slot.exists():
                    shutil.rmtree(slot)


def generate(root):
    source = root / "source"
    for path in ("source/src", "source/dep/src", "source/target", "view", "other-view",
                 "home", "cargo-home", "linker-tmp", "seed"):
        (root / path).mkdir(parents=True)
    (source / "Cargo.toml").write_text(
        '[package]\nname="bench-small"\nversion="0.1.0"\nedition="2021"\n'
        '[dependencies]\nbench-dep={path="dep"}\n'
    )
    (source / "dep/Cargo.toml").write_text(
        '[package]\nname="bench-dep"\nversion="0.1.0"\nedition="2021"\n'
    )
    functions = []
    calls = []
    for i in range(1200):
        functions.append(f"#[inline(never)] fn f{i}(x:u64)->u64 "
                         f"{{ x.wrapping_mul({i+1}).rotate_left({i%63+1}) }}")
        calls.append(f"x ^= f{i}(x);")
    (source / "dep/src/lib.rs").write_text(
        "\n".join(functions + ["pub fn value(mut x: u64) -> u64 {"] + calls + ["x", "}"])
    )
    (source / "src/main.rs").write_text(
        'fn main() { std::hint::black_box(bench_dep::value(1)); '
        'println!("baseline {}", env!("CARGO_MANIFEST_DIR")); }\n'
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scratch", default="/var/tmp", type=Path)
    parser.add_argument("--toolchain-bin", required=True, type=Path,
                        help="directory with the real cargo and rustc binaries")
    parser.add_argument("--round", type=int, choices=(1, 2, 3), default=1)
    args = parser.parse_args()
    toolchain = args.toolchain_bin.resolve()
    for name in ("cargo", "rustc"):
        path = toolchain / name
        if not os.access(path, os.X_OK) or path.resolve().name == "rustup":
            parser.error(f"--toolchain-bin must contain a direct {name} executable")
    if any(char in str(args.scratch.resolve()) for char in "%,:\\"):
        parser.error("--scratch must not contain %, comma, colon, or backslash")
    if os.geteuid() == 0:
        parser.error("run as an unprivileged user")

    with isolated_cgroup(high=64 * 1024 * 1024) as (group, high):
        migrated = bool(group and str(os.getpid()) in (group / "cgroup.procs").read_text().split())
        emit("MEMORY_HIGH", [migrated, high])
    with tempfile.TemporaryDirectory(prefix="toryo-overlay-", dir=args.scratch.resolve()) as temp:
        root = Path(temp)
        env = dict(PATH=f"{toolchain}:/usr/bin:/bin", HOME=str(root / "home"),
                   CARGO_HOME=str(root / "cargo-home"), TMPDIR=str(root / "linker-tmp"),
                   CARGO_INCREMENTAL="0", LC_ALL="C")
        generate(root)
        seed = root / "seed"
        prepare_layer(root / "source", seed, "source", "copy")
        prepare_layer(root / "seed-target", seed, "target", "empty")
        _, jobs, *_ = jobs_run(root, [seed], "bind", "bind", "view", False, env, None)
        (seed / "target").rename(root / "seed-target")
        shutil.copy2(seed / "source/Cargo.lock", root / "source/Cargo.lock")
        shutil.rmtree(seed)
        emit("SEED", [args.round, blocks(root / "source"), blocks(root / "seed-target"), jobs])

        cases = [
            (n, source, target, "view", False)
            for n, source in itertools.product((2, 4), ("copy", "overlay"))
            for target in ("empty", source)
        ]
        if args.round == 2:
            cases.reverse()
        elif args.round == 3:
            cases = cases[4:] + cases[:4]
        cases.extend([(2, "overlay", "overlay", "view", True),
                      (1, "overlay", "overlay", "other-view", False)])
        for case in cases:
            measure(root, *case, env)
        if '"baseline {}"' not in (root / "source/src/main.rs").read_text():
            raise RuntimeError("source lower was modified")
    emit("SCRATCH_REMOVED", not root.exists())


if __name__ == "__main__":
    if len(sys.argv) > 1 and sys.argv[1] == "worker":
        _, _, root, slot, source, target, view, edit = sys.argv
        try:
            worker(Path(root), Path(slot), source, target, view, edit)
        except subprocess.CalledProcessError as err:
            print(err.stderr or f"worker command exited {err.returncode}", file=sys.stderr)
            sys.exit(err.returncode)
    else:
        main()
