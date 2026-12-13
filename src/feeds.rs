//! Kostenlose Deal-Quelle: RSS-Feeds von Deal-Portalen (mydealz, DealDoktor, …).
//!
//! mydealz-Feeds enthalten pro Beitrag Händler und Preis (`<pepper:merchant>`),
//! viele Amazon-Beiträge außerdem Keepa-Werte im Text ("Amazon – Durchschnitt:
//! € 330.66 letzte 90 Tage"). Damit lässt sich der Rabatt gegenüber dem
//! 90-Tage-Durchschnitt auch ohne eigenes Keepa-Abo berechnen.
//!
//! Atom-Feeds (z. B. reddit) werden ebenfalls gelesen. Links auf Amazon-Shops
//! anderer Länder (amazon.com, amzn.to, …) liefern eine ASIN, deren Preis
//! anschließend auf amazon.de geprüft werden muss.

use crate::config::Config;
use crate::deals::{FoundDeal, Reject, SourceKind, clean_title, parse_euro};
use regex::Regex;
use std::sync::LazyLock;
use std::time::Duration;

/// Ein normalisierter Feed-Eintrag.
#[derive(Debug, Clone, Default)]
pub struct FeedEntry {
    pub guid: String,
    pub title: String,
    pub link: Option<String>,
    /// Unix-Sekunden.
    pub published: Option<i64>,
    pub merchant: Option<String>,
    pub merchant_price: Option<String>,
    pub image: Option<String>,
    pub categories: Vec<String>,
    /// Autoren (ohne "/u/"-Präfix).
    pub authors: Vec<String>,
    /// Beschreibung + Inhalt als HTML.
    pub html: String,
}

pub struct FeedClient {
    agent: ureq::Agent,
    /// reddit verlangt einen beschreibenden User-Agent.
    reddit: ureq::Agent,
    /// Für reddit-Webseiten: Abruf wie ein normaler Browser.
    browser: ureq::Agent,
    /// Zuletzt erfolgreiche reddit-Variante (wird zuerst versucht).
    reddit_preferred: std::cell::Cell<Option<usize>>,
    /// Ohne Weiterleitungen, um nur das Ziel eines Links zu lesen.
    no_redirect: ureq::Agent,
}

impl Default for FeedClient {
    fn default() -> Self {
        let ua = concat!("DealApp/", env!("CARGO_PKG_VERSION"), " (RSS-Reader)");
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(25)))
            .user_agent(ua)
            .build()
            .into();
        let reddit: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(25)))
            .user_agent(concat!(
                "windows:de.dealapp:v",
                env!("CARGO_PKG_VERSION"),
                " (personal deal notifier)"
            ))
            .build()
            .into();
        let browser: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(25)))
            .user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
            )
            .build()
            .into();
        let no_redirect: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .user_agent(ua)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build()
            .into();
        Self {
            agent,
            reddit,
            browser,
            reddit_preferred: std::cell::Cell::new(None),
            no_redirect,
        }
    }
}

impl FeedClient {
    pub fn fetch(&self, url: &str) -> Result<Vec<FeedEntry>, String> {
        if url.contains("reddit.com/") {
            return self.fetch_reddit(url);
        }
        self.fetch_with(&self.agent, url)
    }

    /// reddit: nacheinander JSON-Schnittstelle, RSS und old.reddit.com versuchen.
    fn fetch_reddit(&self, url: &str) -> Result<Vec<FeedEntry>, String> {
        let candidates = reddit_candidates(url);
        let mut order: Vec<usize> = (0..candidates.len()).collect();
        if let Some(i) = self.reddit_preferred.get() {
            order.retain(|x| *x != i);
            order.insert(0, i);
        }
        let mut errors = Vec::new();
        for i in order {
            let candidate = &candidates[i];
            let res = if candidate.contains(".json") {
                self.get_bytes(&self.reddit, candidate)
                    .and_then(|b| parse_reddit_json(&b))
            } else if candidate.contains(".rss") {
                self.fetch_with(&self.reddit, candidate)
            } else {
                self.get_page(candidate).and_then(|page| {
                    let entries = parse_reddit_html(&page);
                    if entries.is_empty() && is_reddit_challenge(&page) {
                        Err("reddit verlangt eine Browser-Prüfung (JavaScript) – wird nicht umgangen".into())
                    } else if entries.is_empty() {
                        save_debug_file("reddit.html", &page);
                        Err(format!(
                            "Seite geladen, aber keine Beiträge erkannt – {} (gespeichert unter debug/reddit.html)",
                            page_summary(&page)
                        ))
                    } else {
                        Ok(entries)
                    }
                })
            };
            match res {
                Ok(entries) => {
                    self.reddit_preferred.set(Some(i));
                    return Ok(entries);
                }
                Err(e) => errors.push(format!("{candidate}: {e}")),
            }
            std::thread::sleep(Duration::from_millis(800));
        }
        Err(format!(
            "alle Varianten fehlgeschlagen – {}",
            errors.join(" | ")
        ))
    }

    /// Webseite wie ein Browser abrufen.
    fn get_page(&self, url: &str) -> Result<String, String> {
        let mut resp = self
            .browser
            .get(url)
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .header("Accept-Language", "de-DE,de;q=0.9,en;q=0.8")
            .call()
            .map_err(|e| match e {
                ureq::Error::StatusCode(403) => {
                    "Zugriff verweigert (403) – die Seite blockiert diesen Anschluss".to_string()
                }
                ureq::Error::StatusCode(c) => format!("HTTP {c}"),
                other => other.to_string(),
            })?;
        resp.body_mut()
            .with_config()
            .limit(20 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| e.to_string())
    }

    fn fetch_with(&self, agent: &ureq::Agent, url: &str) -> Result<Vec<FeedEntry>, String> {
        parse(&self.get_bytes(agent, url)?)
    }

