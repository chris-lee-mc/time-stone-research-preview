"""Fit two logistic heads on held-out vocabulary and generated setting transitions."""

from math import exp
from random import Random
from time_stone_preview.providers.unified import features


def fit():
    rng = Random(379)
    data = []
    for topic in ["Alerts", "Reminders", "Shadows", "Captions", "Mail", "Previews"]:
        for goal in [topic, "Daily " + topic]:
            for label in [
                topic,
                "Daily " + topic,
                topic + " for new projects",
                "Daily notes",
                "Text",
                "New " + topic + " badges",
            ]:
                for current in ["on", "off"]:
                    for wanted in ["on", "off"]:
                        match = goal == label or goal == topic and topic in label
                        data.append((features(goal, label, current, wanted), (match, match and current == wanted)))
    heads = [[0.0] * 6 for _ in range(2)]
    for _ in range(180):
        rng.shuffle(data)
        for x, y in data:
            for w, target in zip(heads, y, strict=True):
                p = 1 / (1 + exp(-sum(a * b for a, b in zip(w, x, strict=True))))
                for i, v in enumerate(x):
                    w[i] += 0.08 * (target - p) * v
    return tuple(tuple(round(a, 6) for a in w) for w in heads)


if __name__ == "__main__":
    print(fit())
