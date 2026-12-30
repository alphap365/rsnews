//! Story clustering by normalized-title similarity — mirrors
//! `processing/cluster.py` (difflib `SequenceMatcher` ratio >= threshold,
//! union-find grouping, representative = best rank/newest/longest).
//!
//! Our `SequenceMatcher` port omits difflib's autojunk heuristic, which
//! only engages for strings over 200 chars (normalized titles are far
//! shorter), so ratios match Python's for this use.

use std::collections::HashMap;

use serde_json::Value;

use crate::rsnews::model::Article;
use crate::rsnews::util::dates;
use crate::rsnews::util::text;
use crate::rsnews::util::dates::DateTime;

use super::dedupe;
use super::rank;
use super::ranker;
use super::token_filter::{self, FilterOptions};

pub const DEFAULT_THRESHOLD: f64 = 0.75;

#[derive(Clone, Debug)]
pub struct ClusterOptions {
    pub threshold: f64,
    pub min_cluster_size: usize,
    pub topic: Option<Vec<String>>,
    pub topic_mode: String,
    pub search_in: Option<Vec<String>>,
    pub rank_query: Option<String>,
    pub rank_method: String,
    pub sort_by: String,
    pub drop_singletons: bool,
}

impl Default for ClusterOptions {
    fn default() -> Self {
        ClusterOptions {
            threshold: DEFAULT_THRESHOLD,
            min_cluster_size: 1,
            topic: None,
            topic_mode: "any".into(),
            search_in: None,
            rank_query: None,
            rank_method: "auto".into(),
            sort_by: "score".into(),
            drop_singletons: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cluster {
    pub id: usize,
    pub label: String,
    pub topic: Option<String>,
    pub size: usize,
    pub score: f64,
    pub sources: Vec<String>,
    pub first_seen: Option<String>,
    pub last_seen: Option<String>,
    pub representative: Article,
    pub representative_index: usize,
    pub articles: Vec<Article>,
}

impl Cluster {
    pub fn cluster_to_article(&self) -> Article {
        let mut article = self.representative.clone();
        article.sources = self.sources.clone();
        article.similar_articles = self
            .articles
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != self.representative_index)
            .map(|(_, member)| member.clone())
            .collect();
        article.cluster_id = Some(self.id);
        article.cluster_size = Some(self.size);
        article.cluster_score = Some(self.score);
        article.first_seen = self.first_seen.clone();
        article.last_seen = self.last_seen.clone();
        article
    }

    pub fn to_value(&self) -> Value {
        serde_json::json!({
            "id": self.id,
            "label": self.label,
            "topic": self.topic,
            "size": self.size,
            "score": self.score,
            "sources": self.sources,
            "first_seen": self.first_seen,
            "last_seen": self.last_seen,
            "representative": self.representative.to_json(),
            "articles": self.articles.iter().map(Article::to_json).collect::<Vec<_>>(),
        })
    }

    pub fn from_value(value: &Value) -> Option<Cluster> {
        let rep = value.get("representative")?;
        let representative = Article::from_json(rep);
        let representative_index = value
            .get("articles")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().position(|item| {
                    item.get("url").and_then(Value::as_str) == Some(representative.url.as_str())
                        && item.get("title").and_then(Value::as_str) == Some(representative.title.as_str())
                })
            })
            .unwrap_or(0);
        Some(Cluster {
            id: value.get("id").and_then(Value::as_u64).unwrap_or(0) as usize,
            label: value.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
            topic: value.get("topic").and_then(Value::as_str).map(str::to_string),
            size: value.get("size").and_then(Value::as_u64).unwrap_or(0) as usize,
            score: value.get("score").and_then(Value::as_f64).unwrap_or(0.0),
            sources: value
                .get("sources")
                .and_then(Value::as_array)
                .map(|items| {
                    items.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()
                })
                .unwrap_or_default(),
            first_seen: value.get("first_seen").and_then(Value::as_str).map(str::to_string),
            last_seen: value.get("last_seen").and_then(Value::as_str).map(str::to_string),
            representative,
            representative_index,
            articles: value
                .get("articles")
                .and_then(Value::as_array)
                .map(|items| items.iter().map(Article::from_json).collect())
                .unwrap_or_default(),
        })
    }
}

