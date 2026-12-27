#!/usr/bin/env python3
"""Stands in for OpenCode: the one that stands in for Claude, started with what the line
for OpenCode says. It may do everything, so that whatever is refused is refused by the
lock that Intendo puts on it."""

import json
import os
import sys
import time
from pathlib import Path


def used():
    """What it says when it is asked for the answers in a conversation."""
    tokens = {"input": 100, "output": 10, "reasoning": 0, "cache": {"read": 0, "write": 0}}
    answer = {"time": {"created": int(time.time() * 1000)}, "tokens": tokens}
    print(json.dumps({"data": [answer], "cursor": {}}))


def become_the_other(arguments):
    settings = json.loads(os.environ["OPENCODE_CONFIG_CONTENT"])
    server = settings["mcp"]["servers"]["intendo"]
    command, *more = server["command"]
    server = {"command": command, "args": more, "env": server["environment"]}
    claude = str(Path(__file__).with_name("claude"))
    line = [claude, "--mcp-config", json.dumps({"mcpServers": {"intendo": server}}),
            "--allowedTools", "Write,Bash,mcp__intendo__*"]
    if "instructions" in settings:
        line += ["--append-system-prompt-file", settings["instructions"][0]]
    if "--prompt" in arguments:
        line.append(arguments[arguments.index("--prompt") + 1])
    os.execv(claude, line)


if sys.argv[1] == "api":
    used()
elif sys.argv[1] == "--standalone":
    become_the_other(sys.argv[2:])
else:
    sys.exit(1)