    fn get_bytes(&self, agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, String> {
        let mut resp = agent
            .get(url)
            .header(
                "Accept",
                "application/rss+xml, application/atom+xml, application/xml, text/xml",
            )
            .call()
            .map_err(|e| match e {
                ureq::Error::StatusCode(403) => {
                    "Zugriff verweigert (403) – die Seite blockiert diesen Anschluss".to_string()
                }
                ureq::Error::StatusCode(404) => "Feed nicht gefunden (404)".to_string(),
                ureq::Error::StatusCode(429) => {
                    "Zu viele Anfragen (429) – nächster Versuch beim nächsten Durchlauf".to_string()
                }
                other => other.to_string(),
            })?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(20 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// ASIN eines mydealz-Beitrags über dessen Weiterleitungslink ermitteln,
    /// ohne Amazon selbst aufzurufen (nur der `Location`-Header wird gelesen).
    pub fn resolve_mydealz_asin(&self, deal_url: &str) -> Option<String> {
        let id = mydealz_thread_id(deal_url)?;
        let resp = self
            .no_redirect
            .get(format!("https://www.mydealz.de/visit/threadmain/{id}"))
            .call()
            .ok()?;
        let location = resp.headers().get("location")?.to_str().ok()?;
        find_asin(&percent_decode(location))
    }

    /// Amazon-Kurzlink (amzn.to, amzn.eu, a.co) auflösen: liefert die ASIN aus
    /// dem Weiterleitungsziel, ohne die Produktseite abzurufen.
    pub fn resolve_short_link(&self, url: &str) -> Option<String> {
        let resp = self.no_redirect.get(url).call().ok()?;
        let location = resp.headers().get("location")?.to_str().ok()?;
        find_amazon_link(&percent_decode(location)).map(|l| l.asin)
    }
}

/// Abruf-Varianten für einen reddit-Feed: JSON, RSS wie angegeben, old.reddit.com.
pub fn reddit_candidates(url: &str) -> Vec<String> {
    let base = url
        .split('?')
        .next()
        .unwrap_or(url)
        .trim_end_matches(".rss")
        .trim_end_matches('/')
        .trim_end_matches(".json")
        .to_string();
    let rss = if url.contains(".rss") {
        url.to_string()
    } else {
        format!("{base}/.rss")
    };
    let page = format!("{base}/");
    vec![
        page.clone(),
        page.replacen("://www.reddit.com", "://old.reddit.com", 1),
        format!("{base}.json?limit=50&raw_json=1"),
        rss.clone(),
        rss.replacen("://www.reddit.com", "://old.reddit.com", 1),
    ]
}

/// Datei zur Diagnose unter `<Datenordner>/debug` ablegen.
fn save_debug_file(name: &str, content: &str) {
    let dir = crate::config::Config::dir().join("debug");
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = std::fs::write(dir.join(name), content);
    }
}

/// Seitentitel und Textanfang einer Webseite für Fehlermeldungen.
pub fn page_summary(page: &str) -> String {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(page);
    let title = Selector::parse("title")
        .ok()
        .and_then(|s| doc.select(&s).next().map(|t| t.text().collect::<String>()))
        .unwrap_or_default();
    let body = Selector::parse("body")
        .ok()
        .and_then(|s| doc.select(&s).next())
        .map(|b| {
            b.text()
                .collect::<Vec<_>>()
                .join(" ")
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    let snippet: String = body.chars().take(160).collect();
    format!("Titel: „{}“, Text: „{snippet}“", title.trim())
}

/// reddit-Bot-Prüfung: Seite, die per JavaScript eine "solution" berechnet.
fn is_reddit_challenge(page: &str) -> bool {
    page.len() < 50_000 && page.contains("\"solution\"") && !page.contains("shreddit-post")
}

fn reddit_time(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s)
        .or_else(|_| chrono::DateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S%.f%z"))
        .ok()
        .map(|d| d.timestamp())
}

/// Beiträge aus einer reddit-Webseite lesen: neue Oberfläche (`<shreddit-post>`)
/// oder old.reddit.com (`div.thing`).
pub fn parse_reddit_html(page: &str) -> Vec<FeedEntry> {
    use scraper::{Html, Selector};
    let doc = Html::parse_document(page);
    let mut out = Vec::new();

    let new_ui = Selector::parse("shreddit-post").expect("Selektor");
    for el in doc.select(&new_ui) {
        let a = |k: &str| el.value().attr(k).map(str::to_string);
        let (Some(title), Some(permalink)) = (a("post-title"), a("permalink")) else {
            continue;
        };
        let link = a("content-href").unwrap_or_default();
        out.push(FeedEntry {
            guid: a("id").unwrap_or_else(|| permalink.clone()),
            title: clean_title(&title),
            link: Some(absolute_reddit(&permalink)),
            published: a("created-timestamp").as_deref().and_then(reddit_time),
            merchant: None,
            merchant_price: None,
            image: None,
            categories: a("subreddit-prefixed-name").into_iter().collect(),
            authors: a("author")
                .map(|x| normalize_author(&x))
                .into_iter()
                .collect(),
            html: format!(r#"<a href="{link}">[link]</a>"#),
        });
    }

    let old_ui = Selector::parse("div.thing[data-fullname]").expect("Selektor");
    let title_sel = Selector::parse("a.title").expect("Selektor");
    for el in doc.select(&old_ui) {
        let a = |k: &str| el.value().attr(k).map(str::to_string);
        let Some(title) = el
            .select(&title_sel)
            .next()
            .map(|t| t.text().collect::<String>())
        else {
            continue;
        };
        let permalink = a("data-permalink").unwrap_or_default();
        let link = a("data-url").unwrap_or_default();
        let thumb = Selector::parse("a.thumbnail img").expect("Selektor");
        out.push(FeedEntry {
            guid: a("data-fullname").unwrap_or_default(),
            title: clean_title(&title),
            link: Some(absolute_reddit(&permalink)),
            published: a("data-timestamp")
                .and_then(|t| t.parse::<i64>().ok())
                .map(|ms| ms / 1000),
            merchant: None,
            merchant_price: None,
            image: el
                .select(&thumb)
                .next()
                .and_then(|i| i.value().attr("src"))
                .map(|s| {
                    if s.starts_with("//") {
                        format!("https:{s}")
                    } else {
                        s.to_string()
                    }
                }),
            categories: a("data-subreddit").into_iter().collect(),
            authors: a("data-author")
                .map(|x| normalize_author(&x))
                .into_iter()
                .collect(),
            html: format!(r#"<a href="{link}">[link]</a>"#),
        });
    }
    out
}

fn absolute_reddit(permalink: &str) -> String {
    if permalink.starts_with("http") {
        permalink.to_string()
    } else {
        format!("https://www.reddit.com{permalink}")
    }
}

#[derive(serde::Deserialize)]
struct RedditListing {
    data: RedditListingData,
}

#[derive(serde::Deserialize)]
struct RedditListingData {
    children: Vec<RedditChild>,
}

#[derive(serde::Deserialize)]
struct RedditChild {
    data: RedditPost,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct RedditPost {
    name: String,
    title: String,
    author: String,
    url: Option<String>,
    permalink: String,
    created_utc: f64,
    thumbnail: Option<String>,
    selftext_html: Option<String>,
    subreddit: String,
}

/// reddit-JSON-Listing (`…/new.json`) in Feed-Einträge umwandeln.
pub fn parse_reddit_json(bytes: &[u8]) -> Result<Vec<FeedEntry>, String> {
    let listing: RedditListing =
        serde_json::from_slice(bytes).map_err(|e| format!("Keine gültige reddit-Antwort: {e}"))?;
    Ok(listing
        .data
        .children
        .into_iter()
        .map(|c| {
            let p = c.data;
            let mut html = String::new();
            if let Some(u) = &p.url {
                html.push_str(&format!(r#"<a href="{u}">[link]</a> "#));
            }
            html.push_str(p.selftext_html.as_deref().unwrap_or_default());
            FeedEntry {
                guid: p.name,
                title: clean_title(&p.title),
                link: Some(format!("https://www.reddit.com{}", p.permalink)),
                published: Some(p.created_utc as i64),
                merchant: None,
                merchant_price: None,
                image: p.thumbnail.filter(|t| t.starts_with("http")),
                categories: vec![p.subreddit],
                authors: vec![normalize_author(&p.author)],
                html,
            }
        })
        .collect())
}

/// Beitrags-ID aus einem mydealz-Link ("…/deals/titel-2894025").
pub fn mydealz_thread_id(url: &str) -> Option<String> {
    if !url.contains("mydealz.de/") {
        return None;
    }
    let tail = url.trim_end_matches('/').rsplit('-').next()?;
    let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
    (digits.len() >= 4).then_some(digits)
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// RSS 2.0 oder Atom lesen.
pub fn parse(bytes: &[u8]) -> Result<Vec<FeedEntry>, String> {
    match rss::Channel::read_from(bytes) {
        Ok(channel) => Ok(channel.items().iter().map(entry_from_item).collect()),
        Err(rss_err) => match atom_syndication::Feed::read_from(bytes) {
            Ok(feed) => Ok(feed.entries().iter().map(entry_from_atom).collect()),
            Err(_) => Err(format!("Kein gültiger RSS-/Atom-Feed: {rss_err}")),
        },
    }
}

fn entry_from_atom(e: &atom_syndication::Entry) -> FeedEntry {
    let mut html = e
        .content()
        .and_then(|c| c.value())
        .unwrap_or_default()
        .to_string();
    if let Some(s) = e.summary() {
        html.push('\n');
        html.push_str(&s.value);
    }
    let link = e
        .links()
        .iter()
        .find(|l| l.rel() == "alternate")
        .or_else(|| e.links().first())
        .map(|l| strip_tracking(l.href()));
    let image = e
        .extensions()
        .get("media")
        .and_then(|m| m.get("thumbnail"))
        .and_then(|v| v.first())
        .and_then(|x| x.attrs.get("url").cloned());
    FeedEntry {
        guid: e.id().to_string(),
        title: clean_title(&e.title().value),
        link,
        published: Some(e.published().unwrap_or(e.updated()).timestamp()),
        merchant: None,
        merchant_price: None,
        image: image.or_else(|| first_image(&html)),
        categories: e
            .categories()
            .iter()
            .map(|c| c.term().to_string())
            .collect(),
        authors: e
            .authors()
            .iter()
            .map(|a| normalize_author(a.name()))
            .collect(),
        html,
    }
}

/// "/u/Name" oder "u/Name" → "name".
pub fn normalize_author(s: &str) -> String {
    s.trim()
        .trim_start_matches('/')
        .trim_start_matches("u/")
        .to_lowercase()
}

fn entry_from_item(item: &rss::Item) -> FeedEntry {
    let ext = |ns: &str, name: &str| {
        item.extensions()
            .get(ns)
            .and_then(|m| m.get(name))
            .and_then(|v| v.first())
    };
    let merchant = ext("pepper", "merchant");
    let image = ext("media", "thumbnail")
        .or_else(|| ext("media", "content"))
        .and_then(|e| e.attrs.get("url").cloned());

    let mut html = item.description().unwrap_or_default().to_string();
    if let Some(c) = item.content() {
        html.push('\n');
        html.push_str(c);
    }
    let link = item.link().map(strip_tracking);
    FeedEntry {
        guid: item
            .guid()
            .map(|g| g.value().to_string())
            .or_else(|| link.clone())
            .unwrap_or_else(|| item.title().unwrap_or_default().to_string()),
        title: clean_title(item.title().unwrap_or_default()),
        link,
        published: item
            .pub_date()
            .and_then(|d| chrono::DateTime::parse_from_rfc2822(d).ok())
            .map(|d| d.timestamp()),
        merchant: merchant.and_then(|m| m.attrs.get("name").cloned()),
        merchant_price: merchant.and_then(|m| m.attrs.get("price").cloned()),
        image: image.or_else(|| first_image(&html)),
        categories: item
            .categories()
            .iter()
            .map(|c| c.name().trim().to_string())
            .collect(),
        authors: item
            .author()
            .or_else(|| {
                item.dublin_core_ext()
                    .and_then(|dc| dc.creators().first().map(String::as_str))
            })
            .map(|a| vec![normalize_author(a)])
            .unwrap_or_default(),
        html,
    }
}

fn strip_tracking(url: &str) -> String {
    match url.split_once("?utm_") {
        Some((base, _)) => base.to_string(),
        None => url.to_string(),
    }
}

static RE_IMG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<img[^>]+src="([^"]+)""#).unwrap());
static RE_ASIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"amazon\.de/(?:[^"'\s<>]*?/)?(?:dp|gp/product|gp/aw/d)/([A-Z0-9]{10})"#).unwrap()
});
static RE_PRICE_TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:für|nur|ab|jetzt)\s*(\d[\d.]*(?:,\d{1,2})?)\s*(?:€|euro)").unwrap()
});
static RE_ANY_PRICE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\d[\d.]*,\d{2})\s*€").unwrap());
static RE_KEEPA_AVG90: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(Amazon|Neu)\s*[–-]\s*Durchschnitt:\s*€\s*([\d.,]+)\s*letzte 90 Tage").unwrap()
});
static RE_KEEPA_AVG180: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(Amazon|Neu)\s*[–-]\s*Durchschnitt:\s*€\s*([\d.,]+)\s*letzte 180 Tage").unwrap()
});
static RE_KEEPA_MIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(Amazon|Neu)\s*[–-]\s*Tiefster:\s*€\s*([\d.,]+)").unwrap());
static RE_AMAZON_ANY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"amazon\.((?:com\.)?[a-z]{2,3}|co\.[a-z]{2})/(?:[^"'\s<>]*?/)?(?:dp|gp/product|gp/aw/d)/([A-Z0-9]{10})"#,
    )
    .unwrap()
});
static RE_SHORT_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"https?://(?:amzn\.to|amzn\.eu|a\.co)/[^\s"'<>]+"#).unwrap());
static RE_FOREIGN_PRICE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:[$£]|USD\s?|GBP\s?|CAD\s?)\s?\d[\d,]*(?:\.\d{1,2})?").unwrap()
});
static RE_PERCENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d{1,2})\s?%").unwrap());
static RE_AMAZON_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bamazon(\.de)?\b(\.[a-z]{2,3})?").unwrap());

