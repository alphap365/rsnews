"""Python wrapper around the rsnews pure-Rust news toolkit.

Functions delegate to the bundled `rsnews` binary (see `_api.binary_path`)
and return plain dicts/lists parsed from its JSON output.
"""

from ._api import (
    RsnewsError,
    batch_summarize,
    binary_path,
    cluster,
    discover,
    export_file,
    extract,
    fetch,
    get_article,
    mcp_binary_path,
    opml,
    search,
    search_and_summarize,
    search_site,
    search_source,
    summarize,
)

try:
    from importlib.metadata import version as _version

    __version__ = _version("rsnews")
except Exception:  # not installed (e.g. running from a source tree)
    __version__ = "0.2.0"

__all__ = [
    "__version__",
    "RsnewsError",
    "binary_path",
    "batch_summarize",
    "cluster",
    "discover",
    "export_file",
    "extract",
    "fetch",
    "get_article",
    "mcp_binary_path",
    "opml",
    "search",
    "search_and_summarize",
    "search_site",
    "search_source",
    "summarize",
]
