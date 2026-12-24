//! Persistente Einstellungen (JSON unter %APPDATA%\DealApp\data\config.json).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Keepa-Preistypen (Keepa "CsvType"-Indizes), die für Deals relevant sind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PriceType {
    /// Verkauf und Versand durch Amazon.
    Amazon,
    /// Günstigstes Neu-Angebot (inkl. Marktplatz-Händler).
    New,
    /// Amazon Warehouse (gebraucht/B-Ware).
    Warehouse,
    /// Buy-Box-Preis inkl. Versand.
    BuyBox,
}

impl PriceType {
    pub const ALL: [PriceType; 4] = [
        PriceType::Amazon,
        PriceType::New,
        PriceType::Warehouse,
        PriceType::BuyBox,
    ];

    /// Index im Keepa-Preis-Array (siehe Keepa `Product.CsvType`).
    pub fn keepa_index(self) -> usize {
        match self {
            PriceType::Amazon => 0,
            PriceType::New => 1,
            PriceType::Warehouse => 9,
            PriceType::BuyBox => 18,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PriceType::Amazon => "Amazon",
            PriceType::New => "Neu (Marktplatz)",
            PriceType::Warehouse => "Warehouse",
            PriceType::BuyBox => "Buy Box",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PriceType::Amazon => "Verkauf und Versand durch Amazon",
            PriceType::New => "Günstigstes Neu-Angebot, auch Drittanbieter",
            PriceType::Warehouse => "Amazon Warehouse (gebraucht / B-Ware)",
            PriceType::BuyBox => "Preis im Warenkorb-Feld inkl. Versand",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Category {
    pub id: u64,
    pub name: String,
    pub enabled: bool,
}

/// Sortierung der Deal-Liste.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SortOrder {
    #[default]
    Newest,
    HighestDiscount,
    TitleAz,
    TitleZa,
}

impl SortOrder {
    pub const ALL: [SortOrder; 4] = [
        SortOrder::Newest,
        SortOrder::HighestDiscount,
        SortOrder::TitleAz,
        SortOrder::TitleZa,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SortOrder::Newest => "Neueste zuerst",
            SortOrder::HighestDiscount => "Höchster Rabatt",
            SortOrder::TitleAz => "Titel A–Z",
            SortOrder::TitleZa => "Titel Z–A",
        }
    }
}

/// Ein RSS-Feed als Deal-Quelle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedSource {
    pub name: String,
    pub url: String,
    pub enabled: bool,
    /// Nur Beiträge dieser Feed-Kategorien (leer = alle), z. B. "Elektronik".
    #[serde(default)]
    pub categories: Vec<String>,
    /// Nur Beiträge dieser Autoren (leer = alle), z. B. ein Deal-Bot auf reddit.
    #[serde(default)]
    pub authors: Vec<String>,
}

/// Verschlüsselung der SMTP-Verbindung.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SmtpSecurity {
    /// STARTTLS, üblich auf Port 587.
    #[default]
    Starttls,
    /// Direktes TLS, üblich auf Port 465.
    Tls,
    /// Unverschlüsselt (nur für einen lokalen Mailserver).
    None,
}

/// E-Mail-Benachrichtigung (vom Serverprogramm `deal-server` genutzt).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EmailConfig {
    pub enabled: bool,
    pub smtp_host: String,
    pub smtp_port: u16,
    pub security: SmtpSecurity,
    pub username: String,
    /// Besser leer lassen und die Umgebungsvariable `DEAL_APP_SMTP_PASSWORD` setzen.
    pub password: String,
    pub from: String,
    pub to: Vec<String>,
    /// Nur Deals mit mindestens so viel Rabatt per Mail melden.
    pub min_discount_pct: u32,
    /// Rabatte nur gegenüber belastbaren Vergleichspreisen zählen (Keepa-Ø,
    /// eigene Messungen, Preisvergleich, Amazon) – nicht gegenüber UVP oder
    /// "statt"-Preisen aus Beiträgen.
    pub require_solid_reference: bool,
    /// Höchstzahl einzelner Mails pro Durchlauf; weitere werden zusammengefasst.
    pub max_mails_per_run: usize,
}

