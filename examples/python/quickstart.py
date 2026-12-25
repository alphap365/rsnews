"""Live wrapper quickstart: search + extract (needs internet).

Prerequisite: the wheel installed (or RSNEWS_BINARY set):
    uv run --with ./dist/rsnews-0.1.0-py3-none-win_amd64.whl \
        python examples/python/quickstart.py
"""

import rsnews


def main() -> None:
    print("rsnews", rsnews.__version__, "binary:", rsnews.binary_path())
    stories = rsnews.search("climate policy", country="IN", limit=3)
    print(f"\nsearch: {len(stories)} stories")
    for story in stories:
        print("-", story.get("title"), "|", story.get("source"))

    article = rsnews.get_article("https://example.com")
    print("\nextract https://example.com ->", repr(article.get("title")))


if __name__ == "__main__":
    main()