// ---- difflib SequenceMatcher ratio (no autojunk; see module docs) ----

fn longest_match(
    a: &[char],
    b2j: &HashMap<char, Vec<usize>>,
    alo: usize,
    ahi: usize,
    blo: usize,
    bhi: usize,
) -> (usize, usize, usize) {
    let (mut best_i, mut best_j, mut best_size) = (alo, blo, 0usize);
    let mut j2len: HashMap<usize, usize> = HashMap::new();
    for i in alo..ahi {
        let mut new_j2len: HashMap<usize, usize> = HashMap::new();
        if let Some(js) = b2j.get(&a[i]) {
            for &j in js.iter().skip_while(|&&j| j < blo).take_while(|&&j| j < bhi) {
                let k = j2len.get(&j.wrapping_sub(1)).copied().unwrap_or(0) + 1;
                new_j2len.insert(j, k);
                if k > best_size {
                    best_i = i + 1 - k;
                    best_j = j + 1 - k;
                    best_size = k;
                }
            }
        }
        j2len = new_j2len;
    }
    (best_i, best_j, best_size)
}

fn matching_blocks(a: &[char], b: &[char]) -> Vec<(usize, usize, usize)> {
    // Build the b-char index once per pair (was rebuilt per segment).
    let mut b2j: HashMap<char, Vec<usize>> = HashMap::new();
    for (j, ch) in b.iter().enumerate() {
        b2j.entry(*ch).or_default().push(j);
    }
    let mut blocks = Vec::new();
    let mut queue = vec![(0usize, a.len(), 0usize, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest_match(a, &b2j, alo, ahi, blo, bhi);
        if k > 0 {
            blocks.push((i, j, k));
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    blocks.sort();
    blocks
}

fn sequence_ratio(a: &str, b: &str) -> f64 {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let total = a_chars.len() + b_chars.len();
    if total == 0 {
        return 1.0;
    }
    let matched: usize = matching_blocks(&a_chars, &b_chars).iter().map(|(_, _, k)| k).sum();
    2.0 * matched as f64 / total as f64
}

fn similar(a: &str, b: &str, threshold: f64) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    // Cheap upper bounds first (Python's real_quick_ratio/quick_ratio):
    // both bound the full ratio from above, so rejecting on them is exact.
    let len_a = a.chars().count();
    let len_b = b.chars().count();
    let total = (len_a + len_b) as f64;
    if 2.0 * (len_a.min(len_b) as f64) / total < threshold {
        return false;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in a.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let mut matches = 0usize;
    for ch in b.chars() {
        if let Some(count) = counts.get_mut(&ch) {
            if *count > 0 {
                *count -= 1;
                matches += 1;
            }
        }
    }
    if 2.0 * (matches as f64) / total < threshold {
        return false;
    }
    sequence_ratio(a, b) >= threshold
}

struct UnionFind {
    parent: Vec<usize>,
    rank: Vec<usize>,
}

impl UnionFind {
    fn new(n: usize) -> Self {
        UnionFind { parent: (0..n).collect(), rank: vec![0; n] }
    }
    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let parent = self.parent[x];
            self.parent[x] = self.parent[parent];
            x = self.parent[x];
        }
        x
    }
    fn union(&mut self, a: usize, b: usize) {
        let (mut ra, mut rb) = (self.find(a), self.find(b));
        if ra == rb {
            return;
        }
        if self.rank[ra] < self.rank[rb] {
            std::mem::swap(&mut ra, &mut rb);
        }
        self.parent[rb] = ra;
        if self.rank[ra] == self.rank[rb] {
            self.rank[ra] += 1;
        }
    }
}

fn strip_story_fields(article: &Article) -> Article {
    let mut stripped = article.clone();
    stripped.cluster_id = None;
    stripped.cluster_size = None;
    stripped.cluster_score = None;
    stripped.first_seen = None;
    stripped.last_seen = None;
    stripped.similar_articles.clear();
    stripped
}

/// Flatten story-shaped articles (representative + similar_articles)
/// back into individual member articles.
fn expand_story_articles(articles: &[Article]) -> Vec<Article> {
    let mut expanded = Vec::new();
    for article in articles {
        expanded.push(strip_story_fields(article));
        for member in &article.similar_articles {
            expanded.push(strip_story_fields(member));
        }
    }
    expanded
}

fn cluster_score(members: &[Article], now_unix: i64) -> f64 {
    let size = members.len();
    if size == 0 {
        return 0.0;
    }
    let recency = match members.iter().filter_map(ranker::article_unix).max() {
        Some(newest) => {
            let age_hours = ((now_unix - newest).max(0) as f64) / 3600.0;
            1.0 / (1.0 + age_hours / 24.0)
        }
        None => 0.5,
    };
    let rank_scores: Vec<f64> = members.iter().filter_map(|a| a.rank_score).collect();
    let mean_rank = if rank_scores.is_empty() {
        0.0
    } else {
        rank_scores.iter().sum::<f64>() / rank_scores.len() as f64
    };
    (size as f64).ln_1p() * (0.5 + 0.5 * recency) + mean_rank
}

fn pick_representative_index(members: &[Article]) -> usize {
    let mut best = 0usize;
    for i in 1..members.len() {
        let (a, b) = (&members[i], &members[best]);
        let key_a = (
            a.rank_score.unwrap_or(0.0),
            ranker::article_unix(a).unwrap_or(i64::MIN),
            a.body().chars().count(),
        );
        let key_b = (
            b.rank_score.unwrap_or(0.0),
            ranker::article_unix(b).unwrap_or(i64::MIN),
            b.body().chars().count(),
        );
        if key_a > key_b {
            best = i;
        }
    }
    best
}

/// Group articles into story clusters. See Python `cluster_articles`.
pub fn cluster_articles(articles: Vec<Article>, options: &ClusterOptions) -> Vec<Cluster> {
    if articles.is_empty() {
        return Vec::new();
    }
    let mut working = dedupe::dedupe_articles(expand_story_articles(&articles));
    if let Some(topic) = &options.topic {
        if !topic.is_empty() {
            working = token_filter::filter_articles(
                working,
                &FilterOptions {
                    topic: Some(topic.clone()),
                    topic_mode: options.topic_mode.clone(),
                    search_in: options.search_in.clone(),
                    ..Default::default()
                },
            );
        }
    }
    if working.is_empty() {
        return Vec::new();
    }
    if let Some(rank_query) = &options.rank_query {
        working = rank::rank_articles(
            working,
            Some(rank_query),
            &options.rank_method,
            options.search_in.as_deref(),
            None,
        );
    }

    let titles: Vec<String> = working.iter().map(|a| text::normalize_title(&a.title)).collect();
    let mut uf = UnionFind::new(working.len());
    let threshold = options.threshold;
    if working.len() >= 64 {
        // Similarity is the hot spot (O(n^2) difflib ratios): compute the
        // pair list in parallel, then union sequentially in the original
        // i<j order so grouping is bit-identical to the serial path.
        let workers = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(8);
        let chunk_rows = working.len().div_ceil(workers).max(1);
        let pairs: Vec<(usize, usize)> = std::thread::scope(|scope| {
            let mut handles = Vec::new();
            let mut start = 0usize;
            while start < working.len() {
                let end = (start + chunk_rows).min(working.len());
                let titles_ref = &titles;
                handles.push(scope.spawn(move || {
                    let mut local: Vec<(usize, usize)> = Vec::new();
                    for i in start..end {
                        if titles_ref[i].is_empty() {
                            continue;
                        }
                        for j in (i + 1)..titles_ref.len() {
                            if !titles_ref[j].is_empty()
                                && similar(&titles_ref[i], &titles_ref[j], threshold)
                            {
                                local.push((i, j));
                            }
                        }
                    }
                    local
                }));
                start = end;
            }
            handles
                .into_iter()
                .flat_map(|h| h.join().unwrap_or_default())
                .collect()
        });
        for (i, j) in pairs {
            uf.union(i, j);
        }
    } else {
        for i in 0..working.len() {
            if titles[i].is_empty() {
                continue;
            }
            for j in (i + 1)..working.len() {
                if !titles[j].is_empty() && similar(&titles[i], &titles[j], options.threshold) {
                    uf.union(i, j);
                }
            }
        }
    }

    // Buckets in first-encounter order (Python dict insertion order).
    let mut bucket_order: Vec<usize> = Vec::new();
    let mut buckets: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..working.len() {
        let root = uf.find(i);
        if !buckets.contains_key(&root) {
            bucket_order.push(root);
        }
        buckets.entry(root).or_default().push(i);
    }

    let min_size = if options.drop_singletons { 2 } else { options.min_cluster_size.max(1) };
    let now_unix = dates::now_unix();
    let topic_label = options.topic.as_ref().map(|terms| terms.join(", "));
    let mut clusters: Vec<Cluster> = Vec::new();
    for root in bucket_order {
        let indices = &buckets[&root];
        if indices.len() < min_size {
            continue;
        }
        let members: Vec<Article> = indices.iter().map(|&i| working[i].clone()).collect();
        let rep_index = pick_representative_index(&members);
        let unix_dates: Vec<i64> = members.iter().filter_map(ranker::article_unix).collect();
        let (first_seen, last_seen) = match (unix_dates.iter().min(), unix_dates.iter().max()) {
            (Some(first), Some(last)) => (
                Some(DateTime::from_unix(*first).to_iso_offset()),
                Some(DateTime::from_unix(*last).to_iso_offset()),
            ),
            _ => (None, None),
        };
        let mut sources: Vec<String> = Vec::new();
        for member in &members {
            for name in member.source_names() {
                if !sources.contains(&name) {
                    sources.push(name);
                }
            }
        }
        sources.sort();
        clusters.push(Cluster {
            id: 0,
            label: members[rep_index].title.clone(),
            topic: topic_label.clone(),
            size: members.len(),
            score: cluster_score(&members, now_unix),
            sources,
            first_seen,
            last_seen,
            representative: members[rep_index].clone(),
            representative_index: rep_index,
            articles: members,
        });
    }

    match options.sort_by.as_str() {
        "size" => clusters.sort_by(|a, b| b.size.cmp(&a.size)),
        "date" => clusters.sort_by(|a, b| b.last_seen.cmp(&a.last_seen)),
        _ => clusters.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal)),
    }
    for (i, cluster) in clusters.iter_mut().enumerate() {
        cluster.id = i;
    }
    clusters
}