fn first_image(html: &str) -> Option<String> {
    RE_IMG.captures(html).map(|c| c[1].to_string())
}

/// Erste in Text/HTML gefundene amazon.de-ASIN.
pub fn find_asin(html: &str) -> Option<String> {
    RE_ASIN.captures(html).map(|c| c[1].to_string())
}

/// Ein Amazon-Produktlink beliebiger Länder-Domain.
#[derive(Debug, Clone, PartialEq)]
pub struct AmazonLink {
    /// Domain-Endung, z. B. "de", "com", "co.uk".
    pub tld: String,
    pub asin: String,
}

/// Erster Amazon-Produktlink im Text; amazon.de wird bevorzugt.
pub fn find_amazon_link(html: &str) -> Option<AmazonLink> {
    let links: Vec<AmazonLink> = RE_AMAZON_ANY
        .captures_iter(html)
        .map(|c| AmazonLink {
            tld: c[1].to_string(),
            asin: c[2].to_string(),
        })
        .collect();
    links
        .iter()
        .find(|l| l.tld == "de")
        .or(links.first())
        .cloned()
}

/// Passt der Eintrag zum Autoren-Filter des Feeds (leer = alle)?
pub fn matches_authors(entry: &FeedEntry, filter: &[String]) -> bool {
    filter.is_empty()
        || entry.authors.iter().any(|a| {
            filter
                .iter()
                .any(|f| normalize_author(f) == normalize_author(a))
        })
}

