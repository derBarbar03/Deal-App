//! Experimentelle kostenlose Quelle: Preis direkt von der amazon.de-Produktseite.
//!
//! Gedacht für eine überschaubare Merkliste, die langsam abgefragt wird.
//! Zeigt Amazon eine Bot-Abfrage (Captcha / "Weiter shoppen"), wird das
//! erkannt und die Abfrage pausiert – es wird nichts umgangen.

use crate::deals::parse_euro;
use regex::Regex;
use scraper::{Html, Selector};
use std::sync::LazyLock;
use std::time::Duration;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AmazonPage {
    pub title: Option<String>,
    /// Preis in Cent; `None` = derzeit kein Angebot.
    pub price: Option<i64>,
    pub available: bool,
    pub seller: Option<String>,
    pub image: Option<String>,
    /// Amazon meldet den Artikel ausdrücklich als nicht verfügbar.
    pub unavailable: bool,
    /// Kein Preis im Warenkorb-Feld, nur "Alle Angebote ansehen".
    pub no_buybox: bool,
    /// Text des Verfügbarkeitsfelds.
    pub availability: String,
    /// Von Amazon angezeigter Vergleichspreis (Streichpreis, UVP oder
    /// niedrigster Preis der letzten 30 Tage) mit Bezeichnung.
    pub list_price: Option<(i64, String)>,
    /// Seite als HTML, falls kein Preis gefunden wurde (zur Diagnose).
    pub debug_html: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum AmazonError {
    /// Amazon zeigt eine Bot-Abfrage statt der Produktseite.
    Blocked,
    NotFound,
    Http(u16),
    Network(String),
    /// Seite geladen, aber Aufbau unbekannt (kein Titel gefunden).
    Unparsable,
    /// Amazon ordnet den Abruf einem anderen Land zu (Lieferort außerhalb,
    /// fremde Währung) – Preis und Verfügbarkeit sind dann nicht aussagekräftig.
    WrongLocation,
}

impl std::fmt::Display for AmazonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AmazonError::Blocked => write!(f, "Amazon verlangt eine Bot-Prüfung"),
            AmazonError::NotFound => write!(f, "Artikel nicht gefunden"),
            AmazonError::Http(c) => write!(f, "Amazon HTTP {c}"),
            AmazonError::Network(e) => write!(f, "Netzwerkfehler: {e}"),
            AmazonError::Unparsable => write!(f, "Seite nicht auswertbar"),
            AmazonError::WrongLocation => write!(
                f,
                "Amazon ordnet den Abruf einem Lieferort außerhalb des Shop-Landes zu (z. B. über VPN/VPS) – Preis nicht prüfbar"
            ),
        }
    }
}

pub struct AmazonClient {
    agent: ureq::Agent,
}

impl Default for AmazonClient {
    fn default() -> Self {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                 (KHTML, like Gecko) Chrome/131.0 Safari/537.36",
            )
            .build()
            .into();
        Self { agent }
    }
}

impl AmazonClient {
    pub fn fetch(&self, asin: &str) -> Result<AmazonPage, AmazonError> {
        self.fetch_market("de", asin)
    }

