#!/usr/bin/env python3
"""Extract Spacemolt API calls from prayer API logs into CSV and Markdown summaries."""

from __future__ import annotations

import argparse
import csv
import json
import re
from collections import Counter, defaultdict, deque
from datetime import datetime, timezone
from pathlib import Path

ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")
LINE_RE = re.compile(r"^(?P<ts>\S+)\s+\S+\s+(?P<target>.+?):\s+(?P<msg>.*)$")
FIELD_RE = re.compile(r'(\w+)=(?:"((?:[^"\\]|\\.)*)"|([^\s]+))')
CTX_RE = re.compile(r"facility catalog path: built fetch context session=(?P<session>.+?) session_last_catalog_version=")
REQ_RE = re.compile(r"spacemolt api request\b")
RESP_RE = re.compile(r"spacemolt api response\b")
COMMAND_RE = re.compile(r"prayer_api::service: (?P<bot>.+?) - (?P<command>.+?) id=(?P<runtime_id>[0-9a-f-]+)")
HYDRATE_RE = re.compile(r"startup session hydration: .*id=(?P<runtime_id>[0-9a-f-]+) label=(?P<label>.+?)(?:\s+\w+=|$)")
UPSTREAM_START_RE = re.compile(r"upstream api call start id=(?P<runtime_id>[0-9a-f-]+) command=(?P<command>\S+) api_action=(?P<api_action>\S+)")

CSV_FIELDS = (
    "player_name", "session_id", "player_id", "request_line", "response_line", "request_ts",
    "response_ts", "requested_utc", "responded_utc", "method", "api_action", "path", "status",
    "rate_bucket", "context_session", "command_hint", "payload", "result_preview", "error_preview",
)


def parse_fields(text: str) -> dict[str, str]:
    return {
        m.group(1): bytes(val, "utf-8").decode("unicode_escape")
        for m in FIELD_RE.finditer(text)
        if (val := m.group(2) if m.group(2) is not None else m.group(3)) is not None
    }


def parse_json_field(text: str, field: str) -> object | None:
    marker = f"{field}="
    start = text.find(marker)
    if start < 0:
        return None
    try:
        return json.loads(text[start + len(marker) :].strip())
    except json.JSONDecodeError:
        return None


def preview(value: object | None, limit: int = 220) -> str:
    if value is None:
        return ""
    text = (value if isinstance(value, str) else json.dumps(value, separators=(",", ":"), ensure_ascii=False)).replace("\n", "\\n")
    return text[: limit - 1] + "…" if len(text) > limit else text


def username_from_response(body: object) -> str:
    if not isinstance(body, dict):
        return ""
    structured = body.get("structuredContent")
    if isinstance(structured, dict) and isinstance((player := structured.get("player")), dict) and isinstance(player.get("username"), str):
        return player["username"]
    result = body.get("result")
    if isinstance(result, str) and (match := re.match(r"(.+?)\s+\[", result.splitlines()[0] if result else "")):
        return match.group(1)
    return ""


def extract(log_path: Path) -> list[dict[str, str]]:
    pending: dict[tuple[str, str, str], deque[dict[str, str]]] = defaultdict(deque)
    session_names: dict[str, str] = {}
    runtime_names: dict[str, str] = {}
    last_cmd: dict[str, str] = {}
    rows: list[dict[str, str]] = []
    ctx_session = cmd_hint = ""

    with log_path.open("r", encoding="utf-8", errors="replace") as handle:
        for line_no, raw_line in enumerate(handle, 1):
            line = ANSI_RE.sub("", raw_line.rstrip("\n"))
            if not (m := LINE_RE.match(line)):
                continue
            ts, msg = m.group("ts"), m.group("msg")
            if ctx := CTX_RE.search(line):
                ctx_session, cmd_hint = ctx.group("session"), ""
            if hyd := HYDRATE_RE.search(line):
                runtime_names[hyd.group("runtime_id")] = hyd.group("label")
            if cmd := COMMAND_RE.search(line):
                rid = cmd.group("runtime_id")
                runtime_names[rid] = ctx_session = cmd.group("bot")
                last_cmd[rid] = cmd_hint = cmd.group("command")
            if up := UPSTREAM_START_RE.search(line):
                rid = up.group("runtime_id")
                ctx_session = runtime_names.get(rid, ctx_session)
                cmd_hint = last_cmd.get(rid, up.group("command"))

            if REQ_RE.search(msg):
                f = parse_fields(msg)
                key = (f.get("requested_utc", ""), f.get("api_action", ""), f.get("path", ""))
                pending[key].append({
                    "request_line": str(line_no), "request_ts": ts,
                    "requested_utc": f.get("requested_utc", ""), "method": f.get("method", ""),
                    "api_action": f.get("api_action", ""), "path": f.get("path", ""),
                    "rate_bucket": f.get("rate_bucket", ""),
                    "payload": preview(parse_json_field(msg, "payload"), 500),
                    "context_session": ctx_session, "command_hint": cmd_hint,
                })
            elif RESP_RE.search(msg):
                f = parse_fields(msg)
                key = (f.get("requested_utc", ""), f.get("api_action", ""), f.get("path", ""))
                req = pending[key].popleft() if pending.get(key) else {}
                body = parse_json_field(msg, "response")
                bd = body if isinstance(body, dict) else {}
                sess = bd.get("session") if isinstance(bd.get("session"), dict) else {}
                sid = f.get("session_id") or sess.get("id", "")
                pid = f.get("player_id") or sess.get("player_id", "")
                pname = f.get("player_name") or username_from_response(body)
                if sid and pname:
                    session_names[sid] = pname
                pname = pname or session_names.get(sid, "") or req.get("context_session", "")
                rows.append({
                    "player_name": pname, "session_id": sid, "player_id": pid,
                    "request_line": req.get("request_line", ""), "response_line": str(line_no),
                    "request_ts": req.get("request_ts", ""), "response_ts": ts,
                    "requested_utc": f.get("requested_utc", req.get("requested_utc", "")),
                    "responded_utc": f.get("responded_utc", ""),
                    "method": req.get("method") or f.get("method", ""),
                    "api_action": f.get("api_action", req.get("api_action", "")),
                    "path": f.get("path", req.get("path", "")), "status": f.get("status", ""),
                    "rate_bucket": f.get("rate_bucket", req.get("rate_bucket", "")),
                    "context_session": req.get("context_session", ""), "command_hint": req.get("command_hint", ""),
                    "payload": req.get("payload") or f.get("payload", ""),
                    "result_preview": f.get("result_preview") or preview(bd.get("result") if isinstance(body, dict) else body, 320),
                    "error_preview": f.get("error_preview") or preview(bd.get("error") if isinstance(body, dict) else None, 320),
                })
    return rows


