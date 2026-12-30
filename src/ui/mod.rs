//! Terminal UI (`tui` feature) over the synchronous `api`.
//!
//! Built with `ratatui` + `crossterm` (both pure Rust). It can either fetch
//! live articles from the configured category feed or browse a saved JSON
//! file (`rsnews tui articles.json`). Keys:
//!
//! | Key | Action |
//! |---|---|
//! | `j` / `Down`, `k` / `Up`, `g` / `G` | Move selection / jump to top or bottom |
//! | `Enter` | Open reader (loads full text in the background if needed) |
//! | `Esc` | Back to the list |
//! | `c` | Toggle story clusters (computed on demand) |
//! | `r` | Reload (re-fetch live, or re-read the input file) |
//! | `e` | Export current articles to `rsnews-tui.md` + `rsnews-tui.json` |
//! | `/` | Filter by title/source/URL (Esc in list clears) |
//! | `f` | Toggle full-content extraction on reload |
//! | `o` | Open selected article in the browser |
//! | `y` | Copy selected article URL |
//! | `?` | Toggle this help |
//! | `q` / `Ctrl+C` | Quit |

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, mpsc};
use std::time::Duration;

use ratatui::crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::{DefaultTerminal, Frame};
use serde_json::Value;

use crate::api;
use crate::config::FetchConfig;
use crate::error::{Error, Result};
use crate::export::{self, JsonOptions, MarkdownOptions};
use crate::http::{Client, Transport};
use crate::model::Article;
use crate::process::cluster::{cluster_articles, Cluster, ClusterOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    List,
    Detail,
    Clusters,
    Help,
}

#[derive(Clone, Debug)]
struct App {
    articles: Vec<Article>,
    clusters: Vec<Cluster>,
    selected: usize,
    mode: Mode,
    previous_mode: Mode,
    scroll: u16,
    status: String,
    /// A live fetch is in flight on a background thread.
    loading: bool,
    /// Generation of the latest requested load; results tagged with an
    /// older generation are dropped.
    load_generation: u64,
    /// URL whose full-text extraction is running in the background.
    pending_extraction: Option<String>,
    /// URLs whose extraction was already attempted this session
    /// (succeeded or not), so reopening them does not retry blindly.
    attempted_extractions: HashSet<String>,
    /// Substring filter over title/source/URL (list mode, `/` to edit).
    filter: String,
    /// True while `/` filter input is being typed.
    filter_input: bool,
    /// Indices into `articles` currently visible under the filter.
    /// `selected` is a position in this list, not in `articles`.
    visible: Vec<usize>,
    /// Reload with full-content extraction (toggle `f`, applies on `r`).
    full_content: bool,
}

const VISIBLE_ROWS: usize = 14;

impl App {
    fn new(articles: Vec<Article>) -> Self {
        App {
            articles,
            clusters: Vec::new(),
            selected: 0,
            mode: Mode::List,
            previous_mode: Mode::List,
            scroll: 0,
            status: format!("{} article(s) loaded", 0),
            loading: false,
            load_generation: 0,
            pending_extraction: None,
            attempted_extractions: HashSet::new(),
            filter: String::new(),
            filter_input: false,
            visible: Vec::new(),
            full_content: false,
        }
        .with_count()
    }

    fn filter_indices(articles: &[Article], filter: &str) -> Vec<usize> {
        let needle = filter.trim().to_lowercase();
        articles
            .iter()
            .enumerate()
            .filter(|(_, article)| {
                needle.is_empty()
                    || article.title.to_lowercase().contains(&needle)
                    || article.source.to_lowercase().contains(&needle)
                    || article.url.to_lowercase().contains(&needle)
            })
            .map(|(index, _)| index)
            .collect()
    }

