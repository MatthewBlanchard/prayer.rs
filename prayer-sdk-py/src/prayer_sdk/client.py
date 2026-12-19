"""High-level async Prayer client."""

from __future__ import annotations

import asyncio
import inspect
from collections.abc import Awaitable, Callable, Mapping
from types import MappingProxyType
from typing import Any, Generic, TypeVar

import httpx

from .actions import Action
from .errors import PrayerApiError, PrayerCompatibilityError, PrayerConnectionError, PrayerTimeoutError
from .generated.api import PrayerApi
from .generated.models import Meta
from .transport import RequestOptions, Transport, _wire

T = TypeVar("T", bound=Mapping[str, Any])
StatusCallback = Callable[[T], None | Awaitable[None]]
R = TypeVar("R")


async def _recover(read: Callable[[], Awaitable[R]], *, follow: bool = False) -> R:
    attempt = 0
    while True:
        try: return await read()
        except (PrayerConnectionError, PrayerApiError) as error:
            if (attempt == 5 and not follow) or (isinstance(error, PrayerApiError) and not error.retryable): raise
            hint = (error.retry_after_ms or 0) if isinstance(error, PrayerApiError) else 0
            await asyncio.sleep(max(hint / 1000, min(2, 0.1 * 2**attempt)))
            attempt = min(5, attempt + 1)


