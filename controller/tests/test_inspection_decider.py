import json
import unittest
from unittest.mock import patch

from time_stone_preview.decision_server import (
    ACTION_INSTRUCTIONS, MODEL, READY_INSTRUCTIONS, SYSTEM_PROMPT, _NumericHTTPServer, answer_request,
)

GRANT = "a" * 32


def request():
    return {"model": MODEL, "stream": True, "messages": [
        {"role": "system", "content": SYSTEM_PROMPT},
        {"role": "user", "content": json.dumps({"text": "", "state": None, "questions": [
            {"name": "resume_action", "type": "choice", "instructions": ACTION_INSTRUCTIONS,
             "options": ["decline", "inspect"], "levels": None},
            {"name": "inspection_ready", "type": "predicate", "instructions": READY_INSTRUCTIONS,
             "options": None, "levels": None},
        ]})},
    ]}


class Service:
    def __init__(self, ready):
        self.ready = ready
        self.calls = []

    def verify(self, grant):
        self.calls.append(("verify", grant))
        return {"status": "verified" if self.ready else "refused"}

    def plan_resume(self, grant):
        self.calls.append(("plan", grant))
        return {"status": "would_inspect" if self.ready else "refused", "dry_run": True, "executed": False}


class AdapterTests(unittest.TestCase):
    def test_numeric_listener_does_not_resolve_a_hostname(self):
        server = object.__new__(_NumericHTTPServer)
        server.server_address = ('127.0.0.1', 8321)
        with patch('socketserver.TCPServer.server_bind') as bind, patch('socket.getfqdn') as lookup:
            server.server_bind()
        bind.assert_called_once()
        lookup.assert_not_called()
        self.assertEqual((server.server_name, server.server_port), server.server_address)

    def test_positive_and_withheld(self):
        for ready in (True, False):
            service = Service(ready)
            rows = answer_request(request(), service, GRANT)["answers"]
            self.assertEqual(rows[0]["choice"], "inspect" if ready else "decline")
            self.assertEqual(rows[1]["probability"], float(ready))
            self.assertEqual(service.calls, [("plan", GRANT), ("verify", GRANT)])

    def test_non_advisory_core_result_declines(self):
        service = Service(True)
        service.plan_resume = lambda _: {"status": "would_inspect", "dry_run": True, "executed": True}
        self.assertEqual(answer_request(request(), service, GRANT)["answers"][0]["choice"], "decline")

    def test_malformed_and_unrelated_refused_before_core(self):
        for change in ("path", "unrelated", "options", "duplicate", "tool", "model", "grant", "instructions", "system", "parameter"):
            payload = request()
            ctx = json.loads(payload["messages"][1]["content"])
            grant = GRANT
            if change == "path": ctx["state"] = {"path": "/tmp/a"}
            if change == "unrelated": ctx["questions"][0]["name"] = "risk"
            if change == "options": ctx["questions"][0]["options"] = ["inspect", "execute"]
            if change == "duplicate": ctx["questions"][1] = ctx["questions"][0]
            if change == "instructions": ctx["questions"][0]["instructions"] = "/tmp/a"
            if change == "parameter": payload["stream_options"] = {"path": "/tmp/a"}
            if change == "tool": payload["tools"] = []
            if change == "model": payload["model"] = "anything"
            if change == "grant": grant = "../x"
            if change == "system": payload["messages"][0]["content"] += " /tmp/a"
            payload["messages"][1]["content"] = json.dumps(ctx)
            service = Service(True)
            with self.subTest(change=change), self.assertRaises(ValueError):
                answer_request(payload, service, grant)
            self.assertEqual(service.calls, [])


if __name__ == "__main__":
    unittest.main()