    fn recompute_visible(&mut self) {
        let filter = self.filter.clone();
        self.visible = Self::filter_indices(&self.articles, &filter);
        if self.visible.is_empty() {
            self.selected = 0;
            self.scroll = 0;
        } else {
            self.selected = self.selected.min(self.visible.len() - 1);
            if self.selected < self.scroll as usize {
                self.scroll = self.selected as u16;
            } else if self.selected >= self.scroll as usize + VISIBLE_ROWS {
                self.scroll = (self.selected + 1 - VISIBLE_ROWS) as u16;
            }
        }
    }

    fn selected_article(&self) -> Option<&Article> {
        self.visible
            .get(self.selected)
            .and_then(|&index| self.articles.get(index))
    }

    fn selected_url(&self) -> Option<String> {
        self.selected_article()
            .map(|article| article.url.clone())
            .filter(|url| !url.trim().is_empty())
    }

    fn toggle_help(&mut self) {
        if self.mode == Mode::Help {
            self.mode = self.previous_mode;
        } else {
            self.previous_mode = self.mode;
            self.mode = Mode::Help;
        }
    }

    fn toggle_full_content(&mut self) -> bool {
        self.full_content = !self.full_content;
        self.full_content
    }

    /// Mark a new live fetch as started; returns its generation tag.
    fn begin_load(&mut self) -> u64 {
        self.load_generation += 1;
        self.loading = true;
        self.load_generation
    }

    /// Apply a finished fetch. Returns false (and changes nothing) when
    /// the result belongs to a superseded request.
    fn apply_loaded(&mut self, generation: u64, articles: Vec<Article>) -> bool {
        if generation != self.load_generation {
            return false;
        }
        self.loading = false;
        self.articles = articles;
        self.selected = 0;
        self.scroll = 0;
        self.clusters.clear();
        self.recompute_visible();
        self.status = format!("{} article(s) fetched", self.articles.len());
        true
    }

    /// URL to extract full text for, when the selected article has no
    /// body yet and extraction was not already attempted or running.
    /// Listings are metadata-only (feed title/description), so the
    /// reader loads the publisher page lazily on open instead of
    /// making every list fetch download every article up front.
    fn extraction_target(&self) -> Option<String> {
        let article = self.selected_article()?;
        if !article.text.trim().is_empty() || article.url.trim().is_empty() {
            return None;
        }
        if self.pending_extraction.as_deref() == Some(article.url.as_str())
            || self.attempted_extractions.contains(article.url.as_str())
        {
            return None;
        }
        Some(article.url.clone())
    }

    fn begin_extraction(&mut self, url: String) {
        self.pending_extraction = Some(url);
    }

    /// Merge a finished extraction into the matching article. Returns
    /// false when the result is stale or yielded no text (the reader
    /// then keeps showing the feed description, labeled as such).
    fn apply_extracted(&mut self, url: &str, extracted: Article) -> bool {
        if self.pending_extraction.as_deref() != Some(url) {
            return false;
        }
        self.pending_extraction = None;
        self.attempted_extractions.insert(url.to_string());
        let Some(article) = self.articles.iter_mut().find(|a| a.url == url) else {
            return false;
        };
        if extracted.text.trim().is_empty() {
            self.status = "Full text unavailable - showing feed description".into();
            return false;
        }
        article.text = extracted.text;
        if article.authors.is_empty() {
            article.authors = extracted.authors;
        }
        if article.publish_date.is_none() {
            article.publish_date = extracted.publish_date;
        }
        if article.published.is_empty() {
            article.published = extracted.published;
        }
        if article.description.is_empty() {
            article.description = extracted.description;
        }
        self.status = "Full text loaded".into();
        true
    }

    fn with_count(mut self) -> Self {
        self.recompute_visible();
        self.status = format!("{} article(s) loaded", self.articles.len());
        self
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.visible.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let next = self.selected as isize + delta;
        self.selected = next.clamp(0, len as isize - 1) as usize;
        if self.selected < self.scroll as usize {
            self.scroll = self.selected as u16;
        } else if self.selected >= self.scroll as usize + VISIBLE_ROWS {
            self.scroll = (self.selected + 1 - VISIBLE_ROWS) as u16;
        }
    }

