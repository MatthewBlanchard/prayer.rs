from __future__ import annotations

import asyncio
import json

import httpx
import pytest

from prayer_sdk import (
    LaneBusyError,
    Prayer,
    PrayerApiError,
    PrayerCompatibilityError,
    PrayerConnectionError,
    PrayerTimeoutError,
)
from prayer_sdk.actions import ACTION_TYPES, dock, facility_job_add, jump, jump_wormhole, mine, refuel, scan, travel, undock, wait

META = {"apiVersion": "1.0", "serverVersion": "test", "actionSchemaVersion": 5, "capabilities": []}


def response(body: object = None, status: int = 200) -> httpx.Response:
    return httpx.Response(status, json=body, headers={"content-type": "application/json"})


def _plain(value: object) -> object:
    if isinstance(value, dict) or hasattr(value, "items"): return {k: _plain(v) for k, v in value.items()}
    if isinstance(value, (list, tuple)): return [_plain(v) for v in value]
    return value


async def _connect(handler, **kwargs) -> Prayer:
    def wrapped(request: httpx.Request) -> httpx.Response:
        return response(META) if request.url.path.endswith("/meta") else handler(request)
    return await Prayer.connect("http://test", client=httpx.AsyncClient(transport=httpx.MockTransport(wrapped)), **kwargs)


@pytest.mark.asyncio
async def test_connect_negotiates_and_actions_have_exact_wire_shape() -> None:
    client = httpx.AsyncClient(transport=httpx.MockTransport(lambda _: response(META)))
    prayer = await Prayer.connect("http://test", client=client)
    assert prayer.meta and prayer.meta.api_version == "1.0"
    assert [dict(undock()), _plain(travel("sol")), dict(dock())] == [
        {"type": "undock"}, {"type": "travel", "request": {"poi": "sol"}}, {"type": "dock"},
    ]
    assert _plain(jump("alpha")) == {"type": "jump", "request": {"system": "alpha"}}
    assert _plain(jump_wormhole("wh_1")) == {"type": "jump_wormhole", "request": {"poi": "wh_1"}}
    assert _plain(facility_job_add(facility_id="f", recipe_id="r", source="faction")) == {
        "type": "facility_job_add", "request": {"facility_id": "f", "recipe_id": "r", "source": "faction", "deliver_to": None},
    }
    assert _plain(wait(3)) == {"type": "wait", "request": {"ticks": 3}}
    assert _plain(mine()) == {"type": "mine", "request": {"resource": None}}
    assert _plain(scan()) == {"type": "scan", "request": {"target": None}}
    assert _plain(refuel(target="ship"))["request"] == {"target": "ship", "quantity": None, "item": None}
    assert len(ACTION_TYPES) == len(set(ACTION_TYPES))
    await prayer.aclose(); assert not client.is_closed; await client.aclose()


@pytest.mark.asyncio
async def test_routes_use_bulk_endpoint_and_safe_default() -> None:
    requests: list[httpx.Request] = []
    def handler(request: httpx.Request) -> httpx.Response:
        requests.append(request)
        return response({"routes": [{"cost": 2} for _ in json.loads(request.content)["routes"]]})
    prayer = await _connect(handler)
    assert (await prayer.route("a", "b"))["cost"] == 2
    assert len(await prayer.routes(({"from": "a", "to": "b"}, {"from": "b", "to": "a"}), safe=False)) == 2
    assert json.loads(requests[0].content) == {"routes": [{"from": "a", "to": "b"}], "safe": True}


@pytest.mark.asyncio
async def test_structured_error_and_headers() -> None:
    observed: httpx.Request | None = None
    def handler(request: httpx.Request) -> httpx.Response:
        nonlocal observed; observed = request
        return response({"error": {"code": "lane_busy", "message": "busy", "retryable": False, "details": {"retryAfterMs": 9}}, "requestId": "req"}, 409)
    prayer = await _connect(handler, token="secret", headers={"x-client": "test"})
    with pytest.raises(LaneBusyError) as caught: await prayer.bot("miner")
    assert caught.value.request_id == "req" and caught.value.retry_after_ms == 9
    assert observed and observed.headers["authorization"] == "Bearer secret" and observed.headers["x-client"] == "test"


