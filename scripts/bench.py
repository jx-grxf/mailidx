#!/usr/bin/env python3
"""Times mailidx through MCP on a folder made by fake-mailbox.py.

usage: bench.py <mailidx binary> <folder> [rounds]
"""
import json
import os
import re
import statistics
import subprocess
import sys
import time
from pathlib import Path

binary, root = sys.argv[1], Path(sys.argv[2]).resolve()
rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 30
index, config = root / "index.sqlite", root / "config.toml"
config.write_text("update_check = false\n")
env = {**os.environ, "MAILIDX_MAIL_DIR": str(root), "MAILIDX_INDEX": str(index), "MAILIDX_CONFIG": str(config)}

for f in root.glob("index.sqlite*"):
    f.unlink()
t = time.perf_counter()
subprocess.run([binary, "index", "--rebuild"], env=env, check=True, capture_output=True)
print(f"{'full index build':<34}{time.perf_counter() - t:8.2f} s   {index.stat().st_size / 1e6:.0f} MB")

t = time.perf_counter()
p = subprocess.Popen([binary], env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True)
seq = 0


def rpc(method, params):
    global seq
    seq += 1
    p.stdin.write(json.dumps({"jsonrpc": "2.0", "id": seq, "method": method, "params": params}) + "\n")
    p.stdin.flush()
    while True:
        line = json.loads(p.stdout.readline())
        if line.get("id") == seq:
            return line


rpc("initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "bench", "version": "1"}})
print(f"{'server start':<34}{(time.perf_counter() - t) * 1000:8.1f} ms")
p.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
p.stdin.flush()


def call(name, **args):
    r = rpc("tools/call", {"name": name, "arguments": args})
    text = r.get("result", {}).get("content", [{}])[0].get("text", str(r))
    if "error" in r or r["result"].get("isError"):
        sys.exit(f"{name} failed: {text}")
    return text


words = re.findall(r"[a-z]{4,}", json.loads(call("get_message", id=4242))["body"])
hits = {w: json.loads(call("search", query=w, limit=1))["total"] for w in set(words)}
common, rare = max(hits, key=hits.get), min(hits, key=hits.get)
print(f"\n{'':<34}{'median':>8}   {'95 %':>8}")
for label, name, args in [
    ("inbox, newest 25", "list_messages", {}),
    ("Gmail inbox, newest 25", "list_messages", {"mailbox": "5"}),
    (f"search, {hits[rare]:,} hits", "search", {"query": rare}),
    (f"search, {hits[common]:,} hits", "search", {"query": common}),
    ("search, two words", "search", {"query": f"{words[0]} {words[1]}"}),
    ("search, word + sender + unread", "search", {"query": common, "from": "example", "unread": True}),
    ("search, no match", "search", {"query": "zzqqxxyy"}),
    ("read one message", "get_message", {"id": 4242}),
    ("whole thread", "get_thread", {"id": 4242}),
    ("mailboxes with counts", "mailboxes", {}),
    ("overview", "overview", {}),
    ("statistics, 30 days", "stats", {}),
    ("who needs a reply", "triage", {"mode": "needs_reply"}),
    ("contacts", "contacts", {"query": "ka"}),
    ("newsletters", "unsubscribe", {"action": "list"}),
]:
    times = []
    for _ in range(rounds):
        t = time.perf_counter()
        call(name, **args)
        times.append((time.perf_counter() - t) * 1000)
    print(f"{label:<34}{statistics.median(times):8.1f}   {sorted(times)[int(len(times) * 0.95)]:8.1f} ms")
rss = subprocess.run(["ps", "-o", "rss=", "-p", str(p.pid)], capture_output=True, text=True).stdout
print(f"\n{'memory':<34}{int(rss) / 1024:8.0f} MB")
p.stdin.close()
p.wait(10)
