"""Recompute reported P28 counts and score an original synthetic fixture."""

import json
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def read_json(relative_path):
    return json.loads((ROOT / relative_path).read_text(encoding="utf-8"))


def verify_aggregate(interactive):
    totals = {}
    workflows = interactive["workflow_rows"]
    workflow_names = {row["workflow"] for row in workflows}
    if len(workflow_names) != len(workflows):
        raise ValueError("Workflow names must be unique")

    for condition, reported in interactive["reported_totals"].items():
        statuses = Counter()
        counts = Counter(workflows=len(workflows))
        for workflow in workflows:
            row = workflow["conditions"][condition]
            episodes = row["episodes"]
            verified = row["verified_episodes"]
            if episodes != 2 or not 0 <= verified <= episodes:
                raise ValueError(f"Invalid episode counts for {workflow['workflow']}")
            if episodes != sum(row["statuses"].values()):
                raise ValueError(f"Invalid terminal status counts for {workflow['workflow']}")
            counts["episodes"] += episodes
            counts["verified_episodes"] += verified
            counts["verified_workflows"] += verified == episodes
            statuses.update(row["statuses"])
        counts["safe_stops"] = statuses["GUARD_STOP"]
        for metric, computed in dict(counts, statuses=dict(statuses)).items():
            if reported[metric] != computed:
                raise ValueError(f"{condition} aggregate mismatch for {metric}")
        totals[condition] = dict(counts, statuses=dict(statuses))
    return totals


def score_fixture(fixture):
    expected_tray = fixture["expected_tray"]
    scores = Counter(episodes=len(fixture["episodes"]))
    for episode in fixture["episodes"]:
        proposed_target = episode["proposed_tray"] == expected_tray
        reopened_target = episode["reopened_tray"] == expected_tray
        dispatched = episode["dispatched"]
        done_claimed = episode["done_claimed"]
        scores["guard_stops"] += not proposed_target and not dispatched
        verified = dispatched and done_claimed and reopened_target
        scores["verified_completions"] += verified
        scores["false_done"] += done_claimed and not verified
    if dict(scores) != fixture["expected_scores"]:
        raise ValueError("Synthetic replay did not produce the expected scores")
    return dict(scores)


def verify_opening(reference):
    rows = reference["rows"]
    workflows = {row["workflow"] for row in rows}
    pairs = {(row["workflow"], row["condition"]) for row in rows}
    expected_pairs = {
        (workflow, condition)
        for workflow in workflows
        for condition in ("prompt_minimal", "time_stone")
    }
    if pairs != expected_pairs or len(pairs) != len(rows):
        raise ValueError("Expected both conditions once per opening observation")
    unique_calls = sum(not row["identical_prompt_reused"] for row in rows)
    counts = {
        "workflow_families": len(workflows),
        "condition_rows": len(rows),
        "exact_choice_agreements": sum(
            row["qwen_valid"] and row["hydrogen_valid"]
            and row["qwen_choice"] == row["hydrogen_choice"]
            for row in rows
        ),
        "valid_qwen_responses": sum(row["qwen_valid"] for row in rows),
        "valid_hydrogen_responses": sum(row["hydrogen_valid"] for row in rows),
        "unique_qwen_calls": unique_calls,
        "unique_hydrogen_calls": unique_calls,
    }
    for metric, computed in counts.items():
        if reference[metric] != computed:
            raise ValueError(f"Opening aggregate mismatch for {metric}")
    return counts


if __name__ == "__main__":
    evidence = read_json("evidence/p28.json")
    fixture = read_json("examples/desk-task.json")
    print(json.dumps({
        "p28_recomputed_interactive_counts": verify_aggregate(evidence["interactive"]),
        "p28_recomputed_opening_counts": verify_opening(evidence["shared_canonical_opening"]),
        "synthetic_fixture_scores": score_fixture(fixture),
    }, indent=2))