@pytest.mark.asyncio
async def test_incompatible_major_closes_owned_client() -> None:
    client = httpx.AsyncClient(transport=httpx.MockTransport(lambda _: response({**META, "apiVersion": "2.0"})))
    with pytest.raises(PrayerCompatibilityError): await Prayer.connect("http://test", client=client, close_client=True)
    assert client.is_closed


@pytest.mark.asyncio
async def test_timeout_connection_and_cancellation_are_distinct() -> None:
    for exc_factory, expected in [
        (lambda req: httpx.ReadTimeout("late", request=req), PrayerTimeoutError),
        (lambda req: httpx.ConnectError("offline", request=req), PrayerConnectionError),
    ]:
        async def fail(req: httpx.Request, f=exc_factory) -> httpx.Response: raise f(req)
        with pytest.raises(expected):
            await Prayer.connect("http://test", startup_timeout=0.15, client=httpx.AsyncClient(transport=httpx.MockTransport(fail)))
    async def cancelled(_: httpx.Request) -> httpx.Response: raise asyncio.CancelledError
    with pytest.raises(asyncio.CancelledError):
        await Prayer.connect("http://test", client=httpx.AsyncClient(transport=httpx.MockTransport(cancelled)))


@pytest.mark.asyncio
async def test_runs_idempotency_polling_and_explicit_cancel() -> None:
    requests: list[httpx.Request] = []
    polls = 0
    def handler(request: httpx.Request) -> httpx.Response:
        nonlocal polls
        if request.url.path.endswith("/bots/miner"): return response({"botId": "bot", "name": "miner"})
        requests.append(request)
        if request.method == "POST" and request.url.path.endswith("action-runs"):
            return response({"runId": "run", "botId": "bot", "status": "running", "runVersion": 1}, 202)
        if request.method == "GET":
            polls += 1; return response({"runId": "run", "botId": "bot", "status": "succeeded", "runVersion": 2, "outcome": {"status": "ok"}})
        return response({"runId": "run", "botId": "bot", "status": "cancelled", "runVersion": 2, "outcome": {"reason": "stop"}})
    run = await (await (await _connect(handler)).bot("miner")).start_actions(wait(1))
    assert json.loads(requests[-1].content) == {"actions": [{"type": "wait", "request": {"ticks": 1}}]}
    assert (await run.wait(poll_interval=0))["status"] == "succeeded" and polls == 1


@pytest.mark.asyncio
async def test_state_cache() -> None:
    calls, queries = 0, []
    versions = {n: 1 for n in ("fleet", "world", "map", "resources", "wildlife", "markets", "storage", "facilities", "observations", "communications", "factions")} | {"catalog": "v1"}
    world = {"map": {}, "resources": {}, "wildlife": {}, "stationMarkets": {"old": {"observed": 1}, "remove": {"observed": 1}}, "storageByPlayer": {}, "facilitiesByPoi": {}, "updatedAtUtc": "2026-01-01T00:00:00Z"}
    def handler(request: httpx.Request) -> httpx.Response:
        nonlocal calls; calls += 1; queries.append(dict(request.url.params))
        return response({"versions": versions, "fleet": {"bots": {}}, "world": world, "catalog": {"itemsById": {}}} if calls == 1 else {
            "versions": {**versions, "world": 2, "markets": 2}, "fleet": None, "catalog": None,
            "world": {"stationMarkets": None, "stationMarketDelta": {"baseVersion": 1, "upsert": {"new": {"observed": 2}}, "remove": ["remove"]}},
        })
    prayer = await _connect(handler)
    first, second = await prayer.state(), await prayer.state()
    assert queries[1]["fleet_version"] == "1" and queries[1]["catalog_version"] == "v1"
    assert "new" in second["world"]["stationMarkets"] and "remove" not in second["world"]["stationMarkets"]
    with pytest.raises(TypeError): second["versions"]["world"] = 9
    assert "remove" in first["world"]["stationMarkets"]


