"""Read-only MCP stdio bridge for the local inspection authority.

Launch with ``python -m time_stone_preview.mcp_server --authority-dir PATH``.
The authority and receiver are configured by the operator, never by a tool call.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import sys
from typing import Any

_PROTOCOL = "2025-06-18"
_TOOLS = [
    {"name": name, "description": description,
     "inputSchema": {"type": "object", "properties": {"grant_id": {"type": "string", "minLength": 1}},
                     "required": ["grant_id"], "additionalProperties": False},
     "annotations": {"readOnlyHint": True, "destructiveHint": False, "openWorldHint": False}}
    for name, description in (
        ("verify", "Verify an inspection grant for the Hermes receiver."),
        ("plan_resume", "Plan a dry-run inspection for the Hermes receiver; never execute it."),
    )
]


def _error(request_id: Any, code: int, message: str) -> dict:
    return {"jsonrpc": "2.0", "id": request_id, "error": {"code": code, "message": message}}


def handle(message: Any, service: Any) -> dict | None:
    """Handle one JSON-RPC message without changing the authority configuration."""
    if not isinstance(message, dict):
        return _error(None, -32600, "Invalid Request")
    request_id = message.get("id")
    valid_id = request_id is None or (isinstance(request_id, (str, int)) and not isinstance(request_id, bool))
    if message.get("jsonrpc") != "2.0" or not isinstance(message.get("method"), str) or not valid_id:
        return _error(None, -32600, "Invalid Request")
    # Notifications never receive a response or trigger a tool call.
    if "id" not in message:
        return None
    method = message["method"]
    params = message.get("params", {})
    if not isinstance(params, dict):
        return _error(request_id, -32602, "Invalid params")
    if method == "initialize":
        version = params.get("protocolVersion")
        if not isinstance(version, str):
            return _error(request_id, -32602, "Invalid params")
        result = {"protocolVersion": _PROTOCOL, "capabilities": {"tools": {}},
                  "serverInfo": {"name": "time-stone-inspection", "version": "1.0.0"}}
    elif method == "ping":
        result = {}
    elif method == "tools/list":
        result = {"tools": _TOOLS}
    elif method == "tools/call":
        name, args = params.get("name"), params.get("arguments", {})
        if name not in ("verify", "plan_resume") or not isinstance(args, dict) or set(args) != {"grant_id"}:
            return _error(request_id, -32602, "Invalid tool or arguments")
        grant_id = args["grant_id"]
        if not isinstance(grant_id, str) or not grant_id:
            return _error(request_id, -32602, "Invalid tool or arguments")
        try:
            outcome = getattr(service, name)(grant_id)
            if not isinstance(outcome, dict):
                raise ValueError("invalid service result")
            result = {"content": [{"type": "text", "text": json.dumps(outcome, ensure_ascii=True)}], "isError": False}
        except Exception:
            # Avoid leaking local paths, records, or exception details over the wire.
            result = {"content": [{"type": "text", "text": '{"status":"refused"}'}], "isError": True}
    else:
        return _error(request_id, -32601, "Method not found")
    return {"jsonrpc": "2.0", "id": request_id, "result": result}


def serve(service: Any) -> None:
    for line in sys.stdin:
        try:
            message = json.loads(line)
        except (ValueError, UnicodeError):
            response = _error(None, -32700, "Parse error")
        else:
            response = handle(message, service)
        if response is not None:
            print(json.dumps(response, ensure_ascii=True, separators=(",", ":")), flush=True)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--authority-dir", required=True, type=Path)
    parser.add_argument("--credential-file", type=Path)
    args = parser.parse_args()
    if not args.authority_dir.is_dir():
        parser.error("authority directory must already exist")
    from .enrollment import read_credential
    from .inspection import InspectionService, managed_authority
    try:
        managed = managed_authority(args.authority_dir)
        if managed != (args.credential_file is not None):
            parser.error("a managed authority requires its enrolled credential file")
        credential = read_credential(args.credential_file) if managed else None
    except (OSError, ValueError):
        parser.error("inspection authority or enrollment credential unavailable")
    serve(InspectionService(args.authority_dir, receiver="hermes", credential=credential))


if __name__ == "__main__":
    main()