impl Default for EmailConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            smtp_host: "smtp.example.org".into(),
            smtp_port: 587,
            security: SmtpSecurity::Starttls,
            username: String::new(),
            password: String::new(),
            from: "Deal-App <deals@example.org>".into(),
            to: vec!["du@example.org".into()],
            min_discount_pct: 50,
            require_solid_reference: true,
            max_mails_per_run: 10,
        }
    }
}

impl EmailConfig {
    /// Passwort aus der Umgebungsvariable oder der Konfiguration.
    pub fn password(&self) -> String {
        std::env::var("DEAL_APP_SMTP_PASSWORD")
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| self.password.clone())
    }
}

/// Preisalarm-Mails per IMAP (Keepa, idealo, Geizhals, camelcamelcamel, PCGH).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MailAlertConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    /// `tls` (Port 993), `starttls` (Port 143) oder `none` (nur lokaler Server).
    pub security: SmtpSecurity,
    pub username: String,
    /// Besser leer lassen und die Umgebungsvariable `DEAL_APP_IMAP_PASSWORD` setzen.
    pub password: String,
    pub folder: String,
    /// Nur Mails dieser Absender (Teil der Adresse) werden gelesen.
    pub senders: Vec<String>,
    /// Verarbeitete Alarm-Mails als gelesen markieren.
    pub mark_seen: bool,
    pub interval_mins: u32,
    /// Ältere Mails ignorieren (Tage).
    pub max_age_days: u32,
}

impl Default for MailAlertConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            host: "imap.example.org".into(),
            port: 993,
            security: SmtpSecurity::Tls,
            username: String::new(),
            password: String::new(),
            folder: "INBOX".into(),
            senders: [
                "keepa.com",
                "idealo.de",
                "geizhals.de",
                "geizhals.at",
                "camelcamelcamel.com",
                "pcgameshardware.de",
            ]
            .map(String::from)
            .to_vec(),
            mark_seen: true,
            interval_mins: 10,
            max_age_days: 3,
        }
    }
}

impl MailAlertConfig {
    pub fn password(&self) -> String {
        std::env::var("DEAL_APP_IMAP_PASSWORD")
            .ok()
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| self.password.clone())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Format-Version der Datei (für Migrationen alter Einstellungen).
    /// Fehlt das Feld (Version 1), ist der Wert 0 statt des aktuellen Standards.
    #[serde(default)]
    pub config_version: u32,

    // --- Allgemeine Deal-Kriterien --------------------------------------
    /// Mindest-Rabatt gegenüber dem Durchschnittspreis in Prozent.
    pub min_discount_pct: u32,
    /// Preisgrenzen in Euro.
    pub min_price_eur: f64,
    pub max_price_eur: f64,
    /// Mindestens eines dieser Wörter muss im Titel vorkommen (leer = alle).
    pub include_keywords: String,
    /// Keines dieser Wörter darf im Titel vorkommen.
    pub exclude_keywords: String,
    /// Deals dieser Händler/Plattformen ausblenden (kommagetrennt).
    pub excluded_merchants: String,
    /// Windows-Benachrichtigungen anzeigen.
    pub notifications: bool,
    /// Gleichen Artikel erst wieder melden, wenn er um so viele Prozent
    /// günstiger ist als bei der letzten Meldung (innerhalb von 24 h).
    pub renotify_drop_pct: u32,
    /// Optionaler Amazon-Partner-Tag für Links (z. B. "meintag-21").
    pub partner_tag: String,
    /// Neue Deals zusätzlich an einen Telegram-Bot schicken
    pub telegram_enabled: bool,
    pub telegram_token: String,
    pub telegram_chat: String,
    /// Neue Deals zusätzlich an einen Discord-Webhook schicken
    pub discord_enabled: bool,
    pub discord_webhook: String,
    /// Feed-Deals mit ASIN automatisch auf die Merkliste setzen, um weitere Preisstürze zu sehen
    pub feed_auf_merkliste: bool,
    /// Einen Deal als gelesen markieren, sobald er im Browser geöffnet wird
    pub gelesen_beim_oeffnen: bool,
    /// Ruhezeit: keine Windows-Meldungen, Telegram- oder Discord-Nachrichten, Deals landen nur in der Liste
    pub ruhe_an: bool,
    /// Beginn der Ruhezeit, volle Stunde 0 bis 23
    pub ruhe_von: u32,
    /// Ende der Ruhezeit, volle Stunde 0 bis 23
    pub ruhe_bis: u32,