    fn jump(&mut self, end: bool) {
        if self.visible.is_empty() {
            return;
        }
        self.selected = if end { self.visible.len() - 1 } else { 0 };
        self.scroll = if end {
            self.selected.saturating_sub(VISIBLE_ROWS - 1) as u16
        } else {
            0
        };
    }

    fn open_detail(&mut self) {
        if self.selected_article().is_some() {
            self.previous_mode = self.mode;
            self.mode = Mode::Detail;
        }
    }

    fn back(&mut self) {
        if self.mode == Mode::Help {
            self.mode = self.previous_mode;
            return;
        }
        if self.mode == Mode::Detail {
            self.mode = self.previous_mode;
            if self.mode == Mode::Clusters {
                self.previous_mode = Mode::List;
            }
            return;
        }
        if self.mode == Mode::List && !self.filter.is_empty() {
            self.filter.clear();
            self.recompute_visible();
        }
    }

    fn toggle_clusters(&mut self) {
        if self.mode == Mode::Clusters {
            self.mode = Mode::List;
            return;
        }
        if self.clusters.is_empty() && !self.articles.is_empty() {
            self.clusters = cluster_articles(
                self.articles.clone(),
                &ClusterOptions {
                    drop_singletons: false,
                    ..Default::default()
                },
            );
        }
        self.previous_mode = self.mode;
        self.mode = Mode::Clusters;
        self.status = format!("{} cluster(s)", self.clusters.len());
    }

    fn export(&mut self) {
        // Export the filtered view when a filter is active.
        let exported: Vec<Article> = Self::filter_indices(&self.articles, &self.filter)
            .into_iter()
            .filter_map(|index| self.articles.get(index).cloned())
            .collect();
        let md_opts = MarkdownOptions::default();
        let json_opts = JsonOptions::default();
        let md_path = Path::new("rsnews-tui.md");
        let json_path = Path::new("rsnews-tui.json");
        let outcome = export::to_markdown(&exported, Some(md_path), &md_opts)
            .and_then(|_| export::to_json(&exported, Some(json_path), &json_opts));
        match outcome {
            Ok(_) => {
                self.status = if self.filter.is_empty() {
                    "Exported rsnews-tui.md + rsnews-tui.json".into()
                } else {
                    "Exported rsnews-tui.md + rsnews-tui.json (filtered)".into()
                };
            }
            Err(err) => self.status = format!("Export failed: {err}"),
        }
    }
}

fn load_articles(input: &str) -> Result<Vec<Article>> {
    let text = std::fs::read_to_string(input)?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| Error::config(format!("invalid article JSON in {input}: {e}")))?;
    let items = if let Some(array) = value.as_array() {
        array.clone()
    } else if let Some(array) = value.get("articles").and_then(Value::as_array) {
        array.clone()
    } else {
        return Err(Error::config(
            "input JSON must be an array or an object with an `articles` array",
        ));
    };
    Ok(items.iter().map(Article::from_json).collect())
}

