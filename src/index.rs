//! Persistent full-text article index (`index` feature) backed by Tantivy.
//!
//! Pure-Rust embedded search (BM25 scoring, phrase/boolean queries, stored
//! documents) over saved articles. The index lives in a directory on disk
//! (`meta.json`, segment files) and supports incremental upserts keyed by
//! URL, plus source/language/category and date-range filters.
//!
//! The rest of the crate never depends on this module unless the `index`
//! feature is enabled; `ArticleIndex` is synchronous and self-contained.

use std::ops::Bound;
use std::path::Path;

use tantivy::collector::TopDocs;
use tantivy::query::{BooleanQuery, Occur, Query, QueryParser, RangeQuery, TermQuery};
use tantivy::schema::{
    IndexRecordOption, Schema, STORED, STRING, TEXT, TantivyDocument, Value as TantivyValue,
};
use tantivy::{Index, IndexReader, IndexWriter, ReloadPolicy, Term};

use crate::error::{Error, Result};
use crate::model::Article;

fn index_error(context: &str, err: impl std::fmt::Display) -> Error {
    Error::config(format!("index {context}: {err}"))
}

/// Query options for [`ArticleIndex::search`].
#[derive(Clone, Debug, PartialEq)]
pub struct IndexQuery {
    /// Maximum number of matching articles to return.
    pub limit: usize,
    /// Exact source filter (stored `Article.source`).
    pub source: Option<String>,
    /// Exact language filter (ISO 639-1 code).
    pub language: Option<String>,
    /// Exact category filter.
    pub category: Option<String>,
    /// Inclusive lower bound on publish day (`YYYY-MM-DD`).
    pub from_date: Option<String>,
    /// Inclusive upper bound on publish day (`YYYY-MM-DD`).
    pub to_date: Option<String>,
}

impl Default for IndexQuery {
    fn default() -> Self {
        IndexQuery {
            limit: 20,
            source: None,
            language: None,
            category: None,
            from_date: None,
            to_date: None,
        }
    }
}

struct IndexFields {
    title: tantivy::schema::Field,
    description: tantivy::schema::Field,
    text: tantivy::schema::Field,
    url: tantivy::schema::Field,
    source: tantivy::schema::Field,
    language: tantivy::schema::Field,
    category: tantivy::schema::Field,
    published: tantivy::schema::Field,
    publish_date: tantivy::schema::Field,
    published_day: tantivy::schema::Field,
}

fn build_schema() -> (Schema, IndexFields) {
    let mut builder = Schema::builder();
    let title = builder.add_text_field("title", TEXT | STORED);
    let description = builder.add_text_field("description", TEXT | STORED);
    let text = builder.add_text_field("text", TEXT | STORED);
    let url = builder.add_text_field("url", STRING | STORED);
    let source = builder.add_text_field("source", STRING | STORED);
    let language = builder.add_text_field("language", STRING | STORED);
    let category = builder.add_text_field("category", STRING | STORED);
    let published = builder.add_text_field("published", STORED);
    let publish_date = builder.add_text_field("publish_date", STORED);
    let published_day = builder.add_text_field("published_day", STRING | STORED);
    let schema = builder.build();
    (
        schema,
        IndexFields {
            title,
            description,
            text,
            url,
            source,
            language,
            category,
            published,
            publish_date,
            published_day,
        },
    )
}

fn publish_day(article: &Article) -> String {
    let raw = article
        .publish_date
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_string)
        .or_else(|| {
            let parsed = crate::util::dates::parse_datetime(&article.published)?;
            Some(parsed.to_iso_offset())
        });
    raw.map(|s| s.chars().take(10).collect()).unwrap_or_default()
}

fn doc_str(doc: &TantivyDocument, field: tantivy::schema::Field) -> String {
    doc.get_first(field)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string()
}

/// Tantivy-backed article index with incremental URL-keyed upserts.
pub struct ArticleIndex {
    index: Index,
    reader: IndexReader,
    writer: IndexWriter<TantivyDocument>,
    fields: IndexFields,
}