    /// Produktseite eines Amazon-Shops abrufen; `market` ist die Domain-Endung
    /// ("de", "fr", "it", "es", "nl", "com.be").
    pub fn fetch_market(&self, market: &str, asin: &str) -> Result<AmazonPage, AmazonError> {
        let mut resp = self
            .agent
            .get(format!("https://www.amazon.{market}/dp/{asin}"))
            .header("Accept-Language", "de-DE,de;q=0.9")
            .header(
                "Accept",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .call()
            .map_err(|e| AmazonError::Network(e.to_string()))?;
        let code = resp.status().as_u16();
        let html = resp
            .body_mut()
            .with_config()
            .limit(20 * 1024 * 1024)
            .read_to_string()
            .map_err(|e| AmazonError::Network(e.to_string()))?;
        match code {
            200 => parse(&html),
            404 => Err(AmazonError::NotFound),
            503 | 429 => Err(AmazonError::Blocked),
            c => Err(AmazonError::Http(c)),
        }
    }
}

fn sel(s: &str) -> Selector {
    Selector::parse(s).expect("gültiger Selektor")
}

static TITLE: LazyLock<Selector> = LazyLock::new(|| sel("#productTitle"));
static PAY_LABEL: LazyLock<Selector> = LazyLock::new(|| {
    sel("#apex-pricetopay-accessibility-label, .apex-pricetopay-accessibility-label")
});
static OUT_OF_STOCK: LazyLock<Selector> = LazyLock::new(|| sel("#outOfStock"));
static DELIVER_TO: LazyLock<Selector> = LazyLock::new(|| {
    sel("#glow-ingress-line1, #glow-ingress-line2, #contextualIngressPtLabel_deliveryShortLine")
});
/// Preis-Container in der Reihenfolge ihrer Zuverlässigkeit.
static PRICE_BOXES: LazyLock<Vec<Selector>> = LazyLock::new(|| {
    [
        "#corePriceDisplay_desktop_feature_div .priceToPay",
        "#corePriceDisplay_desktop_feature_div .apexPriceToPay",
        "#corePrice_feature_div .a-price",
        "#corePrice_desktop .a-price",
        "#apex_desktop .priceToPay",
        "#apex_desktop .a-price",
        "#tp_price_block_total_price_ww .a-price",
        ".priceToPay",
    ]
    .iter()
    .map(|s| sel(s))
    .collect()
});
static PRICE_LEGACY: LazyLock<Vec<Selector>> = LazyLock::new(|| {
    [
        "#priceblock_dealprice",
        "#priceblock_ourprice",
        "#price_inside_buybox",
        "#newBuyBoxPrice",
    ]
    .iter()
    .map(|s| sel(s))
    .collect()
});
static OFFSCREEN: LazyLock<Selector> = LazyLock::new(|| sel(".a-offscreen"));
static WHOLE: LazyLock<Selector> = LazyLock::new(|| sel(".a-price-whole"));
static FRACTION: LazyLock<Selector> = LazyLock::new(|| sel(".a-price-fraction"));
static AVAILABILITY: LazyLock<Selector> = LazyLock::new(|| sel("#availability"));
static SELLERS: LazyLock<Vec<Selector>> = LazyLock::new(|| {
    [
        "#merchantInfoFeature_feature_div .offer-display-feature-text-message",
        "#sellerProfileTriggerId",
        "#merchant-info",
    ]
    .iter()
    .map(|s| sel(s))
    .collect()
});
static IMAGE: LazyLock<Selector> = LazyLock::new(|| sel("#landingImage"));
/// Durchgestrichene Vergleichspreise im Preisbereich.
static LIST_PRICES: LazyLock<Vec<Selector>> = LazyLock::new(|| {
    [
        "#corePriceDisplay_desktop_feature_div .basisPrice .a-offscreen",
        "#corePriceDisplay_desktop_feature_div .a-text-price .a-offscreen",
        "#corePrice_feature_div .a-text-price .a-offscreen",
        "#corePrice_desktop .a-text-price .a-offscreen",
        "#apex_desktop .a-text-price .a-offscreen",
        "#listPrice",
        "#priceblock_listprice",
    ]
    .iter()
    .map(|s| sel(s))
    .collect()
});
static PRICE_AREA: LazyLock<Selector> = LazyLock::new(|| {
    sel(
        "#corePriceDisplay_desktop_feature_div, #corePrice_feature_div, #corePrice_desktop, #apex_desktop",
    )
});
static SEE_ALL_OFFERS: LazyLock<Selector> = LazyLock::new(|| {
    sel("#buybox-see-all-buying-choices, #buybox-see-all-buying-choices-announce")
});
static RE_ASIN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:/dp/|/gp/product/|/gp/aw/d/|/product/|^)([A-Z0-9]{10})(?:[/?#]|$)").unwrap()
});