fn render(frame: &mut Frame, app: &App) {
    let area = frame.area();
    let chunks = ratatui::layout::Layout::vertical([
        ratatui::layout::Constraint::Length(3),
        ratatui::layout::Constraint::Min(0),
        ratatui::layout::Constraint::Length(2),
    ])
    .split(area);

    let mut header_spans = vec![
        Span::styled("rsnews", Style::default().add_modifier(Modifier::BOLD)),
        Span::raw(" | "),
        Span::raw(match app.mode {
            Mode::List => "articles",
            Mode::Detail => "reader",
            Mode::Clusters => "clusters",
            Mode::Help => "help",
        }),
    ];
    if app.full_content {
        header_spans.push(Span::raw(" | full-text reload: ON"));
    }
    if !app.filter.is_empty() {
        let suffix = if app.filter_input { " (typing)" } else { "" };
        header_spans.push(Span::raw(format!(" | filter: {}{}", app.filter, suffix)));
    }
    let header = Paragraph::new(Text::from(vec![Line::from(header_spans)]))
        .block(Block::default().borders(Borders::ALL));
    frame.render_widget(header, chunks[0]);

    match app.mode {
        Mode::List => {
            let cols = ratatui::layout::Layout::horizontal([
                ratatui::layout::Constraint::Percentage(42),
                ratatui::layout::Constraint::Percentage(58),
            ])
            .split(chunks[1]);
            render_list(frame, app, cols[0]);
            render_article(frame, app, cols[1], "Preview", 0);
        }
        Mode::Detail => render_article(frame, app, chunks[1], "Reader", app.scroll),
        Mode::Clusters => render_clusters(frame, app, chunks[1]),
        Mode::Help => render_help(frame, chunks[1]),
    }

    let help = match app.mode {
        Mode::List => {
            "j/k move  / filter  Enter read  c clusters  r reload  f full-text  o open  y copy  e export  ? help  q quit"
        }
        Mode::Detail => "Esc back  o open  y copy  q quit",
        Mode::Clusters => "c back to list  j/k scroll  ? help  q quit",
        Mode::Help => "Esc back  q quit",
    };
    let footer = Paragraph::new(Text::from(vec![
        Line::from(app.status.as_str()),
        Line::from(help),
    ]));
    frame.render_widget(footer, chunks[2]);
}

fn render_list(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    if app.visible.is_empty() {
        let text = if app.loading {
            "Loading articles…"
        } else if !app.filter.is_empty() {
            "No articles match the filter. Esc clears, / edits."
        } else {
            "No articles. Press r to reload or q to quit."
        };
        let empty = Paragraph::new(text)
            .block(Block::default().borders(Borders::ALL));
        frame.render_widget(empty, area);
        return;
    }
    let lines: Vec<Line> = app
        .visible
        .iter()
        .enumerate()
        .map(|(pos, &index)| {
            let article = &app.articles[index];
            let i = index;
            let title = if article.title.is_empty() {
                "(untitled)"
            } else {
                article.title.as_str()
            };
            let source = if article.source.is_empty() {
                ""
            } else {
                article.source.as_str()
            };
            let prefix = if pos == app.selected { "> " } else { "  " };
            let text = if source.is_empty() {
                format!("{prefix}{}", i + 1)
            } else {
                format!("{prefix}[{}] {title} - {source}", i + 1)
            };
            let style = if pos == app.selected {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            Line::from(Span::styled(text, style))
        })
        .collect();
    let title = if app.filter.is_empty() {
        "Articles".to_string()
    } else {
        format!("Articles ({}/{})", app.visible.len(), app.articles.len())
    };
    let list = Paragraph::new(Text::from(lines))
        .block(Block::default().borders(Borders::ALL).title(title))
        .scroll((app.scroll, 0));
    frame.render_widget(list, area);
}

fn render_article(
    frame: &mut Frame,
    app: &App,
    area: ratatui::layout::Rect,
    heading: &str,
    scroll: u16,
) {
    let Some(article) = app.selected_article() else {
        let empty = Paragraph::new("No article selected.")
            .block(Block::default().borders(Borders::ALL).title(heading));
        frame.render_widget(empty, area);
        return;
    };
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        if article.title.is_empty() {
            "(untitled)"
        } else {
            article.title.as_str()
        },
        Style::default().add_modifier(Modifier::BOLD),
    )));
    if !article.source.is_empty() || !article.published.is_empty() {
        lines.push(Line::from(format!("{}  {}", article.source, article.published)));
    }
    if !article.authors.is_empty() {
        lines.push(Line::from(format!("By: {}", article.authors.join(", "))));
    }
    lines.push(Line::from(article.url.as_str()));
    lines.push(Line::from(""));
    // Listings carry no body text. While extraction runs, say so
    // instead of silently presenting the feed description as the
    // article. If extraction already failed, label the fallback.
    // (Descriptions from some sources or saved files may still carry
    // HTML — strip tags so the reader never shows markup.)
    let extracting = app.pending_extraction.as_deref() == Some(article.url.as_str());
    let attempted = app.attempted_extractions.contains(article.url.as_str());
    let stripped_description;
    let body: &str = if !article.text.trim().is_empty() {
        article.text.as_str()
    } else if extracting {
        lines.push(Line::from("Loading full text…"));
        ""
    } else {
        stripped_description = crate::util::text::strip_tags(&article.description);
        if attempted {
            lines.push(Line::from(
                "Feed description (full text could not be extracted):",
            ));
        } else {
            lines.push(Line::from("Feed description:"));
        }
        lines.push(Line::from(""));
        stripped_description.as_str()
    };
    for paragraph in body.lines() {
        lines.push(Line::from(paragraph.to_string()));
    }
    let detail = Paragraph::new(Text::from(lines))
        .block(Block::default().borders(Borders::ALL).title(heading))
        .wrap(Wrap { trim: false })
        .scroll((scroll, 0));
    frame.render_widget(detail, area);
}