/// Keepa-Wert aus dem Beitragstext; "Amazon" hat Vorrang vor "Neu".
fn keepa_value(re: &Regex, text: &str) -> Option<i64> {
    let mut neu = None;
    for c in re.captures_iter(text) {
        let v = parse_euro(&c[2]);
        if &c[1] == "Amazon" {
            return v;
        }
        neu = neu.or(v);
    }
    neu
}

/// Ist der Händler Amazon Deutschland?
fn is_amazon_de(entry: &FeedEntry) -> bool {
    if let Some(m) = &entry.merchant {
        let m = m.trim().to_lowercase();
        return m == "amazon" || m == "amazon.de" || m == "amazon de";
    }
    // Feeds ohne Händlerfeld: amazon.de-Link oder "Amazon" (ohne Auslands-Domain) im Text.
    if find_asin(&entry.html).is_some() {
        return true;
    }
    let text = format!("{} {}", entry.title, entry.html);
    RE_AMAZON_WORD
        .captures_iter(&text)
        .any(|c| c.get(2).is_none() || c.get(1).is_some())
}

/// Passt der Eintrag zum Kategorie-Filter des Feeds (leer = alles)?
pub fn matches_categories(entry: &FeedEntry, filter: &[String]) -> bool {
    filter.is_empty()
        || entry
            .categories
            .iter()
            .any(|c| filter.iter().any(|f| f.eq_ignore_ascii_case(c)))
}

/// Stammt der Feed von Keepa (persönlicher Preisalarm-Feed, `rss.keepa.com`)?
pub fn is_keepa_feed(url: &str) -> bool {
    url.contains("keepa.com")
}

static RE_KEEPA_LINK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"keepa\.com/[^"'\s<>]*?product/(\d+)-([A-Z0-9]{10})"#).unwrap());
static RE_EURO_ANY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:€|EUR)\s*(\d[\d.,]*\d)|(\d[\d.,]*\d|\d)\s*(?:€|EUR)").unwrap()
});

/// Eintrag eines Keepa-Preisalarm-Feeds in einen Deal umwandeln. Ein Alarm
/// bedeutet: Die selbst gesetzte Preisschwelle wurde erreicht – daher gelten
/// Stichwort- und Preisfilter hier nicht.
pub fn keepa_alert_to_deal(
    entry: &FeedEntry,
    feed_name: &str,
    cfg: &Config,
    now: i64,
) -> Result<FoundDeal, Reject> {
    if let Some(ts) = entry.published
        && now - ts > cfg.feed_max_age_hours as i64 * 3600
    {
        return Err(Reject::TooOld);
    }
    let all = format!(
        "{} {} {}",
        entry.link.as_deref().unwrap_or_default(),
        entry.guid,
        entry.html
    );
    // ASIN: Keepa-Produktlink (mit Keepa-Domain-ID, 3 = amazon.de) oder Amazon-Link.
    let (asin, tld) = if let Some(c) = RE_KEEPA_LINK.captures(&all) {
        let tld = match &c[1] {
            "3" => "de",
            "1" => "com",
            "2" => "co.uk",
            "4" => "fr",
            "8" => "it",
            "9" => "es",
            _ => "?",
        };
        (c[2].to_string(), tld.to_string())
    } else if let Some(l) = find_amazon_link(&all) {
        (l.asin, l.tld)
    } else {
        save_debug_file(
            "keepa_feed_item.html",
            &format!("{}\n{}\n{}", entry.title, all, entry.guid),
        );
        return Err(Reject::NoAsin);
    };

    let mut d = FoundDeal::new(SourceKind::Feed, feed_name, format!("feed:{}", entry.guid));
    d.title = entry.title.clone();
    d.asin = asin;
    d.url = Some(cfg.product_url(&d.asin));
    d.image_url = entry.image.clone();
    d.seen_at = entry.published.unwrap_or(now);
    d.target_reached = true;
    d.merchant = Some(if tld == "de" {
        "Amazon".into()
    } else {
        format!("Amazon.{tld}")
    });
    let text = format!("{} {}", entry.title, clean_title(&entry.html));
    if tld == "de" {
        d.price = RE_EURO_ANY
            .captures(&text)
            .and_then(|c| c.get(1).or(c.get(2)))
            .and_then(|m| parse_euro(m.as_str()));
    } else {
        // Alarm für einen anderen Amazon-Shop: deutschen Preis erst prüfen.
        d.needs_de_check = true;
        d.note = Some(format!("Keepa-Alarm für amazon.{tld}"));
    }
    Ok(d)
}

