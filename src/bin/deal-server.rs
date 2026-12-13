//! deal-server: Deal-App ohne Oberfläche für den Dauerbetrieb auf einem Linux-Server.
//! Fragt dieselben Quellen ab wie die Desktop-App und verschickt Deals ab einem
//! Mindestrabatt (Standard 50 %) per E-Mail.

use deal_app::amazon::extract_asin;
use deal_app::config::Config;
use deal_app::deals::{eur, parse_euro};
use deal_app::mailer::{self, Mailer};
use deal_app::store::Store;
use deal_app::worker::{self, Event, Level};
use std::process::ExitCode;

const HELP: &str = "\
deal-server – Deal-App ohne Oberfläche, Benachrichtigung per E-Mail

Aufruf:
  deal-server [run]                    Dauerbetrieb (Standard)
  deal-server init-config [--force]    Beispiel-Konfiguration anlegen
  deal-server test-mail                Test-Mail an die konfigurierten Empfänger senden
  deal-server test-imap                Preisalarm-Postfach prüfen (markiert nichts als gelesen)
  deal-server recent [ANZAHL]          Zuletzt gemeldete Deals anzeigen
  deal-server watch list               Merkliste anzeigen
  deal-server watch add LINK|ASIN [WUNSCHPREIS]
  deal-server watch remove ASIN

Umgebungsvariablen:
  DEAL_APP_DATA            Datenordner (Datenbank, Diagnose-Dateien)
  DEAL_APP_CONFIG          Pfad der Konfigurationsdatei (Standard: $DEAL_APP_DATA/config.json)
  DEAL_APP_SMTP_PASSWORD   SMTP-Passwort (statt in der Konfigurationsdatei)
  DEAL_APP_IMAP_PASSWORD   IMAP-Passwort für Preisalarm-Mails
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(String::as_str).unwrap_or("run");
    let res = match cmd {
        "run" => run(),
        "init-config" => init_config(args.iter().any(|a| a == "--force")),
        "test-mail" => test_mail(),
        "test-imap" => test_imap(),
        "recent" => recent(args.get(1).and_then(|n| n.parse().ok()).unwrap_or(20)),
        "watch" => watch(&args[1..]),
        "-h" | "--help" | "help" => {
            print!("{HELP}");
            Ok(())
        }
        "-V" | "--version" => {
            println!("deal-server {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        other => Err(format!("Unbekannter Befehl \"{other}\".\n\n{HELP}")),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Fehler: {e}");
            ExitCode::FAILURE
        }
    }
}

