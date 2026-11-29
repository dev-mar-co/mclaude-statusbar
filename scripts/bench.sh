#!/bin/sh
# NFR-7: measures the release binary against a synthetic 50k-message history and fails
# when a target is missed. Latency includes process spawn, shown separately as a baseline.
set -eu
cd "$(dirname "$0")/.."
rustc --edition 2024 -O -o target/release/rsswrap scripts/rsswrap.rs
exec python3 -I - "$PWD/target/release/mclaude-statusbar" "$PWD/target/release/rsswrap" <<'PY'
import datetime, json, os, pathlib, shutil, statistics, subprocess, sys, tempfile, time

BIN, RSSWRAP = sys.argv[1], sys.argv[2]
MESSAGES, FILES, RUNS = 50_000, 20, 300
TARGET_P95_MS, TARGET_RSS_KIB, TARGET_BYTES = 5.0, 8 * 1024, 2 * 1024 * 1024

home = pathlib.Path(tempfile.mkdtemp(prefix="mclaude-bench-"))
env = {"HOME": str(home), "TZ": "UTC"}
projects = home / ".claude/projects/p"
projects.mkdir(parents=True)
now = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%S.000Z")

def line(i):
    return json.dumps({
        "type": "assistant", "sessionId": f"s{i % FILES}", "timestamp": now,
        "message": {"id": f"msg_{i}", "model": "claude-opus-5-5",
                    "content": [{"type": "text", "text": "x" * 200}],
                    "usage": {"input_tokens": 3, "output_tokens": 500,
                              "cache_read_input_tokens": 100000, "cache_creation_input_tokens": 700}},
    }) + "\n"

for f in range(FILES):
    with open(projects / f"s{f}.jsonl", "w") as out:
        out.writelines(line(i) for i in range(f, MESSAGES, FILES))

transcript = projects / "s0.jsonl"
stdin_path = home / "stdin.json"
stdin_path.write_text(json.dumps({"session_id": "s0", "transcript_path": str(transcript),
                                  "model": {"display_name": "Opus 5.5"}}))

def spawn(argv):
    """Runs argv once. Returns wall ms, rusage and stdout."""
    fd = os.open(stdin_path, os.O_RDONLY)
    read_end, write_end = os.pipe()
    actions = [(os.POSIX_SPAWN_DUP2, fd, 0), (os.POSIX_SPAWN_DUP2, write_end, 1)]
    start = time.perf_counter()
    pid = os.posix_spawn(argv[0], argv, env, file_actions=actions)
    _, _, usage = os.wait4(pid, 0)
    elapsed = (time.perf_counter() - start) * 1000
    os.close(fd); os.close(write_end)
    output = os.read(read_end, 4096).decode(); os.close(read_end)
    return elapsed, usage, output

def peak_rss_kib(program, before=None, runs=20):
    peaks = []
    for i in range(runs):
        if before: before(i)
        with open(stdin_path) as stdin:
            out = subprocess.run([RSSWRAP, program], stdin=stdin, env=env, capture_output=True, text=True, check=True)
        peaks.append(int(out.stdout))
    return max(peaks)

def measure(argv, runs, before=None):
    times, cpu = [], []
    for i in range(runs):
        if before: before(i)
        elapsed, usage, _ = spawn(argv)
        times.append(elapsed); cpu.append((usage.ru_utime + usage.ru_stime) * 1000)
    times.sort()
    return {"p50": statistics.median(times), "p95": times[int(len(times) * 0.95)],
            "rss": peak_rss_kib(argv[0], before), "cpu": statistics.mean(cpu)}

def show(name, m):
    print(f"{name:<34} p50 {m['p50']:6.2f} ms  p95 {m['p95']:6.2f} ms  cpu {m['cpu']:5.2f} ms  rss {m['rss'] / 1024:5.2f} MiB")

try:
    size = os.path.getsize(BIN)
    runs_to_converge, start = 0, time.perf_counter()
    while True:
        runs_to_converge += 1
        _, _, out = spawn([BIN])
        if "…" not in out:
            break
    print(f"primeira leitura: {runs_to_converge} execucoes, {time.perf_counter() - start:.2f} s ({MESSAGES} mensagens)")
    print(f"resultado: {out.strip()}")
    state = os.path.getsize(home / ".cache/mclaude-statusbar/state.bin")
    print(f"estado: {state / 1024 / 1024:.2f} MiB  binario: {size / 1024:.0f} KiB")

    baseline = measure(["/bin/true"], RUNS)
    show("baseline (/bin/true)", baseline)
    hot = measure([BIN], RUNS)
    show("cache quente, nada novo", hot)

    counter = [MESSAGES]
    def append(_):
        counter[0] += 1
        with open(transcript, "a") as out:
            out.write(line(counter[0]))
    show("mensagem nova (grava estado)", measure([BIN], 100, append))

    failures = []
    if hot["p95"] > TARGET_P95_MS: failures.append(f"p95 {hot['p95']:.2f} ms > {TARGET_P95_MS} ms")
    if hot["rss"] > TARGET_RSS_KIB: failures.append(f"rss {hot['rss']} KiB > {TARGET_RSS_KIB} KiB")
    if size > TARGET_BYTES: failures.append(f"binario {size} bytes > {TARGET_BYTES} bytes")
    if failures:
        print("FALHOU: " + "; ".join(failures))
        sys.exit(1)
    print("NFR-7: metas atingidas")
finally:
    shutil.rmtree(home, ignore_errors=True)
PY