    // --- Quelle: RSS-Feeds (kostenlos) ----------------------------------
    pub feeds_enabled: bool,
    pub feeds: Vec<FeedSource>,
    /// Abfrageintervall der Feeds in Sekunden.
    pub feed_interval_secs: u64,
    /// Nur Deals, die bei Amazon(.de) angeboten werden.
    pub feeds_only_amazon: bool,
    /// Beiträge, die älter sind, werden ignoriert (Stunden).
    pub feed_max_age_hours: u32,

    /// Persönlicher Keepa-Preisalarm-Feed (kostenloser Keepa-Account,
    /// Einstellungen → Benachrichtigungen → RSS). Leer = aus.
    pub keepa_alert_feed: String,

    // --- Quelle: Amazon-Merkliste (kostenlos, experimentell) ------------
    pub amazon_enabled: bool,
    /// Jeder Artikel der Merkliste wird so oft geprüft (Minuten).
    pub watch_interval_mins: u32,
    /// Mindestabstand zwischen zwei Abrufen bei Amazon (Sekunden).
    pub amazon_min_gap_secs: u32,
    /// So viele eigene Messungen sind nötig, bevor der Durchschnitt zählt.
    pub watch_min_samples: u32,
    /// Feed-Deals mit ASIN vor der Meldung auf amazon.de nachprüfen.
    pub verify_feed_deals: bool,
    /// Gefundene Deals und Merkliste in anderen EU-Amazon-Shops vergleichen.
    pub eu_compare: bool,
    /// Shops als Domain-Endung, z. B. "fr", "it", "es", "nl", "com.be".
    pub eu_markets: Vec<String>,
    /// Melden, wenn ein anderer Shop um so viel Prozent günstiger ist …
    pub eu_min_savings_pct: u32,
    /// … und mindestens so viele Euro spart (Versandkosten!).
    pub eu_min_savings_eur: f64,

    // --- Quelle: Keepa (kostenpflichtig, optional) ----------------------
    pub keepa_enabled: bool,
    /// Keepa API-Key (https://keepa.com/#!api).
    pub keepa_api_key: String,
    /// Demo-Modus: erzeugt Beispiel-Deals ohne API-Zugriff.
    pub demo_mode: bool,
    /// Abfrageintervall in Sekunden.
    pub poll_interval_secs: u64,
    /// Überwachte Preistypen.
    pub price_types: Vec<PriceType>,
    /// Mindestbewertung in Sternen (0 = aus).
    pub min_rating_stars: f32,
    /// Nur melden, wenn aktueller Preis = niedrigster Preis der letzten 90 Tage.
    pub only_lowest_90: bool,
    /// Kategorien (Amazon-Browse-Node-IDs für amazon.de).
    pub categories: Vec<Category>,
    /// Kandidaten vor der Benachrichtigung live bei Keepa nachprüfen.
    pub live_verify: bool,

    // --- Quelle: Preisalarm-Mails (IMAP) --------------------------------
    pub mail_alerts: MailAlertConfig,

    // --- Serverbetrieb ---------------------------------------------------
    pub email: EmailConfig,