/// Feed-Eintrag in einen Deal umwandeln und filtern.
pub fn to_deal(
    entry: &FeedEntry,
    feed_name: &str,
    cfg: &Config,
    now: i64,
) -> Result<FoundDeal, Reject> {
    if let Some(ts) = entry.published
        && now - ts > cfg.feed_max_age_hours as i64 * 3600
    {
        return Err(Reject::TooOld);
    }
    if cfg.merchant_excluded(entry.merchant.as_deref(), &entry.title) {
        return Err(Reject::ExcludedMerchant);
    }
    let amazon = is_amazon_de(entry);
    // Link auf einen Amazon-Shop eines anderen Landes (oder Kurzlink): Der Artikel
    // wird später auf amazon.de gesucht und nur mit deutschem Preis gemeldet.
    let foreign = if amazon {
        None
    } else {
        find_amazon_link(&entry.html)
            .filter(|l| l.tld != "de")
            .map(|l| (Some(l), None))
            .or_else(|| {
                RE_SHORT_LINK
                    .find(&entry.html)
                    .map(|m| (None, Some(m.as_str().to_string())))
            })
    };
    if cfg.feeds_only_amazon && !amazon && foreign.is_none() {
        return Err(Reject::NotAmazon);
    }
    if !cfg.title_matches(&entry.title) {
        return Err(Reject::Keyword);
    }

    let mut d = FoundDeal::new(SourceKind::Feed, feed_name, format!("feed:{}", entry.guid));
    d.title = entry.title.clone();
    d.url = entry.link.clone();
    d.image_url = entry.image.clone();
    d.seen_at = entry.published.unwrap_or(now);
    d.merchant = entry
        .merchant
        .clone()
        .or_else(|| amazon.then(|| "Amazon".to_string()));
    if amazon && let Some(asin) = find_asin(&entry.html) {
        d.asin = asin;
    }
    if let Some((link, short)) = foreign {
        d.needs_de_check = true;
        d.merchant = Some(match &link {
            Some(l) => format!("Amazon.{}", l.tld),
            None => "Amazon (Kurzlink)".into(),
        });
        if let Some(l) = link {
            d.asin = l.asin;
        }
        d.pending_link = short;
        // Preis/Rabatt der Quelle nur als Hinweis (andere Währung bzw. anderer Shop).
        let mut note = Vec::new();
        if let Some(p) = RE_FOREIGN_PRICE.find(&entry.title) {
            note.push(format!("Preis laut Quelle: {}", p.as_str()));
        }
        if let Some(c) = RE_PERCENT.captures(&entry.title) {
            note.push(format!("Rabatt laut Quelle: {} %", &c[1]));
        }
        if !note.is_empty() {
            d.note = Some(note.join(" · "));
        }
        return Ok(d);
    }

    d.price = entry
        .merchant_price
        .as_deref()
        .and_then(parse_euro)
        .or_else(|| {
            RE_PRICE_TITLE
                .captures(&entry.title)
                .and_then(|c| parse_euro(&c[1]))
        })
        .or_else(|| {
            RE_ANY_PRICE
                .captures(&entry.title)
                .and_then(|c| parse_euro(&c[1]))
        });
    if let Some(p) = d.price
        && !cfg.price_in_range(p)
    {
        return Err(Reject::PriceRange);
    }

    // Vergleichspreis: Keepa-Daten im Beitrag > Streichpreis.
    let text = crate::deals::clean_title(&entry.html);
    if let Some(avg90) = keepa_value(&RE_KEEPA_AVG90, &text) {
        d.reference = Some(avg90);
        d.reference_label = "Ø 90 Tage (Keepa-Werte im Beitrag)".into();
        d.avg180 = keepa_value(&RE_KEEPA_AVG180, &text);
        d.all_time_min = keepa_value(&RE_KEEPA_MIN, &text);
        d.recompute_discount();
        if let (Some(p), Some(min)) = (d.price, d.all_time_min) {
            d.is_all_time_low = p <= min;
        }
        if d.discount_pct
            .is_some_and(|x| x < cfg.min_discount_pct as f64)
        {
            return Err(Reject::TooSmallDiscount);
        }
    } else if let Some((r, label)) = find_reference(&entry.title, &text, d.price) {
        d.reference = Some(r);
        d.reference_label = label.into();
        d.recompute_discount();
    }
    Ok(d)
}

/// Vergleichspreise im Beitrag, nach Zuverlässigkeit geordnet:
/// (Muster, Bezeichnung, nur im Titel suchen).
static REFERENCE_PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    const P: &str = r"(\d[\d.]*(?:,\d{1,2})?)\s*(?:€|EUR|Euro)";
    [
        (
            format!(r"Nächstes erfasstes Angebot[^:]{{0,60}}:\s*{P}"),
            "nächster Händler (idealo)",
        ),
        (
            format!(r"(?i)\bPVG\b[^0-9€\n]{{0,30}}{P}"),
            "Preisvergleich laut Beitrag",
        ),
        (
            format!(r"(?i)Vergleichspreis[^0-9€\n]{{0,30}}{P}"),
            "Vergleichspreis laut Beitrag",
        ),
        (
            format!(r"(?i)(?:idealo|geizhals)(?:[^0-9€\n.]|\.de){{0,40}}{P}"),
            "Preisvergleich laut Beitrag",
        ),
        (
            format!(r"(?i)\bUVP\b[^0-9€\n]{{0,15}}{P}"),
            "UVP laut Beitrag",
        ),
        (format!(r"(?i)\bstatt\s*{P}"), "Streichpreis laut Beitrag"),
    ]
    .into_iter()
    .map(|(re, label)| (Regex::new(&re).expect("gültiges Muster"), label))
    .collect()
});

