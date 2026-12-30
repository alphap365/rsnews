"""Python API over the bundled `rsnews` binary (subprocess + JSON).

Stdlib only. Each function shells out to the platform binary bundled in
the wheel (`rsnews/_bin/`) using its `--format json` output, mirroring
the Rust library/CLI surface. Set RSNEWS_BINARY to override the binary
path (e.g. a locally built target/release/rsnews).
"""

from __future__ import annotations

import json
import os
import subprocess
import sys
from pathlib import Path
from typing import Any, Optional, Sequence, Union

__all__ = [
    "RsnewsError",
    "binary_path",
    "mcp_binary_path",
    "fetch",
    "search",
    "search_source",
    "get_article",
    "extract",
    "discover",
    "search_site",
    "cluster",
    "summarize",
    "batch_summarize",
    "search_and_summarize",
    "opml",
    "export_file",
]


class RsnewsError(RuntimeError):
    """The rsnews binary was missing or exited non-zero."""


def binary_path() -> Path:
    override = os.environ.get("RSNEWS_BINARY")
    if override:
        return Path(override)
    name = "rsnews.exe" if sys.platform.startswith("win") else "rsnews"
    bundled = Path(__file__).parent / "_bin" / name
    if bundled.exists():
        return bundled
    raise RsnewsError(
        "rsnews binary not found (looked for %s). "
        "Install a wheel built for your platform or set RSNEWS_BINARY." % bundled
    )


def mcp_binary_path() -> Path:
    """Path to the bundled `rsnews-mcp` server binary (sibling of `rsnews`)."""
    name = "rsnews-mcp.exe" if sys.platform.startswith("win") else "rsnews-mcp"
    bundled = binary_path().parent / name
    if bundled.exists():
        return bundled
    raise RsnewsError(
        "rsnews-mcp binary not found (looked for %s). "
        "Desktop wheels bundle it; mobile wheels may not." % bundled
    )