const BLOCK_MARKERS: &[&str] = &[
    "validateCaptcha",
    "Klicke auf die Schaltfläche unten, um mit dem Einkauf fortzufahren",
    "Geben Sie die angezeigten Zeichen",
    "Enter the characters you see below",
    "api-services-support@amazon.com",
];

/// Sichtbarer Text eines Elements (ohne Inhalte von `<script>`/`<style>`).
fn text_of(el: scraper::ElementRef) -> String {
    let mut parts = Vec::new();
    for node in el.descendants() {
        let Some(text) = node.value().as_text() else {
            continue;
        };
        let in_code = node.ancestors().any(|a| {
            a.value()
                .as_element()
                .is_some_and(|e| matches!(e.name(), "script" | "style" | "noscript"))
        });
        if !in_code {
            parts.push(&**text);
        }
    }
    parts
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse(html: &str) -> Result<AmazonPage, AmazonError> {
    let doc = Html::parse_document(html);
    let title = doc
        .select(&TITLE)
        .next()
        .map(text_of)
        .filter(|t| !t.is_empty());
    if title.is_none() {
        if BLOCK_MARKERS.iter().any(|m| html.contains(m)) {
            return Err(AmazonError::Blocked);
        }
        return Err(AmazonError::Unparsable);
    }

    // Bevorzugt: Barrierefreiheits-Text des Zahlpreises ("81,98 € mit 19 Prozent Einsparungen").
    let price = doc
        .select(&PAY_LABEL)
        .next()
        .and_then(|e| parse_euro(&text_of(e)))
        .or_else(|| {
            PRICE_BOXES
                .iter()
                .flat_map(|s| doc.select(s))
                .find_map(|boxed| {
                    let off = boxed
                        .select(&OFFSCREEN)
                        .next()
                        .map(text_of)
                        .and_then(|t| parse_euro(&t));
                    off.or_else(|| {
                        let whole = boxed.select(&WHOLE).next().map(text_of)?;
                        let frac = boxed
                            .select(&FRACTION)
                            .next()
                            .map(text_of)
                            .unwrap_or_default();
                        // "a-price-whole" enthält oft ein eigenes Element für das Komma.
                        let whole: String = whole.chars().filter(|c| c.is_ascii_digit()).collect();
                        let frac: String = frac.chars().filter(|c| c.is_ascii_digit()).collect();
                        parse_euro(&format!("{whole},{frac}"))
                    })
                })
        })
        .or_else(|| {
            PRICE_LEGACY
                .iter()
                .flat_map(|s| doc.select(s))
                .find_map(|e| parse_euro(&text_of(e)))
        })
        .filter(|p| *p > 0);

    let availability = doc
        .select(&AVAILABILITY)
        .next()
        .map(text_of)
        .unwrap_or_default();
    // Hinweise auf "nicht verfügbar" (de, en, fr, it, es, nl).
    const UNAVAILABLE: &[&str] = &[
        "nicht verfügbar",
        "nicht auf Lager",
        "Currently unavailable",
        "indisponible",
        "non disponibile",
        "no disponible",
        "niet beschikbaar",
        "niet verkrijgbaar",
    ];
    let lower = availability.to_lowercase();
    let unavailable = doc.select(&OUT_OF_STOCK).next().is_some()
        || UNAVAILABLE
            .iter()
            .any(|m| lower.contains(&m.to_lowercase()));
    let no_buybox = doc.select(&SEE_ALL_OFFERS).next().is_some();
    let list_price = price.and_then(|p| {
        let lp = LIST_PRICES
            .iter()
            .flat_map(|s| doc.select(s))
            .filter_map(|e| parse_euro(&text_of(e)))
            .find(|lp| *lp > p)?;
        let area = doc
            .select(&PRICE_AREA)
            .next()
            .map(text_of)
            .unwrap_or_default();
        let label = if area.contains("30 Tage") || area.contains("30 Tagen") {
            "niedrigster Preis 30 Tage (Amazon)"
        } else if area.contains("UVP") || area.contains("Preisempf") {
            "UVP laut Amazon"
        } else {
            "Streichpreis Amazon"
        };
        Some((lp, label.to_string()))
    });
    let seller = SELLERS
        .iter()
        .flat_map(|s| doc.select(s))
        .map(text_of)
        .find(|t| !t.is_empty());
    let image = doc.select(&IMAGE).next().and_then(|e| {
        e.value()
            .attr("data-old-hires")
            .filter(|s| !s.is_empty())
            .or_else(|| e.value().attr("src"))
            .map(str::to_string)
    });

    // Lieferort/Währung passen nicht zum Shop (Abruf über ausländische IP).
    const WRONG_LOCATION: &[&str] = &[
        "ausgewählten zustellungsort",
        "gewählten lieferort",
        "gewählten zustellungsort",
        "cannot be shipped to your selected delivery location",
        "ne peut pas être expédié à l'adresse de livraison",
        "non può essere spedito all'indirizzo",
        "no se puede enviar a la dirección",
        "kan niet worden verzonden naar het",
    ];
    if WRONG_LOCATION.iter().any(|m| lower.contains(m)) {
        return Err(AmazonError::WrongLocation);
    }
    // Lieferort im Seitenkopf: lokal "Ort PLZ", aus dem Ausland ein Ländername.
    const FOREIGN_DELIVERY: &[&str] = &[
        // Gekürzt, da Amazon lange Namen abschneidet ("Vereinigte Staate…").
        "vereinigte staate",
        "united state",
        "états-uni",
        "stati unit",
        "estados unid",
        "verenigde staat",
        "vereinigtes kön",
        "united kingd",
        "kanada",
        "canada",
        "singapur",
        "singapore",
        "schweiz",
        "switzerland",
        "japan",
    ];
    let deliver_to = doc
        .select(&DELIVER_TO)
        .map(text_of)
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if FOREIGN_DELIVERY.iter().any(|c| deliver_to.contains(c)) {
        return Err(AmazonError::WrongLocation);
    }
    if price.is_some() {
        let ctx = doc
            .select(&PAY_LABEL)
            .next()
            .map(text_of)
            .or_else(|| {
                PRICE_BOXES
                    .iter()
                    .flat_map(|s| doc.select(s))
                    .next()
                    .map(text_of)
            })
            .unwrap_or_default();
        const FOREIGN_CURRENCY: &[&str] = &[
            "USD", "US$", "$", "£", "GBP", "CHF", "PLN", "SEK", "zł", "kr",
        ];
        if !ctx.contains('€')
            && !ctx.contains("EUR")
            && FOREIGN_CURRENCY.iter().any(|c| ctx.contains(c))
        {
            return Err(AmazonError::WrongLocation);
        }
    }

    Ok(AmazonPage {
        title,
        price: if unavailable { None } else { price },
        available: !unavailable && price.is_some(),
        seller,
        image,
        unavailable,
        no_buybox: price.is_none() && no_buybox,
        availability,
        list_price,
        debug_html: (price.is_none() && !unavailable && !no_buybox).then(|| html.to_string()),
    })
}

/// ASIN aus einem Amazon-Link oder direkt eingegebener ASIN lesen.
pub fn extract_asin(input: &str) -> Option<String> {
    let s = input.trim();
    RE_ASIN.captures(s).map(|c| c[1].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = r#"<html><body>
        <span id="productTitle">  Beispiel NVMe SSD 2TB  </span>
        <div id="corePriceDisplay_desktop_feature_div"><div class="a-section">
          <span class="a-price priceToPay"><span class="a-offscreen">1.149,99 €</span>
          <span aria-hidden="true"><span class="a-price-whole">1.149,</span><span class="a-price-fraction">99</span></span></span>
          <span class="a-price a-text-price"><span class="a-offscreen">1.399,00 €</span></span>
        </div></div>
        <div id="availability"><span>Auf Lager</span></div>
        <div id="merchantInfoFeature_feature_div"><span class="offer-display-feature-text-message">Amazon</span></div>
        <img id="landingImage" src="https://m.media-amazon.com/images/I/small.jpg" data-old-hires="https://m.media-amazon.com/images/I/big.jpg">
    </body></html>"#;

    #[test]
    fn parses_product_page() {
        let p = parse(PAGE).unwrap();
        assert_eq!(p.title.as_deref(), Some("Beispiel NVMe SSD 2TB"));
        assert_eq!(p.price, Some(114_999));
        assert_eq!(
            p.list_price,
            Some((139_900, "Streichpreis Amazon".to_string()))
        );
        assert!(p.available);
        assert_eq!(p.seller.as_deref(), Some("Amazon"));
        assert_eq!(
            p.image.as_deref(),
            Some("https://m.media-amazon.com/images/I/big.jpg")
        );
    }

    #[test]
    fn labels_amazon_reference_prices() {
        let html = PAGE.replace(
            r#"<span class="a-price a-text-price">"#,
            r#"<span class="basisPrice">Niedrigster Preis in 30 Tagen: <span class="a-price a-text-price">"#,
        );
        assert_eq!(
            parse(&html).unwrap().list_price.map(|l| l.1).as_deref(),
            Some("niedrigster Preis 30 Tage (Amazon)")
        );
        let html = PAGE.replace(
            r#"<span class="a-price a-text-price">"#,
            r#"UVP: <span class="a-price a-text-price">"#,
        );
        assert_eq!(
            parse(&html).unwrap().list_price.map(|l| l.1).as_deref(),
            Some("UVP laut Amazon")
        );
    }

    #[test]
    fn reads_nested_price_and_detects_foreign_location() {
        // Aufbau wie auf echten Seiten (gekürzt): Komma als eigenes Element,
        // leeres a-offscreen, Barrierefreiheits-Text mit dem Zahlpreis.
        let page = r#"<html><body><span id="productTitle">Netzteil</span>
            <div id="corePriceDisplay_desktop_feature_div">
              <span id="apex-pricetopay-accessibility-label" class="aok-offscreen"> 81,98&nbsp;€ mit 19 Prozent Einsparungen </span>
              <span class="a-price priceToPay"><span class="a-offscreen"> </span><span aria-hidden="true">
              <span class="a-price-whole">81<span class="a-price-decimal">,</span></span><span class="a-price-fraction">98</span>
              <span class="a-price-symbol">€</span></span></span>
            </div>
            <div id="availability"><script>P.when("A").execute(function(){ var x = "nicht verfügbar"; });</script><span>Auf Lager</span></div>
            </body></html>"#;
        let p = parse(page).unwrap();
        assert_eq!(p.price, Some(8_198));
        assert_eq!(
            p.availability, "Auf Lager",
            "Skript-Inhalte werden ignoriert"
        );
        assert!(p.available);

        let usd = page
            .replace("81,98&nbsp;€", "81,98&nbsp;USD")
            .replace(">€<", ">USD<");
        assert_eq!(parse(&usd).unwrap_err(), AmazonError::WrongLocation);

        let elsewhere = page.replace(
            "<span>Auf Lager</span>",
            r#"<div id="outOfStock">Dieser Artikel kann nicht an den von dir gewählten Lieferort versendet werden.</div>"#,
        );
        assert_eq!(parse(&elsewhere).unwrap_err(), AmazonError::WrongLocation);

        let abroad = page.replace(
            "<body>",
            r#"<body><span id="glow-ingress-line1">Liefern nach Vereinigte Staate...</span>"#,
        );
        assert_eq!(parse(&abroad).unwrap_err(), AmazonError::WrongLocation);
        let home = page.replace(
            "<body>",
            r#"<body><span id="glow-ingress-line1">Liefern an Berlin 10115</span>"#,
        );
        assert!(parse(&home).is_ok());

        let oos = page.replace(
            "<span>Auf Lager</span>",
            r#"<div id="outOfStock">Derzeit nicht verfügbar.</div>"#,
        );
        assert!(parse(&oos).unwrap().unavailable);
    }

    #[test]
    fn falls_back_to_whole_and_fraction() {
        let html = PAGE.replace(r#"<span class="a-offscreen">1.149,99 €</span>"#, "");
        assert_eq!(parse(&html).unwrap().price, Some(114_999));
    }

    #[test]
    fn detects_unavailable_and_block() {
        let html = PAGE.replace("Auf Lager", "Derzeit nicht verfügbar.");
        let p = parse(&html).unwrap();
        assert_eq!(p.price, None);
        assert!(!p.available);
        assert!(p.unavailable);
        assert!(p.debug_html.is_none());

        // Kein Preis, keine Hinweise -> Seite für die Diagnose behalten.
        let html = PAGE
            .replace(r#"<span class="a-offscreen">1.149,99 €</span>"#, "")
            .replace(r#"<span class="a-price-whole">1.149,</span>"#, "");
        let p = parse(&html).unwrap();
        assert_eq!(p.price, None);
        assert!(!p.unavailable && !p.no_buybox);
        assert!(p.debug_html.is_some());

        // Nur Angebote anderer Händler.
        let html = PAGE
            .replace(r#"<span class="a-offscreen">1.149,99 €</span>"#, "")
            .replace(r#"<span class="a-price-whole">1.149,</span>"#, "")
            .replace(
                "</body>",
                r#"<a id="buybox-see-all-buying-choices">Alle Angebote ansehen</a></body>"#,
            );
        assert!(parse(&html).unwrap().no_buybox);

        let block = r#"<html><!-- To discuss automated access to Amazon data please contact api-services-support@amazon.com. -->
            <body>Klicke auf die Schaltfläche unten, um mit dem Einkauf fortzufahren</body></html>"#;
        assert_eq!(parse(block).unwrap_err(), AmazonError::Blocked);
        assert_eq!(parse("<html></html>").unwrap_err(), AmazonError::Unparsable);
    }

    #[test]
    fn extracts_asins() {
        assert_eq!(extract_asin("B0BHJJ9Y77").as_deref(), Some("B0BHJJ9Y77"));
        assert_eq!(
            extract_asin("https://www.amazon.de/Samsung-MZ-V9P2T0BW/dp/B0BHJJ9Y77/ref=sr_1_1?x=1")
                .as_deref(),
            Some("B0BHJJ9Y77")
        );
        assert_eq!(
            extract_asin("https://www.amazon.de/gp/product/B0BHJJ9Y77?psc=1").as_deref(),
            Some("B0BHJJ9Y77")
        );
        assert_eq!(extract_asin("hallo"), None);
    }
}

/// Gespeicherte Produktseiten auswerten (Entwicklung):
/// `AMAZON_PAGES_DIR=… cargo test parse_saved_pages -- --ignored --nocapture`
#[cfg(test)]
mod saved_pages {
    #[test]
    #[ignore]
    fn parse_saved_pages() {
        let dir = std::env::var("AMAZON_PAGES_DIR").expect("AMAZON_PAGES_DIR setzen");
        let mut files: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        files.sort();
        for p in files {
            let html = std::fs::read_to_string(&p).unwrap_or_default();
            match super::parse(&html) {
                Ok(page) => println!(
                    "{}: Preis {:?} | verfügbar {} | nicht verf. {} | Buy-Box fehlt {} | Vergleich {:?} | Verkäufer {:?} | Verfügbarkeit „{}“ | Titel {:?}",
                    p.file_name().unwrap().to_string_lossy(),
                    page.price,
                    page.available,
                    page.unavailable,
                    page.no_buybox,
                    page.list_price,
                    page.seller,
                    page.availability.chars().take(40).collect::<String>(),
                    page.title.map(|t| t.chars().take(50).collect::<String>())
                ),
                Err(e) => println!("{}: Fehler {e}", p.file_name().unwrap().to_string_lossy()),
            }
        }
    }
}
