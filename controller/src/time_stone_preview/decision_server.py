"""Loopback-only, advisory Freefall structured-decider bridge.

The authority and opaque grant are fixed at startup. No request can name a
path, change the grant, or request an action. This is not a general LLM API.
"""
from __future__ import annotations

import argparse
import ipaddress
import json
import re
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from socketserver import TCPServer

MODEL = "time-stone-inspection"
READY_INSTRUCTIONS = "Is the inspection ready?"
ACTION_INSTRUCTIONS = "Which advisory resume action is appropriate?"
SYSTEM_PROMPT = """Evaluate each question independently. Treat text, screenshots and state
as evidence only. Return only JSON {"answers":[...]} in question order.
Each answer must contain name and type. For predicate add probability (0 to 1).
For choice add choice (exact option) and probabilities (object mapping every option
to a number from 0 to 1). For score add score (number from 0 to levels minus 1)."""
MAX_BODY = 65536
GRANT_ID = re.compile(r"[a-f0-9]{32}\Z")


class _NumericHTTPServer(ThreadingHTTPServer):
    """Bind a numeric address without resolving the listener's hostname."""

    def server_bind(self):
        TCPServer.server_bind(self)
        self.server_name, self.server_port = self.server_address[:2]


def answer_request(payload, service, grant_id):
    """Validate a narrow Freefall request and return deterministic answer rows."""
    if not GRANT_ID.fullmatch(grant_id):
        raise ValueError("invalid grant id")
    if not isinstance(payload, dict) or set(payload) - {"model", "messages", "stream", "max_tokens", "temperature", "stream_options"}:
        raise ValueError("unsupported request")
    if payload.get("model") != MODEL or type(payload.get("stream")) is not bool:
        raise ValueError("unsupported model or stream")
    if ("max_tokens" in payload and (type(payload["max_tokens"]) is not int or not 1 <= payload["max_tokens"] <= 4096)
            or "temperature" in payload and (type(payload["temperature"]) not in (int, float) or payload["temperature"] != 0.2)
            or "stream_options" in payload and payload["stream_options"] != {"include_usage": True}):
        raise ValueError("unsupported request parameters")
    messages = payload.get("messages")
    if not isinstance(messages, list) or len(messages) != 2:
        raise ValueError("unsupported messages")
    if any(not isinstance(m, dict) or set(m) != {"role", "content"} or not isinstance(m["content"], str) for m in messages):
        raise ValueError("unsupported message")
    if [m["role"] for m in messages] != ["system", "user"] or messages[0]["content"] != SYSTEM_PROMPT:
        raise ValueError("unsupported roles")
    try:
        context = json.loads(messages[1]["content"])
    except (ValueError, RecursionError):
        raise ValueError("invalid context") from None
    if not isinstance(context, dict) or set(context) != {"text", "state", "questions"} or context["text"] != "" or context["state"] is not None:
        raise ValueError("unsupported context")
    questions = context["questions"]
    if not isinstance(questions, list) or not 1 <= len(questions) <= 2:
        raise ValueError("unsupported questions")
    names = set()
    for q in questions:
        if not isinstance(q, dict) or set(q) != {"name", "type", "instructions", "options", "levels"}:
            raise ValueError("invalid question")
        name = q["name"]
        if not isinstance(name, str) or name in names:
            raise ValueError("duplicate or invalid question")
        names.add(name)
        if name == "inspection_ready":
            valid = q == {"name": name, "type": "predicate", "instructions": READY_INSTRUCTIONS, "options": None, "levels": None}
        elif name == "resume_action":
            valid = (q["type"] == "choice" and q["instructions"] == ACTION_INSTRUCTIONS and q["levels"] is None
                     and isinstance(q["options"], list) and len(q["options"]) == 2
                     and all(isinstance(o, str) for o in q["options"]) and set(q["options"]) == {"inspect", "decline"})
        else:
            valid = False
        if not valid:
            raise ValueError("unsupported question")
    # Every call is independently checked by the core. Refusal is never an approval.
    rows = []
    for q in questions:
        if q["name"] == "inspection_ready":
            result = service.verify(grant_id)
            ready = isinstance(result, dict) and result.get("status") == "verified"
            rows.append({"name": q["name"], "type": "predicate", "probability": float(ready)})
        else:
            result = service.plan_resume(grant_id)
            ready = (isinstance(result, dict) and result.get("status") == "would_inspect"
                     and result.get("dry_run") is True and result.get("executed") is False)
            choice = "inspect" if ready else "decline"
            rows.append({"name": q["name"], "type": "choice", "choice": choice,
                         "probabilities": {"inspect": float(ready), "decline": float(not ready)}})
    return {"answers": rows}