    // --- Anzeige ---------------------------------------------------------
    /// Sortierung der Deal-Liste (wird ohne "Speichern" übernommen).
    pub view_sort: SortOrder,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            min_discount_pct: 20,
            min_price_eur: 20.0,
            max_price_eur: 3000.0,
            include_keywords: String::new(),
            exclude_keywords: "hülle, case für, schutzfolie, kabel, adapter".into(),
            excluded_merchants: "Google Play, App Store".into(),
            notifications: true,
            renotify_drop_pct: 3,
            partner_tag: String::new(),
            telegram_enabled: false,
            telegram_token: String::new(),
            telegram_chat: String::new(),
            discord_enabled: false,
            discord_webhook: String::new(),
            feed_auf_merkliste: false,
            gelesen_beim_oeffnen: false,
            ruhe_an: false,
            ruhe_von: 22,
            ruhe_bis: 7,

            feeds_enabled: true,
            feeds: default_feeds(),
            feed_interval_secs: 300,
            feeds_only_amazon: true,
            feed_max_age_hours: 48,
            keepa_alert_feed: String::new(),

            amazon_enabled: true,
            watch_interval_mins: 60,
            amazon_min_gap_secs: 30,
            watch_min_samples: 6,
            verify_feed_deals: true,
            eu_compare: true,
            eu_markets: ["fr", "it", "es", "nl", "com.be"]
                .map(String::from)
                .to_vec(),
            eu_min_savings_pct: 10,
            eu_min_savings_eur: 15.0,

            keepa_enabled: false,
            keepa_api_key: String::new(),
            demo_mode: false,
            poll_interval_secs: 180,
            price_types: vec![PriceType::Amazon],
            min_rating_stars: 0.0,
            only_lowest_90: false,
            categories: default_categories(),
            live_verify: true,
            mail_alerts: MailAlertConfig::default(),
            email: EmailConfig::default(),
            view_sort: SortOrder::Newest,
        }
    }
}

/// Aktuelle Format-Version der Einstellungen.
pub const CONFIG_VERSION: u32 = 7;

/// mydealz-Gruppen-Feeds für PC/Elektronik sowie DealDoktor.
pub fn default_feeds() -> Vec<FeedSource> {
    let mydealz = |slug: &str, name: &str, enabled: bool| FeedSource {
        name: format!("mydealz · {name}"),
        url: format!("https://www.mydealz.de/rss/gruppe/{slug}"),
        enabled,
        categories: Vec::new(),
        authors: Vec::new(),
    };
    let preisjaeger = |slug: &str, name: &str| FeedSource {
        name: format!("preisjaeger · {name}"),
        url: format!("https://www.preisjaeger.at/rss/gruppe/{slug}"),
        enabled: true,
        categories: Vec::new(),
        authors: Vec::new(),
    };
    vec![
        // Alle neuen Deals (ca. 30 pro Stunde) – schnellste Quelle, auf
        // Elektronik/Gaming beschränkt.
        FeedSource {
            name: "mydealz · Alle neuen (Elektronik/Gaming)".into(),
            url: "https://www.mydealz.de/rss/new".into(),
            enabled: true,
            categories: vec!["Elektronik".into(), "Gaming".into()],
            authors: Vec::new(),
        },
        // Deal-Bot auf reddit; Artikel werden auf amazon.de nachgeprüft.
        // Aus: reddit sperrt Abrufe ohne offiziellen API-Zugang (Stand 12/2026).
        FeedSource {
            name: "r/dropperdeals (thedealsguybot)".into(),
            url: "https://www.reddit.com/r/dropperdeals/new/.rss".into(),
            enabled: false,
            categories: Vec::new(),
            authors: vec!["thedealsguybot".into()],
        },
        mydealz("hardware", "Hardware", true),
        mydealz("grafikkarten", "Grafikkarten", true),
        mydealz("prozessoren", "Prozessoren", true),
        mydealz("mainboards", "Mainboards", true),
        mydealz("arbeitsspeicher", "Arbeitsspeicher", true),
        mydealz("ssd", "SSD", true),
        mydealz("festplatten", "Festplatten", true),
        mydealz("netzteile", "Netzteile", true),
        mydealz("pc-zubehoer", "PC-Zubehör", true),
        mydealz("computer", "Computer", true),
        mydealz("monitor", "Monitore", true),
        mydealz("laptop", "Laptops", true),
        mydealz("tastatur", "Tastaturen", true),
        mydealz("router", "Router", true),
        mydealz("nas", "NAS", true),
        mydealz("externe-festplatten", "Externe Festplatten", true),
        mydealz("speicherkarten", "Speicherkarten", false),
        mydealz("elektronik", "Elektronik", false),
        mydealz("gaming", "Gaming", false),
        // preisjaeger.at: österreichische Schwesterseite von mydealz, viele amazon.de-Deals.
        FeedSource {
            name: "preisjaeger · Alle neuen (Elektronik/Gaming)".into(),
            url: "https://www.preisjaeger.at/rss/new".into(),
            enabled: true,
            categories: vec!["Elektronik".into(), "Gaming".into()],
            authors: Vec::new(),
        },
        preisjaeger("grafikkarten", "Grafikkarten"),
        preisjaeger("prozessoren", "Prozessoren"),
        preisjaeger("mainboards", "Mainboards"),
        preisjaeger("arbeitsspeicher", "Arbeitsspeicher"),
        preisjaeger("ssd", "SSD"),
        preisjaeger("monitor", "Monitore"),
        preisjaeger("laptop", "Laptops"),
        preisjaeger("tastatur", "Tastaturen"),
        preisjaeger("pc-zubehoer", "PC-Zubehör"),
        preisjaeger("computer", "Computer"),
        // Allgemeiner Deal-Blog: liefert überwiegend Nicht-PC-Deals.
        FeedSource {
            name: "DealDoktor (alle Kategorien)".into(),
            url: "https://www.dealdoktor.de/feed/".into(),
            enabled: false,
            categories: Vec::new(),
            authors: Vec::new(),
        },
    ]
}