@pytest.mark.asyncio
async def test_watched_market_book_is_a_single_uncached_read() -> None:
    calls = 0
    def handle(request: httpx.Request) -> httpx.Response:
        nonlocal calls; calls += 1
        assert request.method == "POST" and request.url.path == "/api/v1/markets/book"
        assert json.loads(request.content) == {"poiId": "p", "baseId": "b", "itemId": "sample", "eligibleBotIds": ["reader"]}
        if calls == 2: return response({"error": {"code": "rate_limited", "retryable": True, "details": {"retryAfterMs": 125}}}, 429)
        return response({"poiId": "p", "botId": "reader", "book": {"base_id": "b", "current_tick": 37, "items": [{"item_id": "sample", "buy_orders": []}]}})
    prayer = await _connect(handle)
    result = await prayer.get_watched_market_book("p", "b", "sample", ["reader"])
    assert result["botId"] == "reader" and result["book"]["current_tick"] == 37
    item = result["book"]["items"][0]
    assert item["buy_orders"] == () and "sell_orders" not in item
    with pytest.raises(PrayerApiError) as exc: await prayer.get_watched_market_book("p", "b", "sample", ("reader",))
    assert exc.value.code == "rate_limited" and exc.value.retry_after_ms == 125 and calls == 2


@pytest.mark.asyncio
async def test_follow_reconciling_action_run_until_complete() -> None:
    polls, events = 0, []
    def handler(request: httpx.Request) -> httpx.Response:
        nonlocal polls
        if request.url.path.endswith("/bots/a"): return response({"botId": "a", "connection": "connected"})
        snap = {"botId": "a", "runId": "original", "status": "running", "runVersion": 1}
        if request.method == "POST": return response(snap, 202)
        assert request.url.path.endswith("/action-runs/original")
        polls += 1
        if polls < 3: return response(snap)
        if polls == 3: return response({**snap, "status": "failed", "progress": {"disposition": "reconcile"}})
        return response({**snap, "status": "succeeded", "progress": {"disposition": "complete"}})
    run = await (await (await _connect(handler)).bot("a")).start_actions(dock())
    result = await run.wait(poll_interval=0, on_status=lambda state: events.append(state["status"]))
    assert result["status"] == "succeeded" and events == ["running", "failed", "succeeded"] and polls == 4


def test_error_disposition_is_not_derived_from_message() -> None:
    error = PrayerApiError.from_envelope(409, {"error": {"code": "unresolved_effect", "message": "opaque", "disposition": "reconcile"}})
    assert error.disposition == "reconcile" and not error.retryable


@pytest.mark.asyncio
async def test_maintenance_startup_and_cancel() -> None:
    calls = 0
    async def reply(request: httpx.Request) -> httpx.Response:
        nonlocal calls; calls += 1
        if calls < 7: raise httpx.ConnectError("maintenance", request=request)
        return httpx.Response(200, json=META)
    async with httpx.AsyncClient(transport=httpx.MockTransport(reply)) as client:
        await Prayer.connect("http://test", client=client, startup_timeout=10)
        assert calls == 7
        calls = 0
        task = asyncio.create_task(Prayer.connect("http://test", client=client))
        await asyncio.sleep(0.02); task.cancel()
        with pytest.raises(asyncio.CancelledError): await task
        assert calls == 1


@pytest.mark.asyncio
async def test_fuel_quote_keeps_missing_lanes() -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        if request.url.path.endswith("/fleet/fuel"): return response([{"botId": "sample", "connected": True, "fuelPct": 90}])
        assert request.url.path == "/api/v1/routes/fuel"
        assert json.loads(request.content) == {"pilot": "sample", "lanes": [{"from": "a", "to": "b"}]}
        return response([None])
    prayer = await _connect(handler)
    assert (await prayer.fleet_fuel())[0]["fuelPct"] == 90
    assert await prayer.quote_fuel_routes("sample", [{"from": "a", "to": "b"}]) == (None,)
