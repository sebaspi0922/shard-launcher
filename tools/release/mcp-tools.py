#!/usr/bin/env python3
"""Prints the tools of an MCP server over stdio, one name per line.

    tools/release/mcp-tools.py shard mcp
    tools/release/mcp-tools.py docker run -i --rm shard-mcp

Fails if the server does not answer in 60 s or lists nothing. The server's version goes to
stderr.
"""
import json
import subprocess
import sys
import threading

p = subprocess.Popen(sys.argv[1:], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)
watchdog = threading.Timer(60, p.kill)
watchdog.start()


def send(message):
    p.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
    p.stdin.flush()


def call(id, method, params):
    send({"id": id, "method": method, "params": params})
    for line in p.stdout:
        answer = json.loads(line)
        if answer.get("id") == id:
            return answer["result"]
    sys.exit(f"the server closed without answering {method}")


client = {"name": "shard-release-check", "version": "1"}
hello = call(1, "initialize", {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": client})
print(hello["serverInfo"], file=sys.stderr)
send({"method": "notifications/initialized"})
tools = call(2, "tools/list", {})["tools"]
p.stdin.close()
p.wait()
watchdog.cancel()
if not tools:
    sys.exit("the server lists no tools")
print("\n".join(sorted(t["name"] for t in tools)))