/// Hauptkategorien von amazon.de. Hauptkategorien schließen bei Keepa
/// alle Unterkategorien ein; Unterkategorien nur direkt gelistete Produkte.
pub fn default_categories() -> Vec<Category> {
    vec![
        Category {
            id: 340843031,
            name: "Computer & Zubehör".into(),
            enabled: true,
        },
        Category {
            id: 562066,
            name: "Elektronik & Foto".into(),
            enabled: true,
        },
    ]
}

impl Config {
    /// Datenordner (Datenbank, Diagnose-Dateien, Standard-Ort der Konfiguration).
    /// Überschreibbar mit der Umgebungsvariable `DEAL_APP_DATA`.
    pub fn dir() -> PathBuf {
        if let Some(d) = std::env::var_os("DEAL_APP_DATA").filter(|d| !d.is_empty()) {
            return PathBuf::from(d);
        }
        directories::ProjectDirs::from("", "", "DealApp")
            .map(|d| d.data_dir().to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    /// Pfad der Konfigurationsdatei; überschreibbar mit `DEAL_APP_CONFIG`.
    pub fn path() -> PathBuf {
        std::env::var_os("DEAL_APP_CONFIG")
            .filter(|p| !p.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| Self::dir().join("config.json"))
    }

    /// Wie [`Config::load`], meldet aber Lese- und Formatfehler (für den Serverbetrieb,
    /// damit ein Tippfehler nicht stillschweigend zu Standardwerten führt).
    pub fn load_strict() -> Result<Self, String> {
        let path = Self::path();
        let text = std::fs::read_to_string(&path)
            .map_err(|e| format!("{} nicht lesbar: {e}", path.display()))?;
        let mut cfg: Config = serde_json::from_str(&text)
            .map_err(|e| format!("{}: ungültiges JSON – {e}", path.display()))?;
        if cfg.migrate() {
            let _ = cfg.save();
        }
        Ok(cfg)
    }

    pub fn load() -> Self {
        let Some(mut cfg) = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<Config>(&s).ok())
        else {
            return Self::default();
        };
        if cfg.migrate() {
            let _ = cfg.save();
        }
        cfg
    }

    /// Ältere Einstellungen auf das aktuelle Format bringen. `true` = geändert.
    fn migrate(&mut self) -> bool {
        if self.config_version >= CONFIG_VERSION {
            return false;
        }
        // Version 1 kannte nur Keepa; der Demo-Modus war dort standardmäßig an.
        if self.config_version < 2 {
            self.demo_mode = false;
            self.keepa_enabled = !self.keepa_api_key.trim().is_empty();
        }
        // Version 3: längeres Zeitfenster.
        if self.config_version < 3 && self.feed_max_age_hours <= 24 {
            self.feed_max_age_hours = 48;
        }
        // Version 5: reddit-Feed ausschalten (reddit sperrt Abrufe ohne API-Zugang).
        if self.config_version < 5 {
            for f in &mut self.feeds {
                if f.url.contains("reddit.com/r/dropperdeals") {
                    f.enabled = false;
                }
            }
        }
        // Jede neue Version: neu hinzugekommene Standard-Feeds ergänzen.
        for f in default_feeds() {
            if !self.feeds.iter().any(|x| x.url == f.url) {
                self.feeds.push(f);
            }
        }
        self.config_version = CONFIG_VERSION;
        true
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&path, json)?;
        // Kann ein SMTP-Passwort enthalten: nur für den Besitzer lesbar.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(())
    }

