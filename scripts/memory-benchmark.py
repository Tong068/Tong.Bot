#!/usr/bin/env python3
"""Linux RSS/PSS sampler for memory_accounts (excludes its synthetic peer).

python3 scripts/memory-benchmark.py /path/to/memory_accounts output.json 100 20 65536 random
Build on the test server first. The executable asserts complete, ordered OneBot
delivery and committed history. No real account configuration is read.
"""
import json
import pathlib
import os
import signal
import subprocess
import sys
import time


def main():
    binary, output, *args = sys.argv[1:]
    destination = pathlib.Path(output)
    log_path = destination.with_suffix(".log")
    samples = []
    started = time.monotonic()
    deadline = float(os.environ.get("MEMORY_BENCHMARK_TIMEOUT", "240"))
    with log_path.open("w", encoding="utf-8") as log:
        process = subprocess.Popen([binary, *args], stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
        def terminated(_signum, _frame):
            raise InterruptedError("benchmark interrupted")
        signal.signal(signal.SIGTERM, terminated)
        try:
            while process.poll() is None:
                try:
                    memory = {}
                    for line in pathlib.Path(f"/proc/{process.pid}/smaps_rollup").read_text().splitlines():
                        name, _, value = line.partition(":")
                        if name in ("Rss", "Pss", "Anonymous", "Swap"):
                            memory[name + "_KiB"] = int(value.split()[0])
                    if memory:
                        memory["open_fds"] = len(list(pathlib.Path(f"/proc/{process.pid}/fd").iterdir()))
                        samples.append({"elapsed_ms": round((time.monotonic() - started) * 1000), **memory})
                except (FileNotFoundError, ProcessLookupError):
                    pass
                time.sleep(0.025)
                if time.monotonic() - started > deadline:
                    raise TimeoutError(f"benchmark exceeded {deadline} seconds")
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(process.pid, signal.SIGKILL)
            process.wait()
    stages = []
    for line in log_path.read_text(encoding="utf-8").splitlines():
        try:
            stages.append(json.loads(line))
        except json.JSONDecodeError:
            pass
    result = {
        "binary": str(pathlib.Path(binary).resolve()), "args": args,
        "exit_code": process.returncode,
        "peak_Rss_KiB": max((s["Rss_KiB"] for s in samples), default=0),
        "peak_Pss_KiB": max((s["Pss_KiB"] for s in samples), default=0),
        "peak_Swap_KiB": max((s["Swap_KiB"] for s in samples), default=0),
        "peak_open_fds": max((s["open_fds"] for s in samples), default=0),
        "stages": stages, "samples": samples,
    }
    destination.write_text(json.dumps(result, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({k: v for k, v in result.items() if k != "samples"}))
    assert process.returncode == 0, f"benchmark failed: {log_path}"
    assert any(s.get("stage") == "verified" for s in stages), "missing delivery verification"


if __name__ == "__main__":
    main()