fn render_clusters(frame: &mut Frame, app: &App, area: ratatui::layout::Rect) {
    let mut lines: Vec<Line> = Vec::new();
    for cluster in &app.clusters {
        let label = if cluster.label.is_empty() {
            format!("Cluster {}", cluster.id)
        } else {
            cluster.label.clone()
        };
        lines.push(Line::from(Span::styled(
            format!("[{}] {} ({} article(s))", cluster.id, label, cluster.size),
            Style::default().add_modifier(Modifier::BOLD),
        )));
        if !cluster.sources.is_empty() {
            lines.push(Line::from(format!(
                "    Sources: {}",
                cluster.sources.join(", ")
            )));
        }
        lines.push(Line::from(format!("    {}", cluster.representative.url)));
        lines.push(Line::from(""));
    }
    if lines.is_empty() {
        lines.push(Line::from("No clusters."));
    }
    let view = Paragraph::new(Text::from(lines))
        .block(Block::default().borders(Borders::ALL).title("Clusters"))
        .scroll((app.scroll, 0));
    frame.render_widget(view, area);
}

fn render_help(frame: &mut Frame, area: ratatui::layout::Rect) {
    let rows: &[(&str, &str)] = &[
        ("j / k / arrows", "Move selection"),
        ("PgUp / PgDn, g / G", "Jump by page / to top or bottom"),
        ("/", "Filter by title, source, or URL (type to narrow; Enter/Esc stop; Esc in list clears)"),
        ("Enter", "Read article (loads full text in the background if needed)"),
        ("Esc", "Back / clear filter"),
        ("c", "Toggle story clusters"),
        ("r", "Reload (re-fetch live, or re-read the input file)"),
        ("f", "Toggle full-content extraction on reload"),
        ("o", "Open selected article in the browser"),
        ("y", "Copy selected article URL"),
        ("e", "Export Markdown + JSON (filtered view when a filter is active)"),
        ("?", "This help"),
        ("q / Ctrl+C", "Quit"),
    ];
    let mut lines: Vec<Line> = Vec::new();
    for (key, action) in rows {
        lines.push(Line::from(format!("{key:<22} {action}")));
    }
    let view = Paragraph::new(Text::from(lines))
        .block(Block::default().borders(Borders::ALL).title("Help"))
        .wrap(Wrap { trim: false });
    frame.render_widget(view, area);
}