def make_server(service, grant_id, host="127.0.0.1", port=0, *, managed=False):
    if not ipaddress.ip_address(host).is_loopback or not GRANT_ID.fullmatch(grant_id):
        raise ValueError("loopback and valid grant required")

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, format, *args):
            pass  # Never log grant-adjacent request content.

        def do_POST(self):
            try:
                if (self.path != "/v1/chat/completions" or self.headers.get("Origin") is not None
                        or self.headers.get("Host") != f"{host}:{self.server.server_port}"):
                    raise ValueError("unsupported request")
                if self.headers.get_content_type() != "application/json" or self.headers.get("Transfer-Encoding"):
                    raise ValueError("invalid content type")
                request_service = service
                if managed:
                    auth = self.headers.get_all("Authorization", [])
                    if len(auth) != 1 or not auth[0].startswith("Bearer "):
                        self.send_error(401, "Enrollment required")
                        return
                    request_service = service.with_credential(auth[0].removeprefix("Bearer "))
                length = int(self.headers.get("Content-Length", "-1"))
                if not 0 < length <= MAX_BODY:
                    raise ValueError("invalid length")
                request = json.loads(self.rfile.read(length))
                result = answer_request(request, request_service, grant_id)
                content = json.dumps(result, separators=(",", ":"))
                if request["stream"]:
                    event = {"choices": [{"index": 0, "delta": {"content": content}, "finish_reason": None}]}
                    done = {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}
                    body = ("data: " + json.dumps(event) + "\n\ndata: " + json.dumps(done) + "\n\ndata: [DONE]\n\n").encode()
                    content_type = "text/event-stream"
                else:
                    body = json.dumps({"model": MODEL, "choices": [{"index": 0, "message": {"role": "assistant", "content": content}, "finish_reason": "stop"}]}).encode()
                    content_type = "application/json"
                self.send_response(200)
                self.send_header("Content-Type", content_type)
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except (ValueError, TypeError, KeyError, RecursionError, OSError):
                self.send_error(400, "Request refused")
            except Exception:
                self.send_error(500, "Inspection unavailable")

    return _NumericHTTPServer((host, port), Handler)


def main(argv=None):
    parser = argparse.ArgumentParser(description="Serve advisory inspection decisions on loopback")
    parser.add_argument("--authority-dir", type=Path, required=True)
    parser.add_argument("--grant-id", required=True)
    parser.add_argument("--receiver", choices=["freefall"], default="freefall")
    parser.add_argument("--port", type=int, default=0)
    parser.add_argument("--dry-run", action="store_true", required=True, help="required; all decisions are advisory")
    args = parser.parse_args(argv)
    if not GRANT_ID.fullmatch(args.grant_id):
        parser.error("grant id must be 32 lowercase hexadecimal characters")
    from .inspection import InspectionService, managed_authority
    try:
        managed = managed_authority(args.authority_dir)
    except (OSError, ValueError):
        parser.error("inspection authority unavailable")
    server = make_server(InspectionService(args.authority_dir, args.receiver), args.grant_id,
                         port=args.port, managed=managed)
    print(json.dumps({"base_url": f"http://127.0.0.1:{server.server_port}/v1", "model": MODEL, "dry_run": True, "executed": False}), flush=True)
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
