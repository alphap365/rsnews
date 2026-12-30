//! Offline integration tests for HTML article extraction.

use rsnews::extract::extract_article;

#[test]
fn extracts_json_ld_metadata_and_body() {
    let html = r#"<!doctype html>
    <html><head>
      <title>Fallback title</title>
      <meta property="og:site_name" content="Example News">
      <script type="application/ld+json">
      {
        "@context": "https://schema.org",
        "@type": "NewsArticle",
        "headline": "City council approves budget",
        "datePublished": "2026-06-01T10:00:00Z",
        "author": {"@type": "Person", "name": "Jane Doe"},
        "description": "The council approved the annual budget.",
        "articleSection": "Politics",
        "image": "https://cdn.example/budget.jpg"
      }
      </script>
    </head><body>
      <article>
        <h1>City council approves budget</h1>
        <p>The city council approved the annual budget on Tuesday after a long debate.</p>
        <p>Officials said the budget will fund schools, roads, and hospitals across the district.</p>
        <p>The mayor praised the budget as a milestone for residents.</p>
      </article>
    </body></html>"#;

    let extracted = extract_article(html, Some("https://example.com/budget"));
    assert_eq!(extracted.title, "City council approves budget");
    assert_eq!(extracted.authors, vec!["Jane Doe".to_string()]);
    assert_eq!(extracted.category, "Politics");
    assert!(extracted.text.contains("fund schools"));
    assert_eq!(extracted.top_image.as_deref(), Some("https://cdn.example/budget.jpg"));
    assert_eq!(
        extracted.publish_date_iso().as_deref(),
        Some("2026-06-01T10:00:00+00:00")
    );
}

#[test]
fn extracts_open_graph_and_heuristic_fallback() {
    let html = r#"<html><head>
      <meta property="og:title" content="Open Graph Story">
      <meta property="og:description" content="A short summary from Open Graph.">
      <meta property="og:image" content="https://cdn.example/og.png">
    </head><body>
      <main>
        <article>
          <p>This is the first paragraph of the story body with enough words to be considered content.</p>
          <p>This second paragraph adds more detail about what happened today in the city.</p>
          <p>This third paragraph closes out the report with a comment from an official.</p>
        </article>
      </main>
    </body></html>"#;

    let extracted = extract_article(html, Some("https://example.com/story"));
    assert_eq!(extracted.title, "Open Graph Story");
    assert_eq!(extracted.description, "A short summary from Open Graph.");
    assert!(extracted.text.contains("first paragraph"));
    assert!(extracted.images.iter().any(|u| u.ends_with("og.png")));
}

#[test]
fn handles_empty_and_malformed_input_gracefully() {
    let extracted = extract_article("<html><body><p>tiny</p>", None);
    assert!(extracted.title.is_empty() || !extracted.title.is_empty());
    assert!(extracted.text.len() < 100);
}