/// Fetch on a background thread so a slow network never freezes the UI.
/// The result is tagged with `generation` so stale completions can be
/// dropped; if the receiver is gone (user quit) the send just fails.
fn spawn_fetch<T: Transport + Sync + 'static>(
    client: Arc<Client<T>>,
    config: FetchConfig,
    generation: u64,
    tx: mpsc::Sender<(u64, Vec<Article>)>,
) {
    std::thread::spawn(move || {
        let articles = api::fetch(&client, &config).unwrap_or_default();
        let _ = tx.send((generation, articles));
    });
}

/// Extract one publisher page on a background thread (reader open).
fn spawn_extract<T: Transport + Sync + 'static>(
    client: Arc<Client<T>>,
    url: String,
    tx: mpsc::Sender<(String, Article)>,
) {
    std::thread::spawn(move || {
        let extracted = api::get_article(&client, &url, 15);
        let _ = tx.send((url, extracted));
    });
}

fn open_in_browser(url: &str) -> bool {
    #[cfg(windows)]
    {
        // rundll32 avoids cmd.exe parsing of the URL.
        std::process::Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .is_ok()
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn().is_ok()
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(url).spawn().is_ok()
    }
}

fn copy_to_clipboard(text: &str) -> bool {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    #[cfg(windows)]
    let mut command = Command::new("clip");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("pbcopy");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut command = Command::new("xclip");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        command.args(["-selection", "clipboard"]);
    }
    let spawned = command.stdin(Stdio::piped()).spawn().or_else(|_| {
        #[cfg(all(not(windows), not(target_os = "macos")))]
        {
            Command::new("wl-copy").stdin(Stdio::piped()).spawn()
        }
        #[cfg(any(windows, target_os = "macos"))]
        {
            Err(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no clipboard tool",
            ))
        }
    });
    let mut child = match spawned {
        Ok(child) => child,
        Err(_) => return false,
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    child.wait().map(|status| status.success()).unwrap_or(false)
}

/// Re-read the offline input file (fast enough to stay on the UI thread).
fn reload_file(app: &mut App, path: &str) {
    app.selected = 0;
    app.scroll = 0;
    app.clusters.clear();
    match load_articles(path) {
        Ok(articles) => {
            app.articles = articles;
            app.recompute_visible();
            app.status = format!("{} article(s) loaded from {path}", app.articles.len());
        }
        Err(err) => app.status = format!("Load failed: {err}"),
    }
}

