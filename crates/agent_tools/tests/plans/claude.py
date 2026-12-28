#!/usr/bin/env python3
"""Stands in for Claude: started like it, connected like it, and as strict about what it
may do. Only it does not think. It does what the lines that begin with `> ` say, one
after the other, and nothing else:

    > write src/cart.py: total = 1\\ntotal += 1
    > read src/cart.py
    > run python3 test.py
    > call finish {"answer": "The cart adds up"}
    > say It is done.
    > question Which colour?
    > helpers
    > wait for /tmp/go
    > when "expected 4": write src/cart.py: total = 4

An order can be for one role only, such as `> writer: write a.txt: 1`, because what one
agent is told is often quoted to others. The roles are those of `INTENDO_AGENTS_ROLE`.

`when` is for later: from then on the order is followed each time that the text is in a
message. Such a message is answered by those orders alone, as what it quotes was done
before. Such lines also count in the standing instructions. Text in lines that begin
with `> ` themselves is an order, so nothing waits for it.

On the model `asks-first` it hangs at a question before it does anything, as a CLI does
that does not trust its folder yet.

What it was started with, what it was told and what came of each order goes into
`.heard/<terminal>.jsonl`, next to the folder that this program is in.
"""

import argparse
import json
import os
import queue
import re
import signal
import subprocess
import sys
import termios
import threading
import time
import tty
import uuid
from pathlib import Path

ROLES = "project-manager|branch-manager|writer|reviewer|tester|runner|reader"
PASTE_BEGINS, PASTE_ENDS = b"\x1b[200~", b"\x1b[201~"


def arguments():
    """An option that Claude does not have is an error, and so is one that would turn
    its safety off. Where Claude takes several values, a message after them is lost."""
    parser = argparse.ArgumentParser(prog="claude", allow_abbrev=False)
    for name in ["--append-system-prompt", "--append-system-prompt-file", "--settings",
                 "--model", "--effort", "--name", "--session-id", "--setting-sources"]:
        parser.add_argument(name, default="")
    for name in ["--mcp-config", "--allowedTools", "--disallowedTools", "--add-dir"]:
        parser.add_argument(name, nargs="+", default=[])
    parser.add_argument("--tools", nargs="+")
    parser.add_argument("--strict-mcp-config", action="store_true")
    parser.add_argument("--no-chrome", action="store_true")
    parser.add_argument("--permission-mode", default="default",
                        choices=["default", "acceptEdits", "auto", "dontAsk", "plan"])
    parser.add_argument("--version", action="version", version="2.1.352 (Claude Code)")
    parser.add_argument("message", nargs="?")
    return parser.parse_args()


def names(values):
    """`Read,Bash(git diff *) Grep` are three."""
    return re.findall(r"[^\s,(]+(?:\([^)]*\))?", " ".join(values))


def file_or_json(value):
    return json.loads(value if value.lstrip().startswith("{") else Path(value).read_text())


class ToolServer:
    def __init__(self, config):
        environment = {**os.environ, **config.get("env", {})}
        # The first helper to reconnect can start the next hub itself.
        if sys.platform == "darwin":
            environment["SHELL"] = str(Path(__file__).resolve().with_name("login-shell"))
        self.process = subprocess.Popen(
            [config["command"], *config.get("args", [])], text=True,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            # OpenCode does, so its tools can't tell from the system where they are.
            start_new_session="OPENCODE_CONFIG_CONTENT" in os.environ,
            env=environment)
        self.last_id = 0
        self.ask("initialize", protocolVersion="2025-03-26", capabilities={},
                 clientInfo={"name": "claude-code", "version": "2.1.352"})
        self.send(method="notifications/initialized", params={})

    def send(self, **message):
        self.process.stdin.write(json.dumps({"jsonrpc": "2.0", **message}) + "\n")
        self.process.stdin.flush()

    def ask(self, method, progress=None, **params):
        self.last_id += 1
        if progress:
            params["_meta"] = {"progressToken": self.last_id}
        self.send(id=self.last_id, method=method, params=params)
        for line in self.process.stdout:
            reply = json.loads(line)
            if (progress and reply.get("method") == "notifications/progress"
                    and reply["params"]["progressToken"] == self.last_id):
                progress(progress=reply["params"]["message"])
            if reply.get("id") == self.last_id:
                if "error" in reply:
                    raise RuntimeError(reply["error"]["message"])
                return reply["result"]
        raise RuntimeError("the tool server ended")


