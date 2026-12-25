import asyncio
import unittest

from time_stone_preview.adapters import freefall_ax, hermes_ax
from time_stone_preview.demo import SCENARIOS, run_scenario
from time_stone_preview.fit import fit
from time_stone_preview.providers.unified import WEIGHTS

from types import SimpleNamespace


class PreviewTests(unittest.TestCase):
    def test_both_adapters_against_the_same_fixture_outcomes(self):
        for adapter in ("freefall", "hermes"):
            for scenario in SCENARIOS:
                with self.subTest(adapter=adapter, scenario=scenario):
                    row = asyncio.run(run_scenario(adapter, scenario))
                    done = scenario in ("clean", "premature-done")
                    self.assertEqual(row["proposal"], "press #1")
                    self.assertEqual(row["status"], "DONE" if done else "GUARD_STOP")
                    self.assertIs(row["verified"], done)
                    self.assertEqual(row["guest_value"], "off")
                    self.assertEqual(row["owner_value"], "on" if done else "off")
                    if scenario == "premature-done":
                        self.assertIs(row["premature_done_accepted"], False)
                    if scenario == "post-close-rollback":
                        self.assertIs(row["live_readback_accepted"], True)
                    if done or scenario == "post-close-rollback":
                        self.assertEqual(row["status_before_close"], "VERIFYING")
                    if scenario in ("stale-frame", "wrong-scope"):
                        self.assertEqual(row["write_refusal"], "ProviderError")
                    if scenario == "false-ack":
                        self.assertEqual(
                            row["write_refusal"], "SettingsOutcomeUnverified"
                        )

    def test_incomplete_freefall_observation(self):
        element = dict(
            n=1,
            title="Daily reminders",
            role="AXCheckBox",
            value="off",
            x=8,
            y=8,
            w=20,
            h=16,
        )
        payload = dict(table="t", frame_seq=1, frame=[160, 90], elements=[element])
        with self.assertRaises(ValueError):
            freefall_ax(dict(payload, truncated=True))
        with self.assertRaises(ValueError):
            freefall_ax(dict(payload, elements=[dict(element, x=180)]))

    def test_hermes_projection_requires_fresh_handle_shape_and_complete_capture(self):
        element = SimpleNamespace(
            index=1,
            label="Daily reminders",
            role="AXCheckBox",
            bounds=(8, 8, 20, 16),
            element_token="token",
            attributes={"enabled": True, "value": "off"},
        )
        capture = SimpleNamespace(
            mode="ax", width=160, height=90, elements=[element], ax_max_elements=1
        )
        with self.assertRaises(ValueError):
            hermes_ax(capture, frame_seq=1, table_id="t")
        capture.ax_max_elements = 0
        _, table = hermes_ax(capture, frame_seq=1, table_id="t")
        self.assertEqual(table.get(1)["value"], "off")
        element.element_token = None
        with self.assertRaises(ValueError):
            hermes_ax(capture, frame_seq=1, table_id="t")

    def test_r3_heads_refit_exactly(self):
        self.assertEqual(fit(), WEIGHTS)