impl ArticleIndex {
    /// Open an existing index directory or create a new one.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref();
        std::fs::create_dir_all(dir)?;
        let (schema, fields) = build_schema();
        let index = if dir.join("meta.json").exists() {
            Index::open_in_dir(dir).map_err(|e| index_error("open", e))?
        } else {
            Index::create_in_dir(dir, schema).map_err(|e| index_error("create", e))?
        };
        Self::from_index(index, fields)
    }

    /// Create a transient in-memory index (useful for tests and one-shot queries).
    pub fn in_memory() -> Result<Self> {
        let (schema, fields) = build_schema();
        let index = Index::create_in_ram(schema);
        Self::from_index(index, fields)
    }

    fn from_index(index: Index, fields: IndexFields) -> Result<Self> {
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e| index_error("reader", e))?;
        let writer = index
            .writer_with_num_threads::<TantivyDocument>(1, 50_000_000)
            .map_err(|e| index_error("writer", e))?;
        Ok(ArticleIndex {
            index,
            reader,
            writer,
            fields,
        })
    }

    /// Insert or update articles (keyed by URL) and commit + reload.
    /// Returns the number of documents indexed.
    pub fn add_articles(&mut self, articles: &[Article]) -> Result<usize> {
        let mut count = 0usize;
        for article in articles {
            if article.url.trim().is_empty() && article.title.trim().is_empty() {
                continue;
            }
            if !article.url.trim().is_empty() {
                self.writer
                    .delete_term(Term::from_field_text(self.fields.url, &article.url));
            }
            let mut doc = TantivyDocument::new();
            doc.add_text(self.fields.title, &article.title);
            doc.add_text(self.fields.description, &article.description);
            let body = article.body();
            doc.add_text(self.fields.text, body);
            doc.add_text(self.fields.url, &article.url);
            doc.add_text(self.fields.source, &article.source);
            doc.add_text(self.fields.language, &article.language);
            doc.add_text(self.fields.category, &article.category);
            doc.add_text(self.fields.published, &article.published);
            doc.add_text(
                self.fields.publish_date,
                article.publish_date.as_deref().unwrap_or(""),
            );
            doc.add_text(self.fields.published_day, publish_day(article));
            self.writer
                .add_document(doc)
                .map_err(|e| index_error("add", e))?;
            count += 1;
        }
        self.writer.commit().map_err(|e| index_error("commit", e))?;
        self.reader.reload().map_err(|e| index_error("reload", e))?;
        Ok(count)
    }

    /// Remove a document by its exact URL and commit.
    pub fn delete_url(&mut self, url: &str) -> Result<()> {
        self.writer
            .delete_term(Term::from_field_text(self.fields.url, url));
        self.writer.commit().map_err(|e| index_error("commit", e))?;
        self.reader.reload().map_err(|e| index_error("reload", e))?;
        Ok(())
    }

    /// Run a full-text query with optional facet/date filters, ranked by BM25.
    pub fn search(&self, query: &str, options: &IndexQuery) -> Result<Vec<Article>> {
        if query.trim().is_empty() {
            return Err(Error::config("index query must be non-empty"));
        }
        let limit = options.limit.max(1);
        let mut parser = QueryParser::for_index(
            &self.index,
            vec![self.fields.title, self.fields.description, self.fields.text],
        );
        parser.set_field_boost(self.fields.title, 2.0);
        let text_query = parser
            .parse_query(query)
            .map_err(|e| index_error("parse query", e))?;
        let mut clauses: Vec<(Occur, Box<dyn Query>)> = vec![(Occur::Must, text_query)];
        if let Some(source) = options.source.as_deref().filter(|s| !s.is_empty()) {
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.fields.source, source),
                    IndexRecordOption::Basic,
                )),
            ));
        }
        if let Some(language) = options.language.as_deref().filter(|s| !s.is_empty()) {
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.fields.language, language),
                    IndexRecordOption::Basic,
                )),
            ));
        }
        if let Some(category) = options.category.as_deref().filter(|s| !s.is_empty()) {
            clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.fields.category, category),
                    IndexRecordOption::Basic,
                )),
            ));
        }
        let from = crate::config::normalize_date(options.from_date.as_deref(), "from_date")?;
        let to = crate::config::normalize_date(options.to_date.as_deref(), "to_date")?;
        if let (Some(start), Some(end)) = (&from, &to) {
            if start > end {
                return Err(Error::config(format!(
                    "from_date ({start}) must not be after to_date ({end})"
                )));
            }
        }
        if from.is_some() || to.is_some() {
            let lower = match &from {
                Some(date) => Bound::Included(Term::from_field_text(self.fields.published_day, date)),
                None => Bound::Unbounded,
            };
            let upper = match &to {
                Some(date) => Bound::Included(Term::from_field_text(self.fields.published_day, date)),
                None => Bound::Unbounded,
            };
            clauses.push((Occur::Must, Box::new(RangeQuery::new(lower, upper))));
        }

        let boolean = BooleanQuery::new(clauses);
        let searcher = self.reader.searcher();
        let top = searcher
            .search(&boolean, &TopDocs::with_limit(limit).order_by_score())
            .map_err(|e| index_error("search", e))?;
        let mut articles = Vec::with_capacity(top.len());
        for (score, address) in top {
            let doc: TantivyDocument = searcher
                .doc(address)
                .map_err(|e| index_error("retrieve document", e))?;
            let mut article = Article::new(
                doc_str(&doc, self.fields.title),
                doc_str(&doc, self.fields.url),
                doc_str(&doc, self.fields.source),
            );
            article.description = doc_str(&doc, self.fields.description);
            article.text = doc_str(&doc, self.fields.text);
            article.language = doc_str(&doc, self.fields.language);
            article.category = doc_str(&doc, self.fields.category);
            article.published = doc_str(&doc, self.fields.published);
            let publish_date = doc_str(&doc, self.fields.publish_date);
            if !publish_date.is_empty() {
                article.publish_date = Some(publish_date);
            }
            article.rank_score = Some(score as f64);
            articles.push(article);
        }
        Ok(articles)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn article(title: &str, url: &str, source: &str, text: &str) -> Article {
        let mut a = Article::new(title, url, source);
        a.text = text.into();
        a.language = "en".into();
        a.category = "tech".into();
        a.publish_date = Some("2026-06-01T10:00:00+00:00".into());
        a
    }

    #[test]
    fn indexes_searches_filters_and_upserts() {
        let mut index = ArticleIndex::in_memory().unwrap();
        let items = vec![
            article(
                "Climate policy summit",
                "https://example.com/climate",
                "Wire",
                "Officials met to discuss climate targets and emissions.",
            ),
            article(
                "Local team wins final",
                "https://example.com/sport",
                "Sports Daily",
                "A late goal decided the championship match.",
            ),
        ];
        assert_eq!(index.add_articles(&items).unwrap(), 2);

        let hits = index.search("climate emissions", &IndexQuery::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].url, "https://example.com/climate");
        assert_eq!(hits[0].source, "Wire");
        assert!(hits[0].rank_score.unwrap() > 0.0);

        let filtered = index
            .search(
                "final",
                &IndexQuery {
                    source: Some("Sports Daily".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title, "Local team wins final");

        let wrong_source = index
            .search(
                "final",
                &IndexQuery {
                    source: Some("Wire".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(wrong_source.is_empty());

        let in_range = index
            .search(
                "climate",
                &IndexQuery {
                    from_date: Some("2026-06-01".into()),
                    to_date: Some("2026-06-02".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(in_range.len(), 1);
        let out_of_range = index
            .search(
                "climate",
                &IndexQuery {
                    from_date: Some("2026-07-01".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(out_of_range.is_empty());

        // Re-indexing the same URL replaces rather than duplicates.
        let updated = vec![article(
            "Climate policy summit updated",
            "https://example.com/climate",
            "Wire",
            "Updated story with new climate details.",
        )];
        index.add_articles(&updated).unwrap();
        let hits = index.search("climate", &IndexQuery::default()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "Climate policy summit updated");
    }

    #[test]
    fn rejects_empty_query_and_bad_dates() {
        let index = ArticleIndex::in_memory().unwrap();
        assert!(index.search("   ", &IndexQuery::default()).is_err());
        assert!(index
            .search(
                "climate",
                &IndexQuery {
                    from_date: Some("2026-07-01".into()),
                    to_date: Some("2026-06-01".into()),
                    ..Default::default()
                }
            )
            .is_err());
    }
}
