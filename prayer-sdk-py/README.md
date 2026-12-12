# Prayer SDK for Python

An asynchronous, typed HTTP client for Prayer API v1. It requires Python 3.11–3.13.

```python
from prayer_sdk import Prayer
from prayer_sdk.actions import dock, go, refuel

prayer = await Prayer.connect("http://127.0.0.1:7777", token="...")
bot = await prayer.bot("my-miner")
result = await bot.execute([go(poi="sol_central"), dock(), refuel()])
await prayer.aclose()  # once, at application shutdown
```

`Prayer`, `Bot`, `ActionRun`, and `ScriptRun` are long-lived async handles. Run-level
failure is returned as outcome data; HTTP and compatibility failures raise the
exceptions exported from `prayer_sdk`. Reattach after a restart with
`bot.action_run(run_id)` or `bot.script_run(run_id)`. Reusing the same idempotency
key safely identifies a repeated submission whose first response was uncertain.

The complete generated endpoint client is available as `prayer.advanced.api`, and
wire models are public from `prayer_sdk.generated.models`.

Development is networkless after dependencies are installed:

```console
python scripts/generate.py
python scripts/check_generated.py
pytest
ruff check src scripts tests
```


## Read one watched item book

When the server advertises `watched_market_book`, pass the station POI, its
base ID, an item ID and the stable bot IDs allowed to make the observation.

```python
result = await prayer.get_watched_market_book(
    "sample_poi", "sample_base", "sample_item", ["sample_reader"]
)
reader = result["botId"]
tick = result["book"]["current_tick"]
```

The existing subscription owner must be connected, idle and docked at that
station. A successful read returns `poiId`, `botId` and the upstream `book`.
An omitted order side means depth was unavailable. An empty array means that
side was explicitly empty. Order levels may omit `source`.

The server sends at most one item query. It never elects a reader or updates
the shared market snapshot or cursor for this call. HTTP 409 indicates an
unavailable or changed owner. HTTP 429 exposes the upstream delay through
`PrayerApiError.retry_after_ms` when supplied. Callers coordinate any external
work assignments and decide when to make another request.