def write_summary(rows: list[dict[str, str]], path: Path) -> None:
    by_player: dict[str, list[dict[str, str]]] = defaultdict(list)
    for row in rows:
        by_player[row["player_name"] or "(unknown)"].append(row)
    lines = ["# API Call Summary", "", f"Total calls: {len(rows)}", ""]
    for player, group in sorted(by_player.items()):
        statuses = Counter(r["status"] or "?" for r in group)
        actions = Counter(r["api_action"] or "?" for r in group)
        failures = [r for r in group if r["status"] and r["status"] != "200"]
        lines.extend([
            f"## {player}",
            f"- Calls: {len(group)}",
            f"- Window: {group[0]['response_ts']} to {group[-1]['response_ts']}",
            f"- Statuses: {', '.join(f'{k}={v}' for k, v in sorted(statuses.items()))}",
            "- Top actions: " + ", ".join(f"{a}={c}" for a, c in actions.most_common(8)),
        ])
        if failures:
            lines.append("- Non-200 calls:")
            lines.extend(
                f"  - line {r['response_line']}: {r['api_action']} status={r['status']} {r['error_preview']}"
                for r in failures[:12]
            )
        lines.append("")
    path.write_text("\n".join(lines), encoding="utf-8")


def parse_ts_minute(value: str) -> str:
    if not value:
        return ""
    try:
        dt = datetime.fromisoformat(value.replace("Z", "+00:00"))
    except ValueError:
        return value[:16]
    return dt.astimezone(timezone.utc).replace(second=0, microsecond=0).isoformat().replace("+00:00", "Z")


def bucket_kind(rate_bucket: str) -> str:
    for suffix, name in (("_mutation", "mutation"), ("_query", "query")):
        if rate_bucket.endswith(suffix):
            return name
    return rate_bucket or "unknown"


def write_rate_outputs(rows: list[dict[str, str]], csv_path: Path, summary_path: Path) -> None:
    counts: Counter[tuple[str, str, str]] = Counter()
    by_action: dict[tuple[str, str], list[str]] = defaultdict(list)
    for row in rows:
        if minute := parse_ts_minute(row["response_ts"] or row["responded_utc"]):
            kind, action = bucket_kind(row["rate_bucket"]), row["api_action"] or "(unknown)"
            counts[(minute, kind, action)] += 1
            by_action[(kind, action)].append(minute)

    csv_path.parent.mkdir(parents=True, exist_ok=True)
    with csv_path.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.writer(handle)
        writer.writerow(["minute_utc", "bucket_kind", "api_action", "calls"])
        writer.writerows((*k, calls) for k, calls in sorted(counts.items()))

    summary_rows = []
    for (kind, action), minutes in by_action.items():
        per_min = Counter(minutes)
        total, active = sum(per_min.values()), len(per_min)
        peak_min, peak = max(per_min.items(), key=lambda item: (item[1], item[0]))
        summary_rows.append((kind, action, total, active, total / active if active else 0.0, peak, peak_min))

    lines = [
        "# API Call Rates", "",
        "| bucket | api_action | calls | minutes active | avg calls/min | peak calls/min | peak minute |",
        "|---|---:|---:|---:|---:|---:|---|",
        *(
            f"| {k} | `{a}` | {tot} | {act} | {avg:.2f} | {pk} | {pk_m} |"
            for k, a, tot, act, avg, pk, pk_m in sorted(summary_rows, key=lambda r: (r[0], -r[4], r[1]))
        ),
    ]
    summary_path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("log", type=Path)
    parser.add_argument("--csv", type=Path, default=Path("logs/api-calls.csv"))
    parser.add_argument("--summary", type=Path, default=Path("logs/api-calls-summary.md"))
    parser.add_argument("--rates-csv", type=Path, default=Path("logs/api-call-rates.csv"))
    parser.add_argument("--rates-summary", type=Path, default=Path("logs/api-call-rates-summary.md"))
    args = parser.parse_args()

    rows = extract(args.log)
    args.csv.parent.mkdir(parents=True, exist_ok=True)
    args.summary.parent.mkdir(parents=True, exist_ok=True)
    with args.csv.open("w", encoding="utf-8", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=CSV_FIELDS)
        writer.writeheader()
        writer.writerows(rows)

    write_summary(rows, args.summary)
    write_rate_outputs(rows, args.rates_csv, args.rates_summary)
    print(f"wrote {len(rows)} calls to {args.csv}\nwrote summary to {args.summary}\nwrote rates to {args.rates_csv}\nwrote rates summary to {args.rates_summary}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