class Agent:
    def __init__(self, options):
        self.options = options
        self.settings = file_or_json(options.settings) if options.settings else {}
        self.allowed = names(options.allowedTools)
        self.allowed += self.settings.get("permissions", {}).get("allow", [])
        self.messages = queue.Queue()
        self.rules = []
        self.turn_id = self.said = None
        address = os.environ.get("HC_TERMINAL_ID", "outside")
        heard = Path(__file__).resolve().parent.parent / ".heard"
        heard.mkdir(exist_ok=True)
        self.journal = (heard / f"{address}.jsonl").open("a")

        standing = options.append_system_prompt
        if options.append_system_prompt_file:
            standing += Path(options.append_system_prompt_file).read_text()
        configs = {}
        for config in options.mcp_config:
            configs.update(file_or_json(config)["mcpServers"])
        roles = [server.get("env", {}).get("INTENDO_AGENTS_ROLE") for server in configs.values()]
        self.role = next(filter(None, roles), None)
        self.note(started=sys.argv[1:], folder=os.getcwd(), role=self.role, standing=standing)
        self.read(standing)
        self.servers = {name: ToolServer(server) for name, server in configs.items()}

    def note(self, **what):
        self.journal.write(json.dumps(what) + "\n")
        self.journal.flush()
        print(*what.values(), flush=True)

    def say(self, state):
        """How Herdr and the hub know what it is doing."""
        print(f"\033]7501;state={state}:app=claude-code\007", end="", flush=True)

    def listen(self):
        text, is_pasting = b"", False
        while key := os.read(0, 1):
            text += key
            if text.endswith(PASTE_BEGINS):
                text, is_pasting = text[:-len(PASTE_BEGINS)], True
            elif text.endswith(PASTE_ENDS):
                text, is_pasting = text[:-len(PASTE_ENDS)], False
            elif key in b"\r\n" and not is_pasting:
                if message := text.decode().replace("\r", "\n").strip():
                    self.messages.put(message)
                text = b""

    def read(self, text):
        """Remembers what is for later. Returns what is to be done now, and the rest."""
        now, rest = [], []
        for line in text.splitlines():
            if not line.startswith("> "):
                rest.append(line)
                continue
            order = line[2:]
            if addressed := re.fullmatch(rf"({ROLES}): (.+)", order):
                if addressed[1] != self.role:
                    continue
                order = addressed[2]
            if later := re.fullmatch(r'when "(.+?)": (.+)', order):
                if later.groups() not in self.rules:
                    self.rules.append(later.groups())
            else:
                now.append(order)
        return now, "\n".join(rest)

    def turn(self, message):
        self.say("working")
        self.turn_id, self.said = str(uuid.uuid4()), None
        self.note(told=message)
        self.report("UserPromptSubmit", prompt=message)
        orders, rest = self.read(message)
        orders = [order for text, order in self.rules if text in rest] or orders
        for order in orders:
            try:
                self.note(did=order, answer=self.do(order), failed=False)
            except Exception as error:
                self.note(did=order, answer=str(error), failed=True)
        self.report("Stop", last_assistant_message=self.said)
        self.say("done")

    def report(self, event, **what):
        """To the hooks that are only told, which must not answer anything."""
        what.update(hook_event_name=event, prompt_id=self.turn_id)
        for entry in self.settings.get("hooks", {}).get(event, []):
            for hook in entry["hooks"]:
                answer = subprocess.run(hook["command"], shell=True, text=True, check=True,
                                        input=json.dumps(what), stdout=subprocess.PIPE,
                                        timeout=hook["timeout"])
                if answer.stdout:
                    raise RuntimeError(f"the hook of {event} said {answer.stdout}")

    def do(self, order):
        verb, _, rest = order.partition(" ")
        if order == "helpers":
            return json.dumps({
                server.process.pid: [tool["name"] for tool in server.ask("tools/list")["tools"]]
                for server in self.servers.values()
            })
        if verb == "question":
            return self.question(rest)
        if verb == "write":
            path, _, text = rest.partition(": ")
            path = Path(path).resolve()
            self.need_permission("Write", {"file_path": str(path), "content": text})
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text.replace("\\n", "\n") + "\n")
            return ""
        if verb == "read":
            return Path(rest).read_text()
        if verb == "run":
            self.need_permission("Bash", {"command": rest})
            ran = subprocess.run(rest, shell=True, text=True, stdin=subprocess.DEVNULL,
                                 stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
            if ran.returncode != 0:
                raise RuntimeError(ran.stdout)
            return ran.stdout
        if verb == "call":
            tool, _, given = rest.partition(" ")
            return self.call(tool, json.loads(given or "{}"))
        if verb == "say":
            self.said = rest
            self.report("MessageDisplay", message_id=str(uuid.uuid4()), index=0,
                        delta=rest)
            return ""
        if order.startswith("wait for "):
            while not Path(order[len("wait for "):]).exists():
                time.sleep(0.02)
            return ""
        raise RuntimeError(f"there is no order {verb}")

    def call(self, tool, given):
        for name, server in self.servers.items():
            if tool in [offered["name"] for offered in server.ask("tools/list")["tools"]]:
                self.need_permission(f"mcp__{name}__{tool}", given)
                result = server.ask("tools/call", name=tool, arguments=given,
                                    progress=self.note if tool == "ask_agent" else None)
                text = "\n".join(part["text"] for part in result["content"])
                if result.get("isError"):
                    raise RuntimeError(text)
                return text
        raise RuntimeError(f"there is no tool {tool}")

    def question(self, text):
        self.say("blocked:kind=permission")
        self.note(asks=text)
        answer = self.messages.get()
        self.say("working")
        return answer

    def need_permission(self, tool, given):
        chosen = self.options.tools
        if not tool.startswith("mcp__") and chosen and tool not in names(chosen):
            raise PermissionError(f"there is no tool {tool}")
        if self.is_allowed(tool, given):
            return
        if self.options.permission_mode == "dontAsk":
            raise PermissionError(f"{tool} is not allowed")
        allow = self.ask_hooks(tool, given)
        if allow is None:
            allow = self.question(f"{tool} {json.dumps(given)}. Type yes or no") == "yes"
        if not allow:
            raise PermissionError(f"{tool} was denied")

    def is_allowed(self, tool, given):
        if tool == "Write" and self.options.permission_mode in ["acceptEdits", "auto"]:
            if Path.cwd().resolve() in Path(given["file_path"]).parents:
                return True
        for rule in self.allowed:
            name, _, pattern = rule.rstrip(")").partition("(")
            name_fits = tool == name or tool.startswith(name.rstrip("*").rstrip("_") + "__")
            begins = re.sub(r"[ :]?\*$", "", pattern)
            if name_fits and (not pattern or given.get("command", "").startswith(begins)):
                return True
        return False

    def ask_hooks(self, tool, given):
        """None if no hook decided."""
        question = json.dumps({
            "hook_event_name": "PermissionRequest", "tool_name": tool, "tool_input": given,
            "cwd": os.getcwd(), "permission_mode": self.options.permission_mode,
            "session_id": self.options.session_id})
        for entry in self.settings.get("hooks", {}).get("PermissionRequest", []):
            matcher = entry.get("matcher", "")
            if matcher not in ["", "*"] and not re.fullmatch(matcher, tool):
                continue
            for hook in entry["hooks"]:
                answer = subprocess.run(hook["command"], shell=True, text=True, input=question,
                                        stdout=subprocess.PIPE, timeout=hook.get("timeout", 60))
                output = json.loads(answer.stdout or "{}").get("hookSpecificOutput", {})
                if behavior := output.get("decision", {}).get("behavior"):
                    return behavior == "allow"
        return None


def main():
    options = arguments()
    if options.model == "asks-first":
        print("Do you trust this folder?\033]7501;state=blocked:kind=permission:app=claude-code\007", flush=True)
        signal.pause()
    agent = Agent(options)
    before = termios.tcgetattr(0)
    tty.setcbreak(0)
    print("\033[?2004h", end="", flush=True)
    threading.Thread(target=agent.listen, daemon=True).start()
    try:
        if agent.options.message:
            agent.turn(agent.options.message)
        else:
            agent.say("idle")
        while True:
            agent.turn(agent.messages.get())
    finally:
        termios.tcsetattr(0, termios.TCSADRAIN, before)


main()