def _run(args: list[str], timeout: Optional[float] = None) -> str:
    binary = binary_path()
    proc = subprocess.run(
        [str(binary), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )
    if proc.returncode != 0:
        detail = proc.stderr.strip() or f"exit code {proc.returncode}"
        raise RsnewsError(f"rsnews {' '.join(args[:1])} failed: {detail}")
    return proc.stdout


def _run_json(args: list[str], timeout: Optional[float] = None) -> Any:
    return json.loads(_run(args, timeout=timeout))


def _csv(value: Optional[Union[str, Sequence[str]]]) -> Optional[str]:
    if value is None:
        return None
    if isinstance(value, str):
        return value
    return ",".join(value)


def _add_csv(args: list[str], flag: str, value: Optional[Union[str, Sequence[str]]]) -> None:
    joined = _csv(value)
    if joined:
        args += [flag, joined]


def _add_topic_rank(args: list[str], topic, topic_mode, rank_query, rank_method) -> None:
    _add_csv(args, "--topic", topic)
    if topic:
        args += ["--topic-mode", topic_mode or "any"]
    if rank_query:
        args += ["--rank-query", rank_query, "--rank-method", rank_method or "auto"]


def fetch(
    category: str = "general",
    location: Optional[str] = None,
    limit: int = 10,
    language: Optional[str] = None,
    sort: str = "date",
    time_limit: str = "d",
    full_content: bool = False,
    whitelist: Optional[Union[str, Sequence[str]]] = None,
    blacklist: Optional[Union[str, Sequence[str]]] = None,
    topic: Optional[str] = None,
    topic_mode: str = "any",
    rank_query: Optional[str] = None,
    rank_method: str = "auto",
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Fetch live category/location news (multi-tier fallback chain)."""
    args = [
        "fetch", "--format", "json",
        "--category", category,
        "--limit", str(limit),
        "--sort", sort,
        "--time-limit", time_limit,
    ]
    if location:
        args += ["--location", location]
    if language:
        args += ["--language", language]
    if full_content:
        args.append("--full-content")
    _add_csv(args, "--whitelist", whitelist)
    _add_csv(args, "--blacklist", blacklist)
    _add_topic_rank(args, topic, topic_mode, rank_query, rank_method)
    return _run_json(args, timeout=timeout)


def search(
    query: str,
    mode: str = "any",
    exclude: Optional[Union[str, Sequence[str]]] = None,
    limit: int = 10,
    language: Optional[str] = None,
    sort: str = "date",
    time_limit: str = "d",
    start_date: Optional[str] = None,
    end_date: Optional[str] = None,
    country: Optional[str] = None,
    full_content: bool = False,
    whitelist: Optional[Union[str, Sequence[str]]] = None,
    blacklist: Optional[Union[str, Sequence[str]]] = None,
    topic: Optional[str] = None,
    topic_mode: str = "any",
    rank_query: Optional[str] = None,
    rank_method: str = "auto",
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Search Google News by keyword; returns story-grouped articles."""
    args = [
        "search", query, "--format", "json",
        "--mode", mode,
        "--limit", str(limit),
        "--sort", sort,
        "--time-limit", time_limit,
    ]
    _add_csv(args, "--exclude", exclude)
    if language:
        args += ["--language", language]
    if start_date:
        args += ["--start-date", start_date]
    if end_date:
        args += ["--end-date", end_date]
    if country:
        args += ["--country", country]
    if full_content:
        args.append("--full-content")
    _add_csv(args, "--whitelist", whitelist)
    _add_csv(args, "--blacklist", blacklist)
    _add_topic_rank(args, topic, topic_mode, rank_query, rank_method)
    return _run_json(args, timeout=timeout)


def get_article(url: str, timeout: int = 15) -> dict[str, Any]:
    """Fetch and extract one article. Failures return an empty article."""
    return _run_json(
        ["extract", url, "--timeout", str(timeout), "--format", "json"],
        timeout=timeout + 30,
    )


def extract(url: str, timeout: int = 15) -> dict[str, Any]:
    """Alias for get_article()."""
    return get_article(url, timeout=timeout)


def discover(
    url: str,
    limit: int = 10,
    max_pages: Optional[int] = None,
    max_depth: Optional[int] = None,
    no_rss: bool = False,
    full_content: bool = False,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Discover articles from a website (RSS/sitemap first, then crawl)."""
    args = ["discover", url, "--format", "json", "--limit", str(limit)]
    if max_pages is not None:
        args += ["--max-pages", str(max_pages)]
    if max_depth is not None:
        args += ["--max-depth", str(max_depth)]
    if no_rss:
        args.append("--no-rss")
    if full_content:
        args.append("--full-content")
    return _run_json(args, timeout=timeout)


def search_site(
    keyword: str,
    domain: str,
    limit: int = 10,
    mode: str = "any",
    language: Optional[str] = None,
    full_content: bool = False,
    topic: Optional[str] = None,
    topic_mode: str = "any",
    rank_query: Optional[str] = None,
    rank_method: str = "auto",
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Search a single publisher domain via Google News."""
    args = [
        "search-site", keyword, domain, "--format", "json",
        "--limit", str(limit), "--mode", mode,
    ]
    if language:
        args += ["--language", language]
    if full_content:
        args.append("--full-content")
    _add_topic_rank(args, topic, topic_mode, rank_query, rank_method)
    return _run_json(args, timeout=timeout)


def cluster(
    query: Optional[str] = None,
    category: Optional[str] = None,
    location: Optional[str] = None,
    limit: int = 30,
    threshold: float = 0.75,
    min_cluster_size: int = 1,
    drop_singletons: bool = False,
    sort_by: str = "score",
    language: Optional[str] = None,
    time_limit: str = "d",
    topic: Optional[str] = None,
    topic_mode: str = "any",
    rank_query: Optional[str] = None,
    rank_method: str = "auto",
    whitelist: Optional[Union[str, Sequence[str]]] = None,
    blacklist: Optional[Union[str, Sequence[str]]] = None,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Source articles by search/category feed, then group into stories."""
    if not query and not category:
        raise ValueError("cluster: provide query= or category=")
    args = [
        "cluster", "--format", "json",
        "--limit", str(limit),
        "--threshold", str(threshold),
        "--min-cluster-size", str(min_cluster_size),
        "--sort-clusters", sort_by,
        "--time-limit", time_limit,
    ]
    if query:
        args += ["--query", query]
    if category:
        args += ["--category", category]
    if location:
        args += ["--location", location]
    if language:
        args += ["--language", language]
    if drop_singletons:
        args.append("--drop-singletons")
    _add_csv(args, "--topic", topic)
    if topic:
        args += ["--topic-mode", topic_mode]
    if rank_query:
        args += ["--rank-query", rank_query, "--rank-method", rank_method]
    _add_csv(args, "--whitelist", whitelist)
    _add_csv(args, "--blacklist", blacklist)
    return _run_json(args, timeout=timeout)


def batch_summarize(
    urls: Sequence[str],
    sentence_count: int = 3,
    workers: int = 5,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Fetch and summarize a list of article URLs."""
    args = ["summarize", "--format", "json", "--sentences", str(sentence_count), "--workers", str(workers)]
    args += list(urls)
    return _run_json(args, timeout=timeout)


def search_and_summarize(
    query: str,
    limit: int = 10,
    sentence_count: int = 3,
    workers: int = 5,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Search, then fetch+summarize each result."""
    args = [
        "summarize", "--format", "json",
        "--query", query,
        "--limit", str(limit),
        "--sentences", str(sentence_count),
        "--workers", str(workers),
    ]
    return _run_json(args, timeout=timeout)


def summarize(
    urls: Optional[Sequence[str]] = None,
    query: Optional[str] = None,
    sentence_count: int = 3,
    workers: int = 5,
    limit: int = 10,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Summarize URLs, or a keyword search when `query` is given."""
    if query:
        return search_and_summarize(query, limit=limit, sentence_count=sentence_count, workers=workers, timeout=timeout)
    if urls:
        return batch_summarize(urls, sentence_count=sentence_count, workers=workers, timeout=timeout)
    raise ValueError("summarize: provide urls or query=")


def opml(
    input_path: Union[str, os.PathLike],
    per_feed: int = 10,
    limit: int = 20,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Fetch articles from every feed in an OPML subscription file."""
    args = [
        "opml", str(input_path), "--format", "json",
        "--per-feed", str(per_feed), "--limit", str(limit),
    ]
    return _run_json(args, timeout=timeout)


def search_source(
    source: str,
    query: str,
    limit: int = 10,
    timeout: Optional[float] = None,
) -> list[dict[str, Any]]:
    """Search an extra keyless source: hackernews, bluesky, arxiv, or pubmed."""
    args = ["source", source, query, "--limit", str(limit), "--format", "json"]
    return _run_json(args, timeout=timeout)


def export_file(
    input_path: Union[str, os.PathLike],
    md: Optional[Union[str, os.PathLike]] = None,
    json: Optional[Union[str, os.PathLike]] = None,
    jsonld: Optional[Union[str, os.PathLike]] = None,
    csv: Optional[Union[str, os.PathLike]] = None,
    text: Optional[Union[str, os.PathLike]] = None,
    rss: Optional[Union[str, os.PathLike]] = None,
    atom: Optional[Union[str, os.PathLike]] = None,
    jsonfeed: Optional[Union[str, os.PathLike]] = None,
    html: Optional[Union[str, os.PathLike]] = None,
    ndjson: Optional[Union[str, os.PathLike]] = None,
    title: Optional[str] = None,
    all_members: bool = False,
    timeout: Optional[float] = None,
) -> dict[str, str]:
    """Re-export a saved JSON file to Markdown/JSON/JSON-LD/CSV/text/feeds/HTML/NDJSON."""
    requested = {
        "md": md,
        "json": json,
        "jsonld": jsonld,
        "csv": csv,
        "text": text,
        "rss": rss,
        "atom": atom,
        "jsonfeed": jsonfeed,
        "html": html,
        "ndjson": ndjson,
    }
    if not any(requested.values()):
        raise ValueError(
            "export_file: provide at least one of md/json/jsonld/csv/text/"
            "rss/atom/jsonfeed/html/ndjson"
        )
    args = ["export", str(input_path)]
    for fmt, path in requested.items():
        if path:
            args += [f"--{fmt}", str(path)]
    if title:
        args += ["--title", title]
    if all_members:
        args.append("--all-members")
    _run(args, timeout=timeout)
    return {fmt: str(path) for fmt, path in requested.items() if path}
