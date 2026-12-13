//! Kostenlose Deal-Quelle: RSS-Feeds von Deal-Portalen (mydealz, DealDoktor, …).
//!
//! mydealz-Feeds enthalten pro Beitrag Händler und Preis (`<pepper:merchant>`),
//! viele Amazon-Beiträge außerdem Keepa-Werte im Text ("Amazon – Durchschnitt:
//! € 330.66 letzte 90 Tage"). Damit lässt sich der Rabatt gegenüber dem
//! 90-Tage-Durchschnitt auch ohne eigenes Keepa-Abo berechnen.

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
    /// Beschreibung + Inhalt als HTML.
    pub html: String,
}

pub struct FeedClient {
    agent: ureq::Agent,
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
        let no_redirect: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(15)))
            .user_agent(ua)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .build()
            .into();
        Self { agent, no_redirect }
    }
}

impl FeedClient {
    pub fn fetch(&self, url: &str) -> Result<Vec<FeedEntry>, String> {
        let mut resp = self
            .agent
            .get(url)
            .header("Accept", "application/rss+xml, application/xml, text/xml")
            .call()
            .map_err(|e| e.to_string())?;
        let bytes = resp
            .body_mut()
            .with_config()
            .limit(20 * 1024 * 1024)
            .read_to_vec()
            .map_err(|e| e.to_string())?;
        parse(&bytes)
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

pub fn parse(bytes: &[u8]) -> Result<Vec<FeedEntry>, String> {
    let channel =
        rss::Channel::read_from(bytes).map_err(|e| format!("Kein gültiger RSS-Feed: {e}"))?;
    Ok(channel.items().iter().map(entry_from_item).collect())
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
static RE_STATT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)statt\s*(\d[\d.]*(?:,\d{1,2})?)\s*(?:€|euro)").unwrap());
static RE_KEEPA_AVG90: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(Amazon|Neu)\s*[–-]\s*Durchschnitt:\s*€\s*([\d.,]+)\s*letzte 90 Tage").unwrap()
});
static RE_KEEPA_AVG180: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(Amazon|Neu)\s*[–-]\s*Durchschnitt:\s*€\s*([\d.,]+)\s*letzte 180 Tage").unwrap()
});
static RE_KEEPA_MIN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(Amazon|Neu)\s*[–-]\s*Tiefster:\s*€\s*([\d.,]+)").unwrap());
static RE_AMAZON_WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bamazon(\.de)?\b(\.[a-z]{2,3})?").unwrap());

fn first_image(html: &str) -> Option<String> {
    RE_IMG.captures(html).map(|c| c[1].to_string())
}

/// Erste in Text/HTML gefundene amazon.de-ASIN.
pub fn find_asin(html: &str) -> Option<String> {
    RE_ASIN.captures(html).map(|c| c[1].to_string())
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
    let amazon = is_amazon_de(entry);
    if cfg.feeds_only_amazon && !amazon {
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
    } else if let Some(statt) = RE_STATT
        .captures(&entry.title)
        .and_then(|c| parse_euro(&c[1]))
    {
        d.reference = Some(statt);
        d.reference_label = "Streichpreis laut Beitrag".into();
        d.recompute_discount();
    }
    Ok(d)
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
