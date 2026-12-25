"""Provider-level completion gate contract; no research imports."""

import unittest

from time_stone_preview.providers.desktop_completion import DesktopCompletionGate, retry_prompt


class DesktopCompletionTests(unittest.TestCase):
    def record(self):
        return {"status": "RUNNING", "closed": False, "verified": False, "evidence": "saved"}

    def test_live_and_post_close_readbacks_gate_done(self):
        record = self.record()
        live_statuses = []

        def readback(candidate):
            live_statuses.append(record["status"])
            self.assertEqual(candidate["status"], "DONE")
            self.assertIsNot(candidate, record)
            return candidate["evidence"] == "saved"

        gate = DesktopCompletionGate(record, readback)
        self.assertEqual(gate.attempt(), {"accepted": True})
        self.assertEqual(record["status"], "VERIFYING")
        self.assertFalse(record["verified"])
        record["closed"] = True
        self.assertEqual(gate.post_close(), {"accepted": True})
        self.assertEqual(record["status"], "DONE")
        self.assertTrue(record["verified"])
        self.assertEqual(record["post_close_guard"], {"accepted": True})
        self.assertEqual(live_statuses, ["RUNNING", "GUARD_STOP"])

    def test_one_generic_retry_then_stop(self):
        record = self.record()
        gate = DesktopCompletionGate(record, lambda candidate: False)
        self.assertEqual(gate.attempt(), {"accepted": False})
        self.assertEqual(record["status"], "RUNNING")
        self.assertTrue(gate.retry_used)
        self.assertEqual(gate.attempt(), {"accepted": False})
        self.assertEqual(record["status"], "GUARD_STOP")
        self.assertFalse(record["verified"])
        with self.assertRaises(ValueError):
            gate.attempt()
        self.assertEqual(record["status"], "GUARD_STOP")
        self.assertEqual(
            retry_prompt("original"),
            "original\nCompletion was not independently confirmed. Recheck the same observation "
            "and choose one action, ASK, or DONE.",
        )

    def test_non_boolean_and_exception_fail_closed(self):
        for response in (1, "true", None):
            with self.subTest(response=response):
                record = self.record()
                gate = DesktopCompletionGate(record, lambda candidate, value=response: value)
                self.assertEqual(gate.attempt(), {"accepted": False})
                self.assertEqual(record["status"], "RUNNING")
        record = self.record()

        def broken(candidate):
            self.assertNotEqual(record["status"], "DONE")
            raise FileNotFoundError("missing persisted state")

        gate = DesktopCompletionGate(record, broken)
        self.assertEqual(gate.attempt(), {"accepted": False})
        self.assertFalse(record["verified"])

    def test_post_close_revocation_and_exception(self):
        for after in (False, FileNotFoundError("missing after close")):
            with self.subTest(after=after):
                record = self.record()
                calls = 0

                def readback(candidate, result=after):
                    nonlocal calls
                    calls += 1
                    if calls == 1:
                        return True
                    if isinstance(result, Exception):
                        raise result
                    return result

                gate = DesktopCompletionGate(record, readback)
                self.assertEqual(gate.attempt(), {"accepted": True})
                record["closed"] = True
                self.assertEqual(gate.post_close(), {"accepted": False})
                self.assertEqual(record["status"], "GUARD_STOP")
                self.assertFalse(record["verified"])
                self.assertEqual(calls, 2)

    def test_misuse_cannot_promote_done(self):
        record = self.record()
        gate = DesktopCompletionGate(record, lambda candidate: True)
        with self.assertRaises(ValueError):
            gate.post_close()
        self.assertEqual(record["status"], "GUARD_STOP")
        with self.assertRaises(ValueError):
            gate.attempt()
        self.assertEqual(record["status"], "GUARD_STOP")

        record = self.record()
        gate = DesktopCompletionGate(record, lambda candidate: True)
        gate.attempt()
        with self.assertRaises(ValueError):
            gate.post_close()  # Desktop is still open.
        self.assertEqual(record["status"], "GUARD_STOP")
        self.assertFalse(record["verified"])

        for status in ("DONE", "VERIFYING", "ASK"):
            with self.subTest(status=status):
                with self.assertRaises(ValueError):
                    DesktopCompletionGate({"status": status}, lambda candidate: True)


if __name__ == "__main__":
    unittest.main()