    /// Alle aktiven Feeds inkl. des Keepa-Preisalarm-Feeds.
    pub fn active_feeds(&self) -> Vec<FeedSource> {
        let mut feeds: Vec<FeedSource> = self.feeds.iter().filter(|f| f.enabled).cloned().collect();
        let keepa = self.keepa_alert_feed.trim();
        if !keepa.is_empty() {
            feeds.push(FeedSource {
                name: "Keepa-Preisalarme".into(),
                url: keepa.into(),
                enabled: true,
                categories: Vec::new(),
                authors: Vec::new(),
            });
        }
        feeds
    }

    /// Keepa (echt oder Demo) ist aktiv.
    pub fn keepa_active(&self) -> bool {
        self.demo_mode || (self.keepa_enabled && !self.keepa_api_key.trim().is_empty())
    }

    pub fn enabled_category_ids(&self) -> Vec<u64> {
        self.categories
            .iter()
            .filter(|c| c.enabled)
            .map(|c| c.id)
            .collect()
    }

    pub fn include_words(&self) -> Vec<String> {
        split_words(&self.include_keywords)
    }

    pub fn exclude_words(&self) -> Vec<String> {
        split_words(&self.exclude_keywords)
    }

    pub fn product_url(&self, asin: &str) -> String {
        if self.partner_tag.trim().is_empty() {
            format!("https://www.amazon.de/dp/{asin}")
        } else {
            format!(
                "https://www.amazon.de/dp/{asin}?tag={}",
                self.partner_tag.trim()
            )
        }
    }

    /// Prüft Titel gegen die Stichwortlisten.
    pub fn title_matches(&self, title: &str) -> bool {
        let lower = title.to_lowercase();
        let include = self.include_words();
        if !include.is_empty() && !include.iter().any(|w| lower.contains(w.as_str())) {
            return false;
        }
        !self
            .exclude_words()
            .iter()
            .any(|w| lower.contains(w.as_str()))
    }

    /// Stammt der Deal von einem ausgeschlossenen Händler? Geprüft werden der
    /// Händlername und Kennzeichnungen im Titel wie "[Google Play Store Android]".
    pub fn merchant_excluded(&self, merchant: Option<&str>, title: &str) -> bool {
        let title = title.to_lowercase();
        let merchant = merchant.unwrap_or_default().to_lowercase();
        split_words(&self.excluded_merchants).iter().any(|w| {
            (!merchant.is_empty() && merchant.contains(w.as_str()))
                || title.contains(&format!("[{w}"))
                || title.contains(&format!("{w}]"))
        })
    }

    /// Liegt die Stunde (0 bis 23, Ortszeit) in der eingeschalteten Ruhezeit?
    pub fn ruhezeit(&self, stunde: u32) -> bool {
        self.ruhe_an && stunde_in(stunde, self.ruhe_von, self.ruhe_bis)
    }

