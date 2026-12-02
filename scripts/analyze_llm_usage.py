"""Read-only LLM cost audit. No credentials or conversation text in the report.

python -m scripts.analyze_llm_usage --database PATH --since 2026-11-16T00:00:00+03:00 --until 2026-11-17T00:00:00+03:00
"""
from __future__ import annotations

import argparse
from collections import defaultdict
from datetime import datetime
import json
from pathlib import Path
import sqlite3


def _totals(rows: list[dict]) -> dict:
    result = {key: sum(int(row.get(key) or 0) for row in rows)
              for key in ("prompt", "completion", "cache_hit", "cache_miss")}
    result["calls"] = len(rows)
    result["total"] = result["prompt"] + result["completion"]
    result["cache_hit_percent"] = round(100 * result["cache_hit"] / result["prompt"], 1) if result["prompt"] else 0
    return result


def analyze(database: Path, since: datetime, until: datetime) -> dict:
    if since.utcoffset() is None or until.utcoffset() is None or until <= since:
        raise ValueError("Use timezone-aware dates with until later than since")
    # mode=ro also prevents accidentally creating an empty database at a typo.
    with sqlite3.connect(database.resolve().as_uri() + "?mode=ro", uri=True) as connection:
        connection.row_factory = sqlite3.Row
        rows = [dict(row) for row in connection.execute(
            "SELECT purpose, prompt, completion, cache_hit, cache_miss, status "
            "FROM llm_telemetry_records WHERE timestamp >= ? AND timestamp < ?",
            (since.timestamp(), until.timestamp()),
        )]
        groups = defaultdict(list)
        for row in rows:
            groups[row["purpose"]].append(row)
        messages = defaultdict(list)
        searches = {"replies": 0, "queries": 0, "max_queries_per_reply": 0}
        # Content/metadata are deliberately not selected wholesale. Durable
        # replies are a subset of telemetry: cancelled calls may have no reply.
        for row in connection.execute(
            "SELECT created_at, json_extract(metadata_json, '$.tokens') tokens, "
            "json_extract(metadata_json, '$.web_search.attempts') attempts, "
            "json_extract(metadata_json, '$.web_search.tool_usage.tool_search') queries "
            "FROM conversation_messages WHERE role = 'assistant'",
        ):
            created = datetime.fromisoformat(row["created_at"].replace("Z", "+00:00"))
            if created.utcoffset() is None or not since <= created < until:
                continue
            tokens = json.loads(row["tokens"] or "{}")
            searched = bool(json.loads(row["attempts"] or "[]"))
            messages["with_search" if searched else "without_search"].append({
                "prompt": tokens.get("prompt_tokens", 0),
                "completion": tokens.get("completion_tokens", 0),
                "cache_hit": tokens.get("prompt_cache_hit_tokens", 0),
                "cache_miss": tokens.get("prompt_cache_miss_tokens", 0),
            })
            if searched:
                count = int(row["queries"] or 0)
                searches["replies"] += 1
                searches["queries"] += count
                searches["max_queries_per_reply"] = max(searches["max_queries_per_reply"], count)
    return {
        "since": since.isoformat(), "until": until.isoformat(),
        "telemetry": _totals(rows),
        "by_purpose": dict(sorted(((purpose, _totals(items)) for purpose, items in groups.items()),
                                  key=lambda item: item[1]["total"], reverse=True)),
        "statuses": {status: sum(row["status"] == status for row in rows) for status in sorted({row["status"] for row in rows})},
        "persisted_replies": {kind: _totals(items) for kind, items in messages.items()},
        "native_search": searches,
        "notes": ["Telemetry includes background, failed and cancelled requests; persisted replies are a subset.",
                  "Search query counts cover provider-reported tool_search only; tool charges are separate from token totals."],
    }


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--database", type=Path, required=True)
    parser.add_argument("--since", type=datetime.fromisoformat, required=True)
    parser.add_argument("--until", type=datetime.fromisoformat, required=True)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    report = json.dumps(analyze(args.database, args.since, args.until), ensure_ascii=False, indent=2)
    if args.output:
        args.output.parent.mkdir(parents=True, exist_ok=True)
        args.output.write_text(report + "\n", encoding="utf-8")
    print(report)


if __name__ == "__main__":
    main()