fn log(level: Level, msg: &str) {
    let tag = match level {
        Level::Info => "INFO ",
        Level::Warn => "WARN ",
        Level::Error => "ERROR",
    };
    println!(
        "{} {tag} {msg}",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
}

fn load_config() -> Result<Config, String> {
    Config::load_strict().map_err(|e| {
        format!(
            "{e}\nMit \"deal-server init-config\" lässt sich eine Beispiel-Konfiguration anlegen."
        )
    })
}

fn open_store() -> Result<Store, String> {
    let path = Config::dir().join("deals.db");
    Store::open(&path).map_err(|e| format!("Datenbank {} nicht nutzbar: {e}", path.display()))
}

fn run() -> Result<(), String> {
    let cfg = load_config()?;
    let mailer = if cfg.email.enabled {
        Some(Mailer::new(&cfg.email)?)
    } else {
        log(
            Level::Warn,
            "E-Mail ist ausgeschaltet (email.enabled = false) – Deals erscheinen nur im Log",
        );
        None
    };
    log(
        Level::Info,
        &format!(
            "deal-server {} gestartet · Konfiguration {} · Daten {} · Mail ab {} % an {}",
            env!("CARGO_PKG_VERSION"),
            Config::path().display(),
            Config::dir().display(),
            cfg.email.min_discount_pct,
            cfg.email.to.join(", ")
        ),
    );

    let handle = worker::spawn(cfg.clone(), Config::dir().join("deals.db"), None);
    // Läuft, bis der Worker endet (z. B. Datenbankfehler); systemd startet dann neu.
    for ev in handle.rx.iter() {
        match ev {
            Event::Log(level, msg) => log(level, &msg),
            Event::NewDeals(new) => {
                for s in &new {
                    let d = &s.deal;
                    log(
                        Level::Info,
                        &format!(
                            "Deal: {} | {} | {}{}",
                            d.title,
                            d.price.map(eur).unwrap_or_else(|| "?".into()),
                            d.discount_pct
                                .map(|x| format!("-{x:.0} % gegenüber {}", d.reference_label))
                                .unwrap_or_else(|| "kein Vergleichspreis".into()),
                            if d.verified_live {
                                " | auf amazon.de geprüft"
                            } else {
                                ""
                            }
                        ),
                    );
                }
                let to_mail: Vec<_> = new
                    .iter()
                    .map(|s| &s.deal)
                    .filter(|d| mailer::qualifies(d, &cfg.email))
                    .collect();
                if let (Some(m), false) = (&mailer, to_mail.is_empty()) {
                    match m.send_deals(&to_mail, &cfg) {
                        Ok(n) => log(
                            Level::Info,
                            &format!("{n} Mail(s) für {} Deal(s) verschickt", to_mail.len()),
                        ),
                        Err(e) => log(Level::Error, &format!("Mailversand fehlgeschlagen: {e}")),
                    }
                }
            }
            _ => {}
        }
    }
    Err("Hintergrund-Worker beendet".into())
}

fn init_config(force: bool) -> Result<(), String> {
    let path = Config::path();
    if path.exists() && !force {
        return Err(format!(
            "{} existiert bereits (mit --force überschreiben)",
            path.display()
        ));
    }
    // Auf dem Server gibt es keine Desktop-Benachrichtigungen.
    let cfg = Config {
        notifications: false,
        ..Config::default()
    };
    cfg.save()
        .map_err(|e| format!("{} nicht schreibbar: {e}", path.display()))?;
    println!(
        "Beispiel-Konfiguration angelegt: {}\nJetzt den Abschnitt \"email\" anpassen (enabled, smtp_host, from, to …).",
        path.display()
    );
    Ok(())
}

fn test_mail() -> Result<(), String> {
    let cfg = load_config()?;
    let m = Mailer::new(&cfg.email)?;
    m.send_test()?;
    println!("Test-Mail an {} verschickt.", cfg.email.to.join(", "));
    Ok(())
}

fn test_imap() -> Result<(), String> {
    let cfg = load_config()?;
    let mut imap_cfg = cfg.mail_alerts.clone();
    imap_cfg.mark_seen = false;
    let mails = deal_app::mailalerts::fetch(&imap_cfg)?;
    println!(
        "Verbindung zu {} ok – {} ungelesene Alarm-Mail(s) der Absender {}",
        imap_cfg.host,
        mails.len(),
        imap_cfg.senders.join(", ")
    );
    for m in &mails {
        let d = deal_app::mailalerts::to_deal(m, &cfg);
        println!(
            "- {} | {} | {} | {}",
            d.source,
            d.title,
            d.price
                .map(eur)
                .unwrap_or_else(|| "kein Preis erkannt".into()),
            if d.asin.is_empty() {
                d.url.clone().unwrap_or_else(|| "kein Link erkannt".into())
            } else {
                format!("ASIN {}", d.asin)
            }
        );
    }
    Ok(())
}

fn recent(n: usize) -> Result<(), String> {
    let store = open_store()?;
    let deals = store.recent(n).map_err(|e| e.to_string())?;
    if deals.is_empty() {
        println!("Noch keine Deals gemeldet.");
    }
    for s in deals {
        let d = &s.deal;
        let when = chrono::DateTime::from_timestamp(s.found_at, 0)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%d.%m. %H:%M")
                    .to_string()
            })
            .unwrap_or_default();
        println!(
            "{when}  {:>12}  {:>6}  {}  [{} · {}]",
            d.price.map(eur).unwrap_or_default(),
            d.discount_pct
                .map(|x| format!("-{x:.0}%"))
                .unwrap_or_default(),
            d.title,
            s.category.path(),
            d.source
        );
    }
    Ok(())
}

fn watch(args: &[String]) -> Result<(), String> {
    let store = open_store()?;
    let now = chrono::Utc::now().timestamp();
    match args.first().map(String::as_str) {
        Some("add") => {
            let input = args.get(1).ok_or("Amazon-Link oder ASIN fehlt")?;
            let asin =
                extract_asin(input).ok_or_else(|| format!("Keine ASIN erkannt in \"{input}\""))?;
            let target = args.get(2).and_then(|t| parse_euro(t));
            let added = store
                .add_watch(&asin, target, None, now)
                .map_err(|e| e.to_string())?;
            if added {
                println!(
                    "{asin} zur Merkliste hinzugefügt{}",
                    target
                        .map(|t| format!(" (Wunschpreis {})", eur(t)))
                        .unwrap_or_default()
                );
            } else {
                if target.is_some() {
                    store.set_target(&asin, target).map_err(|e| e.to_string())?;
                }
                println!(
                    "{asin} ist schon auf der Merkliste{}",
                    if target.is_some() {
                        ", Wunschpreis aktualisiert"
                    } else {
                        ""
                    }
                );
            }
            Ok(())
        }
        Some("remove") => {
            let asin = args.get(1).ok_or("ASIN fehlt")?;
            store.remove_watch(asin).map_err(|e| e.to_string())?;
            println!("{asin} entfernt");
            Ok(())
        }
        Some("list") | None => {
            let items = store.watchlist(now).map_err(|e| e.to_string())?;
            if items.is_empty() {
                println!("Die Merkliste ist leer.");
            }
            for w in items {
                println!(
                    "{}  {:>12}  Ø {:>12}  Wunsch {:>12}  {} Messungen  {}{}",
                    w.asin,
                    w.last_price.map(eur).unwrap_or_else(|| "–".into()),
                    w.stats.avg.map(eur).unwrap_or_else(|| "–".into()),
                    w.target.map(eur).unwrap_or_else(|| "–".into()),
                    w.stats.samples,
                    w.title.unwrap_or_default(),
                    w.last_error.map(|e| format!("  ({e})")).unwrap_or_default()
                );
            }
            Ok(())
        }
        Some(other) => Err(format!(
            "Unbekannter watch-Befehl \"{other}\" (add, list, remove)"
        )),
    }
}
