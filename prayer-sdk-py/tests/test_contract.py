from __future__ import annotations

import json
import re
from pathlib import Path

import pytest
from pydantic import ValidationError

from prayer_sdk.actions import ACTION_TYPES
from prayer_sdk.generated.api import PrayerApi
from prayer_sdk.generated.models import Action, ActionRunOutcome

SPEC = json.loads((Path(__file__).resolve().parents[2] / "prayer-api/openapi/prayer-v1.json").read_text())


def snake(value: str) -> str:
    return re.sub(r"([a-z0-9])([A-Z])", r"\1_\2", value).replace("-", "_").lower()


def test_every_operation_id_is_generated() -> None:
    ops = {op["operationId"] for item in SPEC["paths"].values() for m, op in item.items() if m in {"get", "post", "put", "patch", "delete"}}
    assert {snake(name) for name in ops} <= set(dir(PrayerApi))


def test_action_helpers_match_contract_discriminators() -> None:
    assert set(ACTION_TYPES) == {v["properties"]["type"]["enum"][0] for v in SPEC["components"]["schemas"]["Action"]["oneOf"]}


def test_tagged_unions_reject_unknown_or_incomplete_payloads() -> None:
    Action.model_validate({"type": "wait", "request": {"ticks": 1}})
    ActionRunOutcome.model_validate({"status": "failed", "action_index": 0, "message": "no"})
    with pytest.raises(ValidationError): Action.model_validate({"type": "unknown"})
    with pytest.raises(ValidationError): ActionRunOutcome.model_validate({"status": "failed"})
