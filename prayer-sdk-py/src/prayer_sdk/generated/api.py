# AUTO-GENERATED from prayer-api/openapi/prayer-v1.json. DO NOT EDIT.
from __future__ import annotations

from typing import Any
from urllib.parse import quote

from ..transport import RequestOptions, Transport

class PrayerApi:
    def __init__(self, transport: Transport) -> None: self._transport = transport

    async def list_bots(self, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots'
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def register_bot(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/register'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_bot(self, bot_id: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def start_action_run(self, bot_id: Any, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/action-runs'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_action_run(self, bot_id: Any, run_id: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/action-runs/{run_id}'.format(bot_id=quote(str(bot_id), safe=''), run_id=quote(str(run_id), safe=''))
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def cancel_action_run(self, bot_id: Any, run_id: Any, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/action-runs/{run_id}/cancel'.format(bot_id=quote(str(bot_id), safe=''), run_id=quote(str(run_id), safe=''))
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_fresh_state(self, bot_id: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/fresh-state'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def halt_bot(self, bot_id: Any, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/halt'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_bot_queue(self, bot_id: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/queue'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def get_bot_normal_queue(self, bot_id: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/bots/{bot_id}/queue/normal'.format(bot_id=quote(str(bot_id), safe=''))
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def get_fleet_fuel(self, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/fleet/fuel'
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def freight_page(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/freight/page'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_watched_market_book(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/markets/book'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def market_feed(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/markets/feed'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_meta(self, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/meta'
        query = None
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)

    async def passenger_board(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/passengers/board'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def select_routes(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/routes'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def quote_fuel_routes(self, body: Any, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/routes/fuel'
        query = None
        return await self._transport.request('POST', path, query=query, json=body, headers={}, options=options)

    async def get_state(self, fleet_version: Any = None, world_version: Any = None, map_version: Any = None, resources_version: Any = None, wildlife_version: Any = None, markets_version: Any = None, storage_version: Any = None, facilities_version: Any = None, observations_version: Any = None, communications_version: Any = None, factions_version: Any = None, catalog_version: Any = None, fleet_delta: Any = None, chat_delta: Any = None, map_delta: Any = None, options: RequestOptions | None = None) -> Any:
        path = 'api/v1/state'
        query = {'fleet_version': fleet_version, 'world_version': world_version, 'map_version': map_version, 'resources_version': resources_version, 'wildlife_version': wildlife_version, 'markets_version': markets_version, 'storage_version': storage_version, 'facilities_version': facilities_version, 'observations_version': observations_version, 'communications_version': communications_version, 'factions_version': factions_version, 'catalog_version': catalog_version, 'fleet_delta': fleet_delta, 'chat_delta': chat_delta, 'map_delta': map_delta}
        return await self._transport.request('GET', path, query=query, json=None, headers={}, options=options)