    /// Liegt der Preis (Cent) im eingestellten Bereich?
    pub fn price_in_range(&self, cents: i64) -> bool {
        let eur = cents as f64 / 100.0;
        eur >= self.min_price_eur && (self.max_price_eur <= 0.0 || eur <= self.max_price_eur)
    }
}

/// Stunde im Bereich von `von` (einschließlich) bis `bis` (ausschließlich), auch über Mitternacht
fn stunde_in(stunde: u32, von: u32, bis: u32) -> bool {
    match von.cmp(&bis) {
        std::cmp::Ordering::Equal => false,
        std::cmp::Ordering::Less => (von..bis).contains(&stunde),
        std::cmp::Ordering::Greater => stunde >= von || stunde < bis,
    }
}

fn split_words(s: &str) -> Vec<String> {
    s.split(',')
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn ruhezeit_ueber_mitternacht() {
        let mut c = Config::default();
        assert!(!c.ruhezeit(23), "aus: nie Ruhe");
        c.ruhe_an = true;
        assert!(c.ruhezeit(22) && c.ruhezeit(23) && c.ruhezeit(0) && c.ruhezeit(6));
        assert!(!c.ruhezeit(7) && !c.ruhezeit(12) && !c.ruhezeit(21));
        c.ruhe_von = 13;
        c.ruhe_bis = 15;
        assert!(c.ruhezeit(13) && c.ruhezeit(14) && !c.ruhezeit(15) && !c.ruhezeit(12));
        c.ruhe_bis = 13;
        assert!(!c.ruhezeit(13), "gleiche Stunden: keine Ruhezeit");
    }

    use super::*;

    #[test]
    fn excludes_app_stores() {
        let cfg = Config::default();
        assert!(cfg.merchant_excluded(Some("Google Play"), "Spiel kostenlos"));
        assert!(cfg.merchant_excluded(Some("App Store"), "App"));
        assert!(cfg.merchant_excluded(None, "[Google Play Store Android] Lulla Baby"));
        assert!(cfg.merchant_excluded(None, "Watch Face [App Store]"));
        assert!(!cfg.merchant_excluded(Some("Amazon"), "Samsung SSD"));
        assert!(!cfg.merchant_excluded(None, "Monitor mit App-Steuerung"));
    }

    #[test]
    fn old_config_files_still_load() {
        // Konfiguration aus Version 0.1 (nur Keepa-Felder).
        let old = r#"{"keepa_api_key":"abc","demo_mode":true,"poll_interval_secs":120}"#;
        let mut cfg: Config = serde_json::from_str(old).unwrap();
        assert!(cfg.migrate());
        assert_eq!(cfg.keepa_api_key, "abc");
        assert!(!cfg.demo_mode, "Demo-Modus aus Version 1 wird abgeschaltet");
        assert!(cfg.keepa_enabled, "vorhandener Key aktiviert Keepa");
        assert!(cfg.feeds_enabled);
        assert!(!cfg.feeds.is_empty());
        assert!(!cfg.migrate(), "zweite Migration ändert nichts");

        // Version 2 mit alter Feed-Liste bekommt die neuen Feeds dazu.
        let v2 = r#"{"config_version":2,"feed_max_age_hours":24,"feeds":[
            {"name":"eigener","url":"https://example.org/feed","enabled":true}]}"#;
        let mut cfg: Config = serde_json::from_str(v2).unwrap();
        assert!(cfg.migrate());
        assert_eq!(cfg.feed_max_age_hours, 48);
        assert_eq!(cfg.feeds[0].name, "eigener");
        assert!(cfg.feeds.iter().any(|f| f.url.ends_with("/rss/new")));
        assert!(
            cfg.feeds
                .iter()
                .filter(|f| f.url.contains("reddit"))
                .all(|f| !f.enabled),
            "reddit-Feed ist nach der Migration aus"
        );

        let mut no_key: Config = serde_json::from_str(r#"{"demo_mode":true}"#).unwrap();
        no_key.migrate();
        assert!(!no_key.demo_mode && !no_key.keepa_enabled);
    }
}