fn run_app<T: Transport + Sync + 'static>(
    terminal: &mut DefaultTerminal,
    client: Arc<Client<T>>,
    config: &FetchConfig,
    input: Option<&str>,
) -> Result<()> {
    let (tx, rx) = mpsc::channel::<(u64, Vec<Article>)>();
    let (extract_tx, extract_rx) = mpsc::channel::<(String, Article)>();
    let mut app = if let Some(path) = input {
        match load_articles(path) {
            Ok(articles) => App::new(articles),
            Err(err) => app_with_error(&err.to_string()),
        }
    } else {
        // Draw first, fetch in the background: the screen must never
        // sit blank waiting on the network.
        let mut app = App::new(Vec::new());
        let generation = app.begin_load();
        app.status = "Loading articles…".into();
        spawn_fetch(Arc::clone(&client), config.clone(), generation, tx.clone());
        app
    };

    loop {
        while let Ok((generation, articles)) = rx.try_recv() {
            app.apply_loaded(generation, articles);
        }
        while let Ok((url, extracted)) = extract_rx.try_recv() {
            app.apply_extracted(&url, extracted);
        }
        terminal
            .draw(|frame| render(frame, &app))
            .map_err(|e| Error::Config(format!("tui draw: {e}")))?;
        if !event::poll(Duration::from_millis(100))
            .map_err(|e| Error::Config(format!("tui event poll: {e}")))?
        {
            continue;
        }
        let Event::Key(key) =
            event::read().map_err(|e| Error::Config(format!("tui event read: {e}")))?
        else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if app.filter_input {
            match key.code {
                KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Esc | KeyCode::Enter => app.filter_input = false,
                KeyCode::Backspace => {
                    app.filter.pop();
                    app.recompute_visible();
                }
                KeyCode::Char(c) if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                    app.filter.push(c);
                    app.recompute_visible();
                }
                _ => {}
            }
            continue;
        }
        match key.code {
            KeyCode::Char('q') => break,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => break,
            KeyCode::Esc => app.back(),
            KeyCode::Enter => {
                app.open_detail();
                if let Some(url) = app.extraction_target() {
                    app.status = "Loading full text…".into();
                    app.begin_extraction(url.clone());
                    spawn_extract(Arc::clone(&client), url, extract_tx.clone());
                }
            }
            KeyCode::Char('c') if app.mode != Mode::Detail => app.toggle_clusters(),
            KeyCode::Char('o') => {
                app.status = match app.selected_url() {
                    Some(url) if open_in_browser(&url) => "Opened in browser".into(),
                    Some(_) => "Could not open browser".into(),
                    None => "No article selected".into(),
                };
            }
            KeyCode::Char('y') => {
                app.status = match app.selected_url() {
                    Some(url) if copy_to_clipboard(&url) => "URL copied".into(),
                    Some(_) => "Copy failed (no clipboard tool)".into(),
                    None => "No article selected".into(),
                };
            }
            KeyCode::Char('f') if app.mode == Mode::List => {
                let on = app.toggle_full_content();
                app.status = format!(
                    "Full-content reload: {}",
                    if on { "ON (press r)" } else { "OFF" }
                );
            }
            KeyCode::Char('/') if app.mode == Mode::List => app.filter_input = true,
            KeyCode::Char('?') => app.toggle_help(),
            KeyCode::Char('e') => app.export(),
            KeyCode::Char('r') => match input {
                Some(path) => reload_file(&mut app, path),
                None if !app.loading => {
                    let generation = app.begin_load();
                    app.status = format!(
                        "Refreshing… ({} article(s) shown)",
                        app.articles.len()
                    );
                    let mut reload_config = config.clone();
                    reload_config.discovery.full_content = app.full_content;
                    spawn_fetch(Arc::clone(&client), reload_config, generation, tx.clone());
                }
                None => {}
            },
            KeyCode::Char('j') | KeyCode::Down => app.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => app.move_selection(-1),
            KeyCode::PageDown => app.move_selection(VISIBLE_ROWS as isize),
            KeyCode::PageUp => app.move_selection(-(VISIBLE_ROWS as isize)),
            KeyCode::Char('g') | KeyCode::Home => app.jump(false),
            KeyCode::Char('G') | KeyCode::End => app.jump(true),
            _ => {}
        }
    }
    Ok(())
}

fn app_with_error(message: &str) -> App {
    let mut app = App::new(Vec::new());
    app.status = format!("Load failed: {message}");
    app
}