/// Ersten plausiblen Vergleichspreis (höher als der Deal-Preis) finden.
pub fn find_reference(title: &str, text: &str, price: Option<i64>) -> Option<(i64, &'static str)> {
    REFERENCE_PATTERNS.iter().find_map(|(re, label)| {
        [title, text].iter().find_map(|t| {
            re.captures_iter(t)
                .filter_map(|c| parse_euro(&c[1]))
                .find(|r| price.is_none_or(|p| *r as f64 > p as f64 * 1.01))
                .map(|r| (r, *label))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MYDEALZ: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss xmlns:content="http://purl.org/rss/1.0/modules/content/" xmlns:media="http://search.yahoo.com/mrss/" xmlns:pepper="http://www.pepper.com/rss" version="2.0"><channel><title>mydealz</title><link>https://www.mydealz.de</link><description/>
<item><category><![CDATA[Elektronik]]></category><pepper:merchant name="Amazon" price="265,69€"/>
<media:thumbnail url="https://static.mydealz.de/threads/x/1.jpg" width="100" height="100"/>
<title><![CDATA[Beispiel SATA SSD 2 TB | Prime]]></title>
<description><![CDATA[<strong>265,69€ - Amazon</strong><p>Historische Preise – Keepa</p><p>• Amazon – Tiefster: € 265.69 Dez 11, 2026<br />• Neu – Tiefster: € 265.69 Dez 11, 2026<br />• Amazon – Höchster: € 460.99 Jun 3, 2026<br />• Amazon – Durchschnitt: € 330.66 letzte 90 Tage<br />• Neu – Durchschnitt: € 320.00 letzte 90 Tage<br />• Amazon – Durchschnitt: € 337.01 letzte 180 Tage</p><a href="https://www.amazon.de/dp/B0H1WM9WYK?tag=x">Link</a>]]></description>
<link>https://www.mydealz.de/deals/beispiel-ssd-2894025?utm_source=rss&amp;utm_medium=rss</link>
<pubDate>Sun, 13 Dec 2026 09:42:00 +0100</pubDate><guid>https://www.mydealz.de/deals/beispiel-ssd-2894025</guid></item>
<item><pepper:merchant name="Amazon.fr" price="96,11€"/><title><![CDATA[[Amazon FR] Netzteil 850W]]></title><description><![CDATA[x]]></description>
<link>https://www.mydealz.de/deals/b-2</link><pubDate>Sun, 13 Dec 2026 09:00:00 +0100</pubDate><guid>https://www.mydealz.de/deals/b-2</guid></item>
<item><pepper:merchant name="Alternate" price="57,78€"/><title><![CDATA[Netzteil 850W]]></title><description><![CDATA[x]]></description>
<link>https://www.mydealz.de/deals/c-3</link><pubDate>Sun, 13 Dec 2026 09:00:00 +0100</pubDate><guid>https://www.mydealz.de/deals/c-3</guid></item>
</channel></rss>"#;

    const BLOG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0" xmlns:content="http://purl.org/rss/1.0/modules/content/"><channel><title>Blog</title><link>https://example.org</link><description>d</description>
<item><title>Beispiel Monitor 27 Zoll für 199,99€ (statt 279€)</title><link>https://example.org/monitor/</link>
<pubDate>Sun, 13 Dec 2026 10:00:00 +0000</pubDate><guid isPermaLink="false">https://example.org/?p=1</guid>
<description><![CDATA[<p>Bei Amazon gibt es den Monitor gerade günstiger.</p>]]></description></item>
<item><title>Schokolade für 2,29€</title><link>https://example.org/schoko/</link>
<pubDate>Sun, 13 Dec 2026 10:00:00 +0000</pubDate><guid isPermaLink="false">https://example.org/?p=2</guid>
<description><![CDATA[<p>Bei Netto im Angebot.</p>]]></description></item>
</channel></rss>"#;

    fn now() -> i64 {
        chrono::DateTime::parse_from_rfc3339("2026-12-13T12:00:00+01:00")
            .unwrap()
            .timestamp()
    }

    #[test]
    fn parses_mydealz_with_keepa_values() {
        let entries = parse(MYDEALZ.as_bytes()).unwrap();
        assert_eq!(entries.len(), 3);
        let e = &entries[0];
        assert_eq!(e.merchant.as_deref(), Some("Amazon"));
        assert_eq!(
            e.link.as_deref(),
            Some("https://www.mydealz.de/deals/beispiel-ssd-2894025")
        );
        assert_eq!(
            e.image.as_deref(),
            Some("https://static.mydealz.de/threads/x/1.jpg")
        );
        assert!(matches_categories(e, &["elektronik".into()]));
        assert!(!matches_categories(e, &["Gaming".into()]));
        assert!(matches_categories(e, &[]));

        let mut cfg = Config {
            min_discount_pct: 15,
            ..Default::default()
        };
        let d = to_deal(e, "mydealz · SSD", &cfg, now()).unwrap();
        assert_eq!(d.price, Some(26_569));
        assert_eq!(d.reference, Some(33_066)); // "Amazon" vor "Neu"
        assert_eq!(d.avg180, Some(33_701));
        assert_eq!(d.all_time_min, Some(26_569));
        assert!(d.is_all_time_low);
        assert_eq!(d.asin, "B0H1WM9WYK");
        assert!((d.discount_pct.unwrap() - 19.65).abs() < 0.1);

        cfg.min_discount_pct = 25;
        assert_eq!(
            to_deal(e, "x", &cfg, now()).unwrap_err(),
            Reject::TooSmallDiscount
        );
    }

    const REDDIT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:media="http://search.yahoo.com/mrss/">
<category term="dropperdeals" label="r/dropperdeals"/><updated>2026-12-13T10:00:00+00:00</updated><id>/r/dropperdeals/new/.rss</id>
<link rel="self" href="https://www.reddit.com/r/dropperdeals/new/.rss" type="application/atom+xml" /><title>newest submissions : dropperdeals</title>
<entry><author><name>/u/thedealsguybot</name><uri>https://www.reddit.com/user/thedealsguybot</uri></author>
<category term="dropperdeals" label="r/dropperdeals"/>
<content type="html">&lt;table&gt;&lt;tr&gt;&lt;td&gt; submitted by &lt;a href=&quot;https://www.reddit.com/user/thedealsguybot&quot;&gt; /u/thedealsguybot &lt;/a&gt; &lt;br/&gt; &lt;span&gt;&lt;a href=&quot;https://www.amazon.com/dp/B0CXAMPLE1?tag=x&quot;&gt;[link]&lt;/a&gt;&lt;/span&gt;&lt;/td&gt;&lt;/tr&gt;&lt;/table&gt;</content>
<id>t3_abc123</id><media:thumbnail url="https://b.thumbs.redditmedia.com/x.jpg" />
<link href="https://www.reddit.com/r/dropperdeals/comments/abc123/example/" />
<updated>2026-12-13T09:30:00+00:00</updated><published>2026-12-13T09:30:00+00:00</published>
<title>Example 2TB NVMe SSD - $99.99 (38% off)</title></entry>
<entry><author><name>/u/somebody</name></author>
<content type="html">&lt;a href=&quot;https://amzn.to/3abcDEF&quot;&gt;[link]&lt;/a&gt;</content>
<id>t3_def456</id><link href="https://www.reddit.com/r/dropperdeals/comments/def456/x/" />
<updated>2026-12-13T09:00:00+00:00</updated><published>2026-12-13T09:00:00+00:00</published>
<title>Some monitor $199</title></entry>
</feed>"#;

    #[test]
    fn parses_reddit_atom_with_foreign_amazon_links() {
        let entries = parse(REDDIT.as_bytes()).unwrap();
        assert_eq!(entries.len(), 2);
        let e = &entries[0];
        assert_eq!(e.authors, vec!["thedealsguybot"]);
        assert_eq!(e.guid, "t3_abc123");
        assert_eq!(
            e.image.as_deref(),
            Some("https://b.thumbs.redditmedia.com/x.jpg")
        );
        assert!(matches_authors(e, &["thedealsguybot".into()]));
        assert!(matches_authors(e, &["/u/TheDealsGuyBot".into()]));
        assert!(!matches_authors(&entries[1], &["thedealsguybot".into()]));

        let cfg = Config::default();
        let d = to_deal(e, "r/dropperdeals", &cfg, now()).unwrap();
        assert!(d.needs_de_check);
        assert_eq!(d.asin, "B0CXAMPLE1");
        assert_eq!(d.merchant.as_deref(), Some("Amazon.com"));
        assert_eq!(d.price, None, "Dollar-Preis wird nicht als Euro übernommen");
        assert_eq!(
            d.note.as_deref(),
            Some("Preis laut Quelle: $99.99 · Rabatt laut Quelle: 38 %")
        );

        let short = to_deal(&entries[1], "r/dropperdeals", &cfg, now()).unwrap();
        assert!(short.needs_de_check);
        assert!(short.asin.is_empty());
        assert_eq!(
            short.pending_link.as_deref(),
            Some("https://amzn.to/3abcDEF")
        );
    }

    #[test]
    fn finds_reference_prices_in_posts() {
        let idealo = "• Günstigstes erfasstes idealo-Angebot inkl. Versand: 265,69\u{a0}€ bei Amazon.<br />\
            • Nächstes erfasstes Angebot eines anderen Händlers inkl. Versand: 339,99\u{a0}€ bei mediamarkt.de.";
        assert_eq!(
            find_reference("", idealo, Some(26_569)),
            Some((33_999, "nächster Händler (idealo)"))
        );
        assert_eq!(
            find_reference("", "UVP: 144,99 € PVG: 124,52 € Highlights", Some(9_999)),
            Some((12_452, "Preisvergleich laut Beitrag"))
        );
        assert_eq!(
            find_reference("", "Der PVG liegt derzeit bei 62,98€.", Some(4_999)),
            Some((6_298, "Preisvergleich laut Beitrag"))
        );
        assert_eq!(
            find_reference("", "Bei Idealo sind 112.05€ bei Galaxus.", Some(8_999)),
            Some((11_205, "Preisvergleich laut Beitrag"))
        );
        assert_eq!(
            find_reference("Monitor für 199,99€ (statt 279€)", "", Some(19_999)),
            Some((27_900, "Streichpreis laut Beitrag"))
        );
        // Vergleichspreis nicht höher als der Deal-Preis -> ignorieren.
        assert_eq!(find_reference("", "PVG: 50,00 €", Some(6_000)), None);
        assert_eq!(find_reference("", "kein Vergleich", Some(6_000)), None);
    }

    #[test]
    fn parses_keepa_alert_feeds() {
        // Angenommenes Format (kein echtes Beispiel verfügbar): Titel mit Preis,
        // Link auf Keepa- oder Amazon-Produktseite.
        let feed = r#"<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>Keepa</title><link>https://keepa.com</link><description>d</description>
<item><title>Samsung 990 PRO 2TB: 139,99 € (Amazon)</title><link>https://keepa.com/#!product/3-B0BHJJ9Y77</link>
<guid>keepa-1</guid><pubDate>Sun, 13 Dec 2026 10:00:00 +0000</pubDate><description>Preis gefallen auf EUR 139.99</description></item>
<item><title>Monitor price drop $199.99</title><link>https://www.amazon.com/dp/B0US000001</link>
<guid>keepa-2</guid><pubDate>Sun, 13 Dec 2026 10:00:00 +0000</pubDate><description>x</description></item>
<item><title>Ohne Link</title><guid>keepa-3</guid><pubDate>Sun, 13 Dec 2026 10:00:00 +0000</pubDate><description>x</description></item>
</channel></rss>"#;
        assert!(is_keepa_feed("https://rss.keepa.com/abc123"));
        let entries = parse(feed.as_bytes()).unwrap();
        let cfg = Config::default();
        let d = keepa_alert_to_deal(&entries[0], "Keepa-Alarme", &cfg, now()).unwrap();
        assert_eq!(d.asin, "B0BHJJ9Y77");
        assert_eq!(d.price, Some(13_999));
        assert!(d.target_reached);
        assert!(!d.needs_de_check);
        let us = keepa_alert_to_deal(&entries[1], "Keepa-Alarme", &cfg, now()).unwrap();
        assert!(us.needs_de_check);
        assert_eq!(us.price, None);
        assert_eq!(
            keepa_alert_to_deal(&entries[2], "Keepa-Alarme", &cfg, now()).unwrap_err(),
            Reject::NoAsin
        );
    }

    #[test]
    fn reddit_json_and_fallback_urls() {
        assert_eq!(
            reddit_candidates("https://www.reddit.com/r/dropperdeals/new/.rss"),
            vec![
                "https://www.reddit.com/r/dropperdeals/new/",
                "https://old.reddit.com/r/dropperdeals/new/",
                "https://www.reddit.com/r/dropperdeals/new.json?limit=50&raw_json=1",
                "https://www.reddit.com/r/dropperdeals/new/.rss",
                "https://old.reddit.com/r/dropperdeals/new/.rss",
            ]
        );
        let json = r#"{"kind":"Listing","data":{"children":[{"kind":"t3","data":{
            "name":"t3_abc123","title":"Example 2TB NVMe SSD - $99.99 (38% off)","author":"thedealsguybot",
            "url":"https://www.amazon.com/dp/B0CXAMPLE1","permalink":"/r/dropperdeals/comments/abc123/x/",
            "created_utc":1797150000.0,"thumbnail":"https://b.thumbs.redditmedia.com/x.jpg",
            "selftext_html":null,"subreddit":"dropperdeals","over_18":false}},
            {"kind":"t3","data":{"name":"t3_x","title":"t","author":"other","permalink":"/r/x/","created_utc":1.0,"thumbnail":"self"}}]}}"#;
        let entries = parse_reddit_json(json.as_bytes()).unwrap();
        assert_eq!(entries.len(), 2);
        let e = &entries[0];
        assert_eq!(e.authors, vec!["thedealsguybot"]);
        assert_eq!(
            e.link.as_deref(),
            Some("https://www.reddit.com/r/dropperdeals/comments/abc123/x/")
        );
        assert_eq!(find_amazon_link(&e.html).unwrap().asin, "B0CXAMPLE1");
        assert_eq!(entries[1].image, None);
        let d = to_deal(e, "r/dropperdeals", &Config::default(), 1797150000 + 3600).unwrap();
        assert!(d.needs_de_check);
    }

    #[test]
    fn parses_reddit_web_pages() {
        let new_ui = r#"<html><body><shreddit-feed>
            <shreddit-post id="t3_abc123" author="thedealsguybot" post-title="Example 2TB NVMe SSD - $99.99 (38% off)"
              permalink="/r/dropperdeals/comments/abc123/example/" content-href="https://www.amazon.com/dp/B0CXAMPLE1?tag=x"
              created-timestamp="2026-12-13T09:30:00.000000+0000" subreddit-prefixed-name="r/dropperdeals" post-type="link">
              <a slot="title">Example</a></shreddit-post>
            <shreddit-post id="t3_x" author="someone" post-title="Other" permalink="/r/dropperdeals/comments/x/o/"
              content-href="https://example.org" created-timestamp="2026-12-13T09:00:00.000000+0000"></shreddit-post>
            </shreddit-feed></body></html>"#;
        let e = parse_reddit_html(new_ui);
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].guid, "t3_abc123");
        assert_eq!(e[0].authors, vec!["thedealsguybot"]);
        assert_eq!(e[0].published, Some(1_797_154_200));
        assert_eq!(
            e[0].link.as_deref(),
            Some("https://www.reddit.com/r/dropperdeals/comments/abc123/example/")
        );
        assert_eq!(find_amazon_link(&e[0].html).unwrap().asin, "B0CXAMPLE1");
        let d = to_deal(
            &e[0],
            "r/dropperdeals",
            &Config::default(),
            1_797_154_200 + 600,
        )
        .unwrap();
        assert!(d.needs_de_check);
        assert_eq!(d.asin, "B0CXAMPLE1");

        let old_ui = r##"<html><body><div id="siteTable">
            <div class="thing link" data-fullname="t3_abc123" data-author="thedealsguybot" data-subreddit="dropperdeals"
              data-url="https://amzn.to/3abcDEF" data-permalink="/r/dropperdeals/comments/abc123/example/" data-timestamp="1797154200000">
              <a class="thumbnail" href="#"><img src="//b.thumbs.redditmedia.com/x.jpg"></a>
              <p class="title"><a class="title" href="https://amzn.to/3abcDEF">Example monitor $199</a></p></div>
            </div></body></html>"##;
        let e = parse_reddit_html(old_ui);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].title, "Example monitor $199");
        assert_eq!(e[0].published, Some(1_797_154_200));
        assert_eq!(
            e[0].image.as_deref(),
            Some("https://b.thumbs.redditmedia.com/x.jpg")
        );
        let d = to_deal(
            &e[0],
            "r/dropperdeals",
            &Config::default(),
            1_797_154_200 + 600,
        )
        .unwrap();
        assert_eq!(d.pending_link.as_deref(), Some("https://amzn.to/3abcDEF"));
        assert!(parse_reddit_html("<html>blocked</html>").is_empty());
        assert_eq!(
            page_summary(
                "<html><head><title> Over 18? </title></head><body><p>Are you\n 18?</p></body></html>"
            ),
            "Titel: „Over 18?“, Text: „Are you 18?“"
        );
        let challenge = r#"<form><input name="solution"></form><script>e.elements.namedItem("solution").value=n</script>"#;
        assert!(is_reddit_challenge(challenge));
        assert!(!is_reddit_challenge(new_ui));
    }

    #[test]
    fn finds_amazon_links_of_all_countries() {
        let l = find_amazon_link(
            r#"<a href="https://www.amazon.co.uk/Some-Item/dp/B0UK000001/ref=x">"#,
        )
        .unwrap();
        assert_eq!((l.tld.as_str(), l.asin.as_str()), ("co.uk", "B0UK000001"));
        let both = r#"https://www.amazon.com/dp/B0US000001 und https://www.amazon.de/gp/product/B0DE000001"#;
        assert_eq!(find_amazon_link(both).unwrap().asin, "B0DE000001");
        assert_eq!(find_amazon_link("keine Links"), None);
    }

    #[test]
    fn mydealz_redirect_helpers() {
        assert_eq!(
            mydealz_thread_id("https://www.mydealz.de/deals/asus-tuf-b850m-2893864").as_deref(),
            Some("2893864")
        );
        assert_eq!(mydealz_thread_id("https://example.org/a-123456"), None);
        let loc = "https://path.mydealz.de/pepper-de/redirect?url=https%3A%2F%2Fwww.amazon.de%2Fdp%2FB0F7X4NZRL%3Fsmid%3DA3JWKAKR8XB7XF&tag=x";
        assert_eq!(
            find_asin(&percent_decode(loc)).as_deref(),
            Some("B0F7X4NZRL")
        );
    }

    #[test]
    fn filters_non_amazon_and_old() {
        let entries = parse(MYDEALZ.as_bytes()).unwrap();
        let cfg = Config::default();
        assert_eq!(
            to_deal(&entries[1], "x", &cfg, now()).unwrap_err(),
            Reject::NotAmazon
        );
        assert_eq!(
            to_deal(&entries[2], "x", &cfg, now()).unwrap_err(),
            Reject::NotAmazon
        );
        assert_eq!(
            to_deal(&entries[0], "x", &cfg, now() + 72 * 3600).unwrap_err(),
            Reject::TooOld
        );
        let mut all = cfg.clone();
        all.feeds_only_amazon = false;
        assert!(to_deal(&entries[2], "x", &all, now()).is_ok());
    }

    #[test]
    fn parses_blog_feed_without_merchant() {
        let entries = parse(BLOG.as_bytes()).unwrap();
        let cfg = Config::default();
        let d = to_deal(&entries[0], "Blog", &cfg, now()).unwrap();
        assert_eq!(d.price, Some(19_999));
        assert_eq!(d.reference, Some(27_900));
        assert_eq!(d.reference_label, "Streichpreis laut Beitrag");
        assert_eq!(d.merchant.as_deref(), Some("Amazon"));
        assert_eq!(
            to_deal(&entries[1], "Blog", &cfg, now()).unwrap_err(),
            Reject::NotAmazon
        );
    }
}