class Prayer:
    def __init__(self, transport: Transport) -> None:
        self._transport, self.advanced = transport, Advanced(PrayerApi(transport))
        self.meta: Meta | None = None
        self._state_cache: Mapping[str, Any] | None = None
        self._state_lock = asyncio.Lock()

    @classmethod
    async def connect(cls, base_url: str, *, token: str | None = None, headers: Mapping[str, str] | None = None,
                      timeout: float | httpx.Timeout = 30.0, client: httpx.AsyncClient | None = None,
                      startup_timeout: float = 120.0, close_client: bool | None = None) -> Prayer:
        prayer = cls(Transport(base_url, token=token, headers=headers, timeout=timeout, client=client, close_client=close_client))
        try:
            try:
                async with asyncio.timeout(startup_timeout):
                    raw = await _recover(prayer.advanced.api.get_meta, follow=True)
            except TimeoutError as error:
                raise PrayerTimeoutError(startup_timeout * 1000, error) from error
            prayer.meta = Meta.model_validate(raw)
            if prayer.meta.api_version.split(".", 1)[0] != "1":
                raise PrayerCompatibilityError(f"Unsupported Prayer API {prayer.meta.api_version}")
            return prayer
        except BaseException:
            await prayer.aclose(); raise

    async def __aenter__(self) -> Prayer: return self
    async def __aexit__(self, *_: object) -> None: await self.aclose()
    async def aclose(self) -> None: await self._transport.aclose()
    async def readiness(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        return _freeze(await self._transport.request("GET", "ready", options=options))

    async def wait_for_bot(self, selector: str, *, options: RequestOptions | None = None) -> Bot:
        delay = 0.25
        while True:
            bot = await _recover(lambda: self.bot(selector, options=options))
            if bot.summary["connection"] == "connected": return bot
            await asyncio.sleep(delay); delay = min(delay * 2, 5)

    async def bots(self, *, options: RequestOptions | None = None) -> tuple[Mapping[str, Any], ...]:
        raw = await self.advanced.api.list_bots(options=options)
        values = raw.get("bots", raw) if isinstance(raw, dict) else raw
        return tuple(_freeze(item) for item in values)

    async def bot(self, selector: str, *, options: RequestOptions | None = None) -> Bot:
        return Bot(self, _freeze(await _recover(lambda: self.advanced.api.get_bot(selector, options=options))))

    async def get_watched_market_book(
        self, poi_id: str, base_id: str, item_id: str, eligible_bot_ids: list[str] | tuple[str, ...],
        *, options: RequestOptions | None = None,
    ) -> Mapping[str, Any]:
        """Read a single item from the existing owner without updating state or retrying."""
        return _freeze(await self.advanced.api.get_watched_market_book(
            {"poiId": poi_id, "baseId": base_id, "itemId": item_id, "eligibleBotIds": eligible_bot_ids}, options=options))

    async def routes(self, routes: list[Mapping[str, Any]] | tuple[Mapping[str, Any], ...], *, safe: bool = True,
                     options: RequestOptions | None = None) -> tuple[Any, ...]:
        raw = await self.advanced.api.select_routes({"routes": list(routes), "safe": safe}, options=options)
        return tuple(_freeze(item) if item is not None else None for item in raw["routes"])

    async def route(self, from_: str, to: str, *, safe: bool = True, options: RequestOptions | None = None) -> Any:
        values = await self.routes(({"from": from_, "to": to},), safe=safe, options=options)
        return values[0] if values else None

    async def fleet_fuel(self, *, options: RequestOptions | None = None) -> tuple[Any, ...]:
        return tuple(_freeze(item) for item in await self.advanced.api.get_fleet_fuel(options=options))

    async def quote_fuel_routes(self, pilot: str, lanes: list[Mapping[str, Any]] | tuple[Mapping[str, Any], ...],
                                *, options: RequestOptions | None = None) -> tuple[Any, ...]:
        raw = await self.advanced.api.quote_fuel_routes({"pilot": pilot, "lanes": list(lanes)}, options=options)
        return tuple(_freeze(item) if item is not None else None for item in raw)

    async def state(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        async with self._state_lock:
            versions = self._state_cache.get("versions") if self._state_cache else None
            query = _version_query(versions) if isinstance(versions, Mapping) else {}
            response = await self.advanced.api.get_state(**query, options=options)
            try:
                snapshot = _merge_state(self._state_cache, response)
            except PrayerCompatibilityError:
                world_resp = response.get("world") or {}
                if not (response.get("fleetDelta") or world_resp.get("stationMarketDelta") or world_resp.get("chatMessagesDelta")): raise
                snapshot = _merge_state(None, await self.advanced.api.get_state(options=options))
            self._state_cache = _freeze(snapshot)
            return self._state_cache


class Advanced:
    __slots__ = ("api",)
    def __init__(self, api: PrayerApi) -> None: self.api = api


class Bot:
    def __init__(self, prayer: Prayer, summary: Mapping[str, Any]) -> None:
        self._prayer, self.summary = prayer, summary

    @property
    def id(self) -> str: return str(self.summary.get("botId", self.summary.get("bot_id")))

    async def state(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        bots = (await self._prayer.state(options=options))["fleet"]["bots"]
        entry = bots.get(self.id) or next((item for item in bots.values() if item.get("id") == self.id), None)
        if entry is None: raise PrayerCompatibilityError(f"Bot {self.id} is missing from the aggregate state snapshot")
        return entry

    async def queue(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        return _freeze(await self._prayer.advanced.api.get_bot_queue(self.id, options=options))
    async def normal_queue(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        return _freeze(await self._prayer.advanced.api.get_bot_normal_queue(self.id, options=options))
    async def halt(self, reason: str | None = None, *, options: RequestOptions | None = None) -> None:
        await self._prayer.advanced.api.halt_bot(self.id, {"reason": reason} if reason else None, options=options)

    async def start_actions(self, actions: Action | list[Action] | tuple[Action, ...], *, options: RequestOptions | None = None) -> ActionRun:
        items = list(actions) if isinstance(actions, (list, tuple)) else [actions]
        raw = await _recover(lambda: self._prayer.advanced.api.start_action_run(self.id, {"actions": _wire(items)}, options=options))
        return ActionRun(self._prayer.advanced.api, _freeze(raw))

    start = start_actions

    async def action_run(self, run_id: str, *, options: RequestOptions | None = None) -> ActionRun:
        return ActionRun(self._prayer.advanced.api, _freeze(await _recover(lambda: self._prayer.advanced.api.get_action_run(self.id, run_id, options=options))))

    async def execute(self, actions: Action | list[Action] | tuple[Action, ...], *, poll_interval: float = 0.25,
                      options: RequestOptions | None = None) -> Mapping[str, Any]:
        return await (await self.start_actions(actions, options=options)).wait(poll_interval=poll_interval, options=options)


class Run(Generic[T]):
    def __init__(self, api: PrayerApi, snapshot: T) -> None:
        self._api, self._current = api, snapshot
    @property
    def id(self) -> str: return str(self._current.get("runId", self._current.get("run_id")))
    @property
    def snapshot(self) -> T: return self._current
    @property
    def progress(self) -> Mapping[str, Any] | None: return self._current.get("progress")
    @property
    def is_terminal(self) -> bool: return self._current["status"] != "running"
    @property
    def succeeded(self) -> bool: return self._current["status"] == "succeeded"
    @property
    def cancellation_kind(self) -> str | None:
        return self._current["status"] if self._current["status"] in {"cancelled", "halted"} else None
    @property
    def error_message(self) -> str | None:
        if self._current["status"] in {"running", "succeeded"}: return None
        outcome = self._current.get("outcome", {})
        return outcome.get("message", outcome.get("reason"))

    async def wait(self, *, poll_interval: float = 0.25, on_status: StatusCallback[T] | None = None,
                   options: RequestOptions | None = None, follow_recovery: bool = False) -> T:
        previous, checks = None, 0
        while not self.is_terminal or ((self.progress or {}).get("disposition") == "reconcile" and (checks < 4 or (follow_recovery and (self.progress or {}).get("transfer")))):
            reconcile = (self.progress or {}).get("disposition") == "reconcile"
            interval = min(15, 0.25 * 2**min(6, checks)) if reconcile else poll_interval
            if reconcile: checks += 1
            await asyncio.sleep(interval)
            await _recover(lambda: self.status(options=options), follow=follow_recovery)
            revision = (self._current["status"], self._current.get("runVersion"), self.progress)
            if on_status and previous != revision:
                result = on_status(self._current)
                if inspect.isawaitable(result): await result
            previous = revision
        return self._current


class ActionRun(Run[Mapping[str, Any]]):
    def _bot_id(self) -> Any: return self._current.get("botId", self._current.get("bot_id"))
    async def status(self, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        self._current = _freeze(await self._api.get_action_run(self._bot_id(), self.id, options=options))
        return self._current
    async def cancel(self, reason: str | None = None, *, options: RequestOptions | None = None) -> Mapping[str, Any]:
        self._current = _freeze(await self._api.cancel_action_run(self._bot_id(), self.id, {"reason": reason} if reason else None, options=options))
        return self._current


def _freeze(value: Any) -> Any:
    if isinstance(value, Mapping): return MappingProxyType({k: _freeze(v) for k, v in value.items()})
    if isinstance(value, list): return tuple(_freeze(v) for v in value)
    return value


def _version_query(versions: Mapping[str, Any]) -> dict[str, Any]:
    query: dict[str, Any] = {f"{n}_version": versions[n] for n in (
        "fleet", "world", "map", "resources", "wildlife", "markets", "storage",
        "facilities", "observations", "communications", "factions", "catalog",
    ) if n in versions}
    if query:
        query["fleet_delta"] = True
        query["chat_delta"] = True
    return query


def _merge_state(previous: Mapping[str, Any] | None, response: Mapping[str, Any]) -> dict[str, Any]:
    fleet = response.get("fleet")
    if fleet is None:
        fleet_delta = response.get("fleetDelta")
        if fleet_delta:
            if not previous or not previous.get("fleet"):
                raise PrayerCompatibilityError("Prayer API returned a fleet delta without a cached base snapshot")
            if fleet_delta["baseVersion"] != previous["versions"].get("fleet"):
                raise PrayerCompatibilityError("Prayer API fleet delta base does not match cached fleet")
            bots = {**previous["fleet"]["bots"], **fleet_delta.get("upsert", {})}
            for bot_id in fleet_delta.get("remove", ()): bots.pop(bot_id, None)
            fleet = {"bots": bots}
        else:
            fleet = previous and previous.get("fleet")
    catalog = response.get("catalog") or (previous and previous.get("catalog"))
    update, prior_world = response.get("world"), (previous.get("world") if previous else None)
    world = dict(prior_world or {})
    if update:
        world.update({k: v for k, v in update.items() if k not in ("stationMarketDelta", "chatMessagesDelta") and v is not None})
        delta = update.get("stationMarketDelta")
        if delta and update.get("stationMarkets") is None:
            if not prior_world:
                raise PrayerCompatibilityError("Prayer API returned a market delta without a cached base snapshot")
            if delta["baseVersion"] != previous["versions"].get("markets"):
                raise PrayerCompatibilityError("Prayer API market delta base does not match cached markets")
            markets = {**prior_world["stationMarkets"], **delta.get("upsert", {})}
            for station in delta.get("remove", ()): markets.pop(station, None)
            world["stationMarkets"] = markets
        chat_delta = update.get("chatMessagesDelta")
        if chat_delta and update.get("chatMessagesBySession") is None:
            if not prior_world:
                raise PrayerCompatibilityError("Prayer API returned a chat delta without a cached base snapshot")
            if chat_delta["baseVersion"] != previous["versions"].get("communications"):
                raise PrayerCompatibilityError("Prayer API chat delta base does not match cached communications")
            chats = {**prior_world["chatMessagesBySession"], **chat_delta.get("upsert", {})}
            for session_id in chat_delta.get("remove", ()): chats.pop(session_id, None)
            world["chatMessagesBySession"] = chats
    if fleet is None or not world or catalog is None:
        raise PrayerCompatibilityError("Prayer API returned an incomplete initial state snapshot")
    return {"versions": response["versions"], "fleet": fleet, "world": world, "catalog": catalog}