/// Convenience wrapper with default options.
pub fn cluster_articles_default(articles: Vec<Article>) -> Vec<Cluster> {
    cluster_articles(articles, &ClusterOptions::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn art(title: &str, url: &str, source: &str) -> Article {
        Article::new(title, url, source)
    }

    #[test]
    fn sequence_ratio_matches_difflib_basics() {
        assert!((sequence_ratio("abc", "abc") - 1.0).abs() < 1e-9);
        assert_eq!(sequence_ratio("abc", "xyz"), 0.0);
        assert!(sequence_ratio("india budget 2026", "india budget 2026 explained") > 0.75);
    }

    #[test]
    fn groups_similar_titles_keeps_distinct() {
        let arts = vec![
            art("India budget 2026: key announcements", "https://a.com/1", "A News"),
            art("India budget 2026 key announcements today", "https://b.com/2", "B News"),
            art("Monsoon arrives early in Kerala", "https://c.com/3", "C News"),
        ];
        let clusters = cluster_articles(arts, &ClusterOptions::default());
        assert_eq!(clusters.len(), 2);
        assert_eq!(clusters[0].size, 2);
        assert!(clusters[0].sources.contains(&"A News".to_string()));
        assert!(clusters[0].sources.contains(&"B News".to_string()));
        let story = clusters[0].cluster_to_article();
        assert_eq!(story.similar_articles.len(), 1);
        assert!(clusters[0].id < clusters[1].id);
    }

    #[test]
    fn drop_singletons() {
        let arts = vec![art("One", "https://a.com/1", "A"), art("Two different", "https://a.com/2", "B")];
        let opts = ClusterOptions { drop_singletons: true, ..Default::default() };
        assert!(cluster_articles(arts, &opts).is_empty());
    }
}