/// Run the interactive terminal UI until the user quits. Live
/// fetching happens on a background thread; the UI draws immediately
/// and stays responsive while a fetch is in flight.
pub fn run_tui<T: Transport + Sync + 'static>(
    client: Arc<Client<T>>,
    config: &FetchConfig,
    input: Option<&str>,
) -> Result<()> {
    let mut terminal =
        ratatui::try_init().map_err(|e| Error::Config(format!("tui init: {e}")))?;
    let result = run_app(&mut terminal, client, config, input);
    let _ = ratatui::try_restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn articles() -> Vec<Article> {
        vec![
            Article::new("One", "https://example.com/1", "A"),
            Article::new("Two", "https://example.com/2", "B"),
            Article::new("Three", "https://example.com/3", "C"),
        ]
    }

    #[test]
    fn navigation_and_modes() {
        let mut app = App::new(articles());
        assert_eq!(app.selected, 0);
        app.move_selection(1);
        assert_eq!(app.selected, 1);
        app.move_selection(10);
        assert_eq!(app.selected, 2);
        app.move_selection(-10);
        assert_eq!(app.selected, 0);
        app.jump(true);
        assert_eq!(app.selected, 2);

        app.open_detail();
        assert_eq!(app.mode, Mode::Detail);
        app.back();
        assert_eq!(app.mode, Mode::List);

        app.toggle_clusters();
        assert_eq!(app.mode, Mode::Clusters);
        assert!(!app.clusters.is_empty());
        app.toggle_clusters();
        assert_eq!(app.mode, Mode::List);
    }

    #[test]
    fn stale_load_results_are_ignored() {
        let mut app = App::new(Vec::new());
        let first = app.begin_load();
        assert!(app.loading);
        assert!(app.apply_loaded(first, articles()));
        assert_eq!(app.articles.len(), 3);
        assert!(!app.loading);

        // A superseded request finishing late must not clobber state.
        let second = app.begin_load();
        assert!(!app.apply_loaded(first, Vec::new()));
        assert_eq!(app.articles.len(), 3);
        assert!(app.loading);
        assert!(app.apply_loaded(second, articles()));
        assert!(!app.loading);
    }

    #[test]
    fn full_text_extraction_targets_and_merges() {
        let mut listing = articles();
        listing[0].description = "Feed snippet".into();
        let mut app = App::new(listing);

        // No body yet: Enter should target the selected article once.
        assert_eq!(
            app.extraction_target().as_deref(),
            Some("https://example.com/1")
        );
        app.begin_extraction("https://example.com/1".into());
        assert!(app.extraction_target().is_none());

        // A stale completion (different URL) changes nothing.
        let mut stale = Article::new("One", "https://example.com/1", "A");
        stale.text = "Stale body".into();
        assert!(!app.apply_extracted("https://example.com/other", stale));
        assert!(app.articles[0].text.is_empty());

        let mut extracted = Article::new("One", "https://example.com/1", "A");
        extracted.text = "Full body text.".into();
        extracted.authors = vec!["Jane Doe".into()];
        assert!(app.apply_extracted("https://example.com/1", extracted));
        assert_eq!(app.articles[0].text, "Full body text.");
        assert_eq!(app.articles[0].authors, vec!["Jane Doe".to_string()]);
        assert!(app.pending_extraction.is_none());
        assert!(app.extraction_target().is_none());
    }

    #[test]
    fn failed_extraction_marks_attempted() {
        let mut app = App::new(articles());
        app.begin_extraction("https://example.com/1".into());
        let empty = Article::new("One", "https://example.com/1", "A");
        assert!(!app.apply_extracted("https://example.com/1", empty));
        assert!(app.pending_extraction.is_none());
        assert!(app.attempted_extractions.contains("https://example.com/1"));
        assert!(app.articles[0].text.is_empty());
    }

    #[test]
    fn filter_maps_selection_to_articles() {
        let mut app = App::new(articles());
        assert_eq!(app.visible, vec![0, 1, 2]);

        app.filter = "two".into();
        app.recompute_visible();
        assert_eq!(app.visible, vec![1]);
        assert_eq!(
            app.selected_article().map(|a| a.title.as_str()),
            Some("Two")
        );
        // Extraction/full-text targeting follows the filtered selection.
        assert_eq!(
            app.extraction_target().as_deref(),
            Some("https://example.com/2")
        );
        app.move_selection(1);
        assert_eq!(app.selected, 0);

        app.filter.clear();
        app.recompute_visible();
        assert_eq!(app.visible, vec![0, 1, 2]);
    }

    #[test]
    fn help_and_full_content_toggles() {
        let mut app = App::new(articles());
        assert!(!app.full_content);
        assert!(app.toggle_full_content());
        assert!(!app.toggle_full_content());

        app.toggle_help();
        assert_eq!(app.mode, Mode::Help);
        app.back();
        assert_eq!(app.mode, Mode::List);
    }
}
