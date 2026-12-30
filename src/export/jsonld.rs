//! Schema.org JSON-LD export (`ItemList` of `NewsArticle`) — mirrors
//! `export/jsonld.py`.

use std::path::Path;

use serde_json::{Map, Value};

use crate::rsnews::error::Result;
use crate::rsnews::model::Article;
use crate::rsnews::process::Cluster;

use super::{serialize, write_output};

fn news_article(article: &Article) -> Value {
    let mut result = Map::new();
    result.insert("@type".into(), "NewsArticle".into());
    let mut put = |key: &str, value: &str| {
        if !value.is_empty() {
            result.insert(key.into(), value.into());
        }
    };
    put("headline", &article.title);
    put("url", &article.url);
    put("description", &article.description);
    put("articleBody", &article.text);
    let published = article.publish_date.as_deref().unwrap_or(&article.published);
    put("datePublished", published);
    if !article.url.is_empty() {
        result.insert("@id".into(), article.url.clone().into());
        result.insert(
            "mainEntityOfPage".into(),
            serde_json::json!({"@type": "WebPage", "@id": article.url}),
        );
    }
    if !article.authors.is_empty() {
        let authors: Vec<Value> = article
            .authors
            .iter()
            .filter(|a| !a.is_empty())
            .map(|a| serde_json::json!({"@type": "Person", "name": a}))
            .collect();
        if !authors.is_empty() {
            result.insert("author".into(), Value::Array(authors));
        }
    }
    if !article.language.is_empty() {
        result.insert("inLanguage".into(), article.language.clone().into());
    }
    if !article.category.is_empty() {
        result.insert("articleSection".into(), article.category.clone().into());
    } else if !article.categories.is_empty() {
        result.insert("articleSection".into(), article.categories.clone().into());
    }
    let publisher = if !article.source.is_empty() { &article.source } else { &article.site_name };
    if !publisher.is_empty() {
        result.insert(
            "publisher".into(),
            serde_json::json!({"@type": "Organization", "name": publisher}),
        );
    }
    let mut images: Vec<String> = Vec::new();
    if let Some(top) = &article.top_image {
        if !top.is_empty() {
            images.push(top.clone());
        }
    }
    for image in &article.images {
        if !images.contains(image) {
            images.push(image.clone());
        }
    }
    if !images.is_empty() {
        result.insert("image".into(), images.into());
    }
    if !article.keywords.is_empty() {
        result.insert("keywords".into(), article.keywords.clone().into());
    }
    Value::Object(result)
}

fn item_list(elements: Vec<Value>) -> Value {
    let count = elements.len();
    serde_json::json!({
        "@context": "https://schema.org",
        "@type": "ItemList",
        "numberOfItems": count,
        "itemListElement": elements,
    })
}

fn list_item(position: usize, article: Value) -> Value {
    serde_json::json!({"@type": "ListItem", "position": position, "item": article})
}

pub fn to_jsonld(articles: &[Article], path: Option<&Path>) -> Result<String> {
    let elements: Vec<Value> = articles
        .iter()
        .enumerate()
        .map(|(i, a)| list_item(i + 1, news_article(a)))
        .collect();
    let text = serialize(&item_list(elements), Some(2));
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

pub fn to_jsonld_clusters(clusters: &[Cluster], path: Option<&Path>) -> Result<String> {
    let elements: Vec<Value> = clusters
        .iter()
        .enumerate()
        .map(|(i, cluster)| {
            let mut article = news_article(&cluster.representative);
            let mut properties: Vec<Value> = vec![serde_json::json!({
                "@type": "PropertyValue", "name": "clusterSize", "value": cluster.size,
            })];
            if !cluster.label.is_empty() {
                properties.push(serde_json::json!({
                    "@type": "PropertyValue", "name": "clusterLabel", "value": cluster.label,
                }));
            }
            if !cluster.sources.is_empty() {
                properties.push(serde_json::json!({
                    "@type": "PropertyValue", "name": "sources", "value": cluster.sources,
                }));
            }
            if let Some(first) = &cluster.first_seen {
                properties.push(serde_json::json!({
                    "@type": "PropertyValue", "name": "firstSeen", "value": first,
                }));
            }
            if let Some(last) = &cluster.last_seen {
                properties.push(serde_json::json!({
                    "@type": "PropertyValue", "name": "lastSeen", "value": last,
                }));
            }
            if let Value::Object(map) = &mut article {
                map.insert("additionalProperty".into(), Value::Array(properties));
            }
            list_item(i + 1, article)
        })
        .collect();
    let text = serialize(&item_list(elements), Some(2));
    if let Some(path) = path {
        write_output(path, &text)?;
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_itemlist() {
        let mut a = Article::new("Headline", "https://x/1", "Example");
        a.authors = vec!["Jane Doe".into()];
        a.description = "desc".into();
        let text = to_jsonld(&[a], None).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["@type"], "ItemList");
        assert_eq!(v["numberOfItems"], 1);
        let item = &v["itemListElement"][0]["item"];
        assert_eq!(item["@type"], "NewsArticle");
        assert_eq!(item["headline"], "Headline");
        assert_eq!(item["publisher"]["name"], "Example");
        assert_eq!(item["author"][0]["name"], "Jane Doe");
    }
}
