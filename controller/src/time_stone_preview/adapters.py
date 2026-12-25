"""Translate already-scoped AX observations. Authority stays with the host."""

from .elements import ElementTable, parse_table
from .types import Frame
from .providers.unified import VALUES


def freefall_ax(payload: dict) -> tuple[Frame, ElementTable]:
    """Load a complete, host-selected Freefall ax.elements settings payload."""
    table = parse_table(payload)
    if (
        table.frame_seq < 1
        or not table.elements
        or table.truncated
        or len(payload["elements"]) != len(table.elements)
        or any(row["role"] not in VALUES for row in table.elements.values())
    ):
        raise ValueError("A complete frame-bound settings table is required")
    # This reference consumes AX only. The Frame carries dimensions and sequence.
    return Frame(b"", table.width, table.height, 0.0, seq=table.frame_seq), table


def hermes_ax(capture, *, frame_seq: int, table_id: str) -> tuple[Frame, ElementTable]:
    """Project a host-selected Hermes AX CaptureResult or same-shaped fixture.

    The caller authenticates the session, supplies a new sequence and table ID,
    and resolves opaque application control IDs separately.
    """
    limit = capture.ax_max_elements
    if (
        capture.mode != "ax"
        or type(limit) is not int
        or limit < 0
        or (limit and len(capture.elements) >= limit)
    ):
        raise ValueError("A complete AX capture is required")
    rows = []
    tokens = set()
    for element in capture.elements:
        token = element.element_token
        if (
            not isinstance(token, str)
            or not token
            or token in tokens
            or element.role not in VALUES
            or not isinstance(element.label, str)
            or not element.label.strip()
            or type(element.attributes.get("enabled")) is not bool
            or element.attributes.get("value") not in VALUES[element.role]
        ):
            raise ValueError("Incomplete or ambiguous AX setting")
        tokens.add(token)
        x, y, w, h = element.bounds
        rows.append(
            dict(
                n=element.index,
                title=element.label,
                role=element.role,
                x=x,
                y=y,
                w=w,
                h=h,
                enabled=element.attributes["enabled"],
                value=element.attributes["value"],
            )
        )
    return freefall_ax(
        dict(
            table=table_id,
            frame_seq=frame_seq,
            frame=[capture.width, capture.height],
            elements=rows,
        )
    )
