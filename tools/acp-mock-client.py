#!/usr/bin/env python3
"""Fake ACP CLI client for manually testing `clawseed acp` (stdlib only)."""

import argparse
import json
import subprocess
import sys


def main() -> int:
    parser = argparse.ArgumentParser(description="Fake ACP client for ClawSeed")
    parser.add_argument("--clawseed", default="./target/debug/clawseed")
    parser.add_argument("--cwd", default=".")
    parser.add_argument("--prompt", help="Optional prompt to send")
    parser.add_argument("--allow", action="store_true", help="Auto-allow permission requests")
    parser.add_argument("--debug", action="store_true", help="Pass --debug to clawseed acp")
    parser.add_argument("--config", help="Path to clawseed.toml (passed as --config)")
    args = parser.parse_args()

    command = [args.clawseed, "acp"]
    if args.config:
        command += ["--config", args.config]
    if args.debug:
        command.append("--debug")
    proc = subprocess.Popen(
        command,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=None,
        text=True,
        bufsize=1,
    )

    def send(message):
        assert proc.stdin is not None
        proc.stdin.write(json.dumps(message) + "\n")
        proc.stdin.flush()

    def read_message():
        assert proc.stdout is not None
        line = proc.stdout.readline()
        if not line:
            raise SystemExit("server closed stdout")
        return json.loads(line)

    def request(request_id, method, params):
        send({"jsonrpc": "2.0", "id": request_id, "method": method, "params": params})
        while True:
            message = read_message()
            if "method" in message and "id" in message:
                # Server-initiated request (e.g. session/request_permission).
                print("SERVER REQUEST:", json.dumps(message, ensure_ascii=False))
                if message["method"] == "session/request_permission":
                    outcome = "allow_once" if args.allow else "reject_once"
                    send({
                        "jsonrpc": "2.0",
                        "id": message["id"],
                        "result": {"outcome": {"outcome": "selected", "optionId": outcome}},
                    })
                continue
            if "method" in message:
                print("NOTIFY:", json.dumps(message, ensure_ascii=False))
                continue
            if message.get("id") == request_id:
                return message

    init = request(1, "initialize", {
        "protocolVersion": 1,
        "clientCapabilities": {"fs": {"readTextFile": False, "writeTextFile": False}, "terminal": False},
        "clientInfo": {"name": "acp-mock-client", "version": "0.1"},
    })
    print("INIT:", json.dumps(init, ensure_ascii=False))

    created = request(2, "session/new", {"cwd": args.cwd, "mcpServers": []})
    print("NEW:", json.dumps(created, ensure_ascii=False))
    session_id = created.get("result", {}).get("sessionId")
    if session_id and args.prompt:
        result = request(3, "session/prompt", {
            "sessionId": session_id,
            "prompt": [{"type": "text", "text": args.prompt}],
        })
        print("PROMPT RESULT:", json.dumps(result, ensure_ascii=False))

    if session_id:
        closed = request(4, "session/close", {"sessionId": session_id})
        print("CLOSE:", json.dumps(closed, ensure_ascii=False))

    if proc.stdin:
        proc.stdin.close()
    try:
        proc.wait(timeout=5)
    except subprocess.TimeoutExpired:
        proc.kill()
    return 0


if __name__ == "__main__":
    sys.exit(main())