/// Abruf der echten Standard-Feeds (Netzwerk nötig): `cargo test live_feeds -- --ignored --nocapture`
#[cfg(test)]
mod live {
    use super::*;

    #[test]
    #[ignore]
    fn live_feeds() {
        let client = FeedClient::default();
        let cfg = Config {
            feed_max_age_hours: 48,
            ..Default::default()
        };
        let now = chrono::Utc::now().timestamp();
        for feed in cfg.feeds.iter() {
            match client.fetch(&feed.url) {
                Ok(entries) => {
                    let mut stats: std::collections::HashMap<String, usize> = Default::default();
                    let mut accepted: Vec<FoundDeal> = Vec::new();
                    for e in &entries {
                        if !matches_authors(e, &feed.authors) {
                            *stats.entry("anderer Autor".into()).or_default() += 1;
                            continue;
                        }
                        if !matches_categories(e, &feed.categories) {
                            *stats.entry("andere Kategorie".into()).or_default() += 1;
                            continue;
                        }
                        match to_deal(e, &feed.name, &cfg, now) {
                            Ok(d) => accepted.push(d),
                            Err(r) => *stats.entry(r.label().into()).or_default() += 1,
                        }
                    }
                    println!(
                        "{}: {} Einträge, {} Deals, verworfen {:?}",
                        feed.name,
                        entries.len(),
                        accepted.len(),
                        stats
                    );
                    for d in accepted.iter_mut().take(4) {
                        if d.asin.is_empty()
                            && let Some(url) = &d.url
                        {
                            d.asin = client.resolve_mydealz_asin(url).unwrap_or_default();
                        }
                        println!(
                            "   {:>10} | ref {:>10} {:<38} | -{:>4.1}% | asin {:<10} | {}",
                            d.price.map(crate::deals::eur).unwrap_or_default(),
                            d.reference.map(crate::deals::eur).unwrap_or_default(),
                            d.reference_label,
                            d.discount_pct.unwrap_or(0.0),
                            d.asin,
                            d.title.chars().take(60).collect::<String>()
                        );
                    }
                }
                Err(e) => println!("{}: FEHLER {e}", feed.name),
            }
        }
    }
}
