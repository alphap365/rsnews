//! MCP server (`rsnews-mcp` binary, feature `mcp`) — mirrors `mcp.py`.
//!
//! The implementation lives in `src/bin/rsnews_mcp.rs`: a manual
//! `rmcp::ServerHandler` over stdio exposing the same 13 tools
//! (`search_news`, `fetch_news`, `get_article`, `search_site_news`,
//! `discover_site_news`, `summarize_articles`,
//! `search_and_summarize_news`, `summarize_text_content`,
//! `summarize_text_with_keywords`, `filter_news`, `rank_news`,
//! `cluster_news`, `export_news`), the `open-news://capabilities`
//! resource, and the `news_briefing` prompt. Network tools run the
//! synchronous `api` on blocking threads (tokio lives only here and in
//! the binary, never in the library core).
