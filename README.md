# Deal-App

Windows-Desktop-App in Rust, die **deutlich reduzierte PC-/Elektronik-Artikel bei Amazon.de** findet und per Windows-Benachrichtigung meldet. Inspiriert von r/dropperdeals.

## Datenquellen

| Quelle | Kosten | Standard | Was sie liefert |
|---|---|---|---|
| r/dropperdeals (Bot `thedealsguybot`) | kostenlos | aus | Preisstürze, die der Bot auf reddit postet. Die Links zeigen meist auf ausländische Amazon-Shops, deshalb sucht die App den Artikel per ASIN auf **amazon.de** und meldet ihn **nur mit dem deutschen Preis** (bzw. gar nicht, wenn er dort nicht erhältlich ist) |
| **mydealz-Feeds** | kostenlos | an | Community-Deals aus den Gruppen Hardware, Grafikkarten, Prozessoren, Mainboards, RAM, SSD, Festplatten, Netzteile, PC-Zubehör, Computer. Viele Beiträge enthalten Keepa-Werte (Ø 90/180 Tage, Tiefstpreis), daraus berechnet die App den Rabatt |
| **preisjaeger.at** | kostenlos | an | Österreichische Schwesterseite von mydealz mit vielen amazon.de-Deals (alle neuen Elektronik-/Gaming-Deals und PC-Gruppen). Derselbe Deal aus beiden Portalen wird nur einmal gemeldet. Die ASIN ist dort nicht ermittelbar (Cloudflare-Schutz), daher keine Amazon-Nachprüfung |
| **Keepa-Preisalarme** | kostenlos | aus | Preisalarme eines kostenlosen Keepa-Accounts als RSS-Feed (Einstellungen → „Keepa-Preisalarme“). Format ohne echtes Beispiel umgesetzt; unbekannte Einträge landen zur Diagnose unter `debug/keepa_feed_item.html` |
| **Preisalarm-Mails (IMAP)** | kostenlos | aus | Liest ungelesene Alarm-Mails von Keepa, idealo, Geizhals, camelcamelcamel und dem PCGH Preis-Radar aus einem Postfach und meldet sie als „Wunschpreis erreicht“. Andere Mails werden nicht angefasst. Am besten ein eigenes Postfach oder einen eigenen Ordner nutzen |
| **EU-Preisvergleich** | kostenlos | an | Prüft gefundene Deals und die Merkliste einmal täglich in amazon.fr, .it, .es, .nl und .com.be und meldet, wenn es dort deutlich günstiger ist (Standard ≥ 10 % und ≥ 15 €). Versandkosten beachten |
| **Amazon direkt** (experimentell) | kostenlos | an | Preise direkt von der Produktseite: für die **Merkliste** (eigener Preisverlauf, Wunschpreis) und zur **Nachprüfung** von Feed-Deals vor der Meldung |
| Weitere RSS-Feeds | kostenlos | aus | Beliebige RSS-Feeds lassen sich hinzufügen (DealDoktor ist vorkonfiguriert, liefert aber überwiegend Nicht-PC-Deals) |
| Keepa-API | ab ca. 49 €/Monat | aus | Kategorie-weite Preissturz-Erkennung mit vollständigem Preisverlauf |

Nicht nutzbar (getestet): camelcamelcamel (Cloudflare-Sperre für Programme), PC Games Hardware (der RSS-Feed enthält keine Deal-Artikel, die robots.txt untersagt automatisiertes Auslesen; der PCGH Preis-Radar lässt sich aber über die Preisalarm-Mails einbinden).

reddit sperrt automatisierte Abrufe ohne offiziellen API-Zugang (getestet 12/2026 an einem Heimanschluss: Webseite mit JavaScript-Prüfung, old.reddit leitet um, JSON 403, RSS 404). Der Feed ist deshalb standardmäßig aus; die Unterstützung bleibt für den Fall eines API-Zugangs bzw. anderer Atom/RSS-Quellen erhalten. Die reddit-Quelle wurde deshalb nur mit Beispieldaten getestet und muss sich am Heimanschluss bewähren. Ein Preissturz in einem ausländischen Amazon-Shop bedeutet nicht automatisch einen Preissturz auf amazon.de. Die App zeigt deshalb immer den deutschen Preis und, falls der Artikel auf der Merkliste steht, den Vergleich mit den eigenen Messungen.

### So arbeiten die Quellen zusammen

1. Alle 5 Minuten werden die mydealz-Feeds gelesen. Übrig bleiben Beiträge, die bei **Amazon.de** angeboten werden, zu den Stichwörtern und Preisgrenzen passen und nicht älter als 24 h sind.
2. Die ASIN ermittelt die App über den Weiterleitungslink des Beitrags. Gelesen wird dabei nur das Ziel der Weiterleitung, Amazon wird nicht aufgerufen.
3. Mit ASIN wird der Preis **direkt auf amazon.de nachgeprüft**. Ist er gestiegen oder der Artikel nicht verfügbar, gibt es keine Meldung.
4. Merklisten-Artikel werden etwa stündlich auf amazon.de abgerufen. Die App baut daraus einen eigenen Preisverlauf auf und meldet sich bei erreichtem Wunschpreis oder X % unter dem eigenen Durchschnitt.
5. Ein Artikel wird innerhalb von 24 h quellenübergreifend nur einmal gemeldet, außer er wird nochmals günstiger.

### Vergleichspreis („statt …“)

Neben jedem Rabatt steht der Preis, mit dem verglichen wird, und darunter seine Herkunft. Rangfolge, die aussagekräftigste Quelle gewinnt:

1. Keepa-Durchschnitt 90 Tage (aus mydealz-Beiträgen)
2. Durchschnitt der eigenen Messungen (Merkliste)
3. Preisvergleich laut Beitrag: idealo „nächster Händler“, „PVG“, „Vergleichspreis“, Geizhals/idealo-Angaben
4. Amazon-Seite: niedrigster Preis der letzten 30 Tage, UVP oder Streichpreis
5. UVP/„statt“ laut Beitrag

Geizhals und idealo bieten keine frei nutzbare Schnittstelle. idealo blockiert automatische Abrufe, Geizhals vergibt Datenzugang nur über ein Partnerprogramm. Die App liest deshalb nur die Preisvergleichs-Angaben in den Beiträgen und bietet je Deal Buttons, um ihn bei Geizhals bzw. idealo im Browser zu öffnen.

### Hinweis zu Amazon

Laut Amazon-AGB sind automatisierte Abrufe nicht erlaubt. Bei zu vielen Abrufen zeigt Amazon eine Bot-Prüfung. Die App
- ruft höchstens einmal alle 30 s eine Seite ab (einstellbar),
- erkennt eine Bot-Prüfung und pausiert dann 30 Minuten bis 4 Stunden, ohne sie zu umgehen,
- meldet Feed-Deals während einer Pause ungeprüft, damit nichts verloren geht.

Ob Amazon die Abrufe von einem normalen Heimanschluss dauerhaft zulässt, ist nicht getestet. Aus Rechenzentren (z. B. Cloud-Servern) wird sofort blockiert. Die Amazon-Quelle lässt sich in den Einstellungen ausschalten. Die Feeds funktionieren unabhängig davon.

## Bedienung

Die Oberfläche hat das Design Minimal Dark: links die Seitenleiste mit den Seiten, darunter Zähler und der Stand der Quellen, oben "Jetzt prüfen" und die Suche. Die App läuft allein und als Tab in der [App-Umgebung](https://github.com/derBarbar03/Rust-App-Umgebung). Dort auf der Startseite "Von GitHub hinzufügen" mit `derBarbar03/Deal-App` wählen: Die Umgebung lädt die App und holt bei jedem Start das neueste Release. Jeder Push auf den Standard-Branch legt ein Release `build-<Nummer>` mit `deal-app.exe` an.

- **Deals**: alle ungelesenen Deals. "Gelesen" an einem Deal oder "Alle angezeigten als gelesen" verschiebt sie nach **Gelesen**, dort lassen sie sich wieder als ungelesen markieren. Neue Deals seit dem Start haben eine blaue Kante
- **Kategorien:** Jeder Deal wird anhand des Titels einer Kategorie zugeordnet (PC-Bauteile mit Grafikkarten, CPUs, Mainboards, RAM, SSDs, HDDs, Netzteilen, Gehäusen und Kühlung; Komplett-PCs; Notebooks & Tablets; Monitore; Zubehör & Peripherie; Netzwerk & NAS; Sonstiges). Die Liste lässt sich nach Haupt- oder Unterkategorie filtern und nach „Neueste“, „Höchster Rabatt“, „Titel A–Z“ oder „Titel Z–A“ sortieren
- Deals von ausgeschlossenen Händlern/Plattformen (Standard: Google Play, App Store) werden nicht gemeldet und ausgeblendet. Rechtsklick auf den Händler einer Karte, "ausschließen" setzt ihn direkt auf die Liste. Rechtsklick auf den Titel kopiert Link oder Titel
- Jeder Deal zeigt Preis, Rabatt, Vergleichspreis, Quelle und Etiketten wie Tiefstpreis, Wunschpreis oder auf Amazon geprüft. Hauptaktion ist "Deal öffnen" bzw. "Bei Amazon öffnen", dazu Gelesen, Keepa-Verlauf, Geizhals, idealo und Auf Merkliste
- **Merkliste**: Amazon-Link oder ASIN einfügen, optional Wunschpreis. Zeigt aktuellen Preis, eigenen Ø, Tief-/Höchstwert und ein Verlaufsdiagramm. Sortierbar nach zuletzt hinzugefügt, Nähe zum Wunschpreis, Abstand unter dem eigenen Ø oder Titel
- **Einstellungen**: Deal-Kriterien, Feeds (an/aus, eigene hinzufügen), Preisalarm-Mails, Amazon-Abfrage, Keepa (optional), Benachrichtigungen, Verlauf löschen
- **Protokoll**: was bei jeder Abfrage gefunden bzw. warum etwas verworfen wurde. Neue Fehler zählt die Seitenleiste rot

Daten (Einstellungen + `deals.db`) liegen unter `%APPDATA%\DealApp\data`. Einmal am Tag löscht die App Deals, die älter als 180 Tage sind, und Preisverlauf der Merkliste, der älter als ein Jahr ist, damit die Datenbank nicht ohne Grenze wächst.

## Linux-Server (`deal-server`)

Dieselbe Deal-Suche ohne Oberfläche für den Dauerbetrieb, z. B. auf einem Heimserver oder Raspberry Pi. Deals ab einem Mindestrabatt (Standard **50 %**) kommen per **E-Mail**, ebenso Merklisten-Artikel mit erreichtem Wunschpreis.

Mails werden nur verschickt, wenn der Rabatt gegenüber einem belastbaren Vergleichspreis berechnet wurde: Keepa-Ø, eigene Messungen, Preisvergleich oder Amazon-Angabe. Reine „UVP/statt“-Angaben aus Beiträgen zählen nicht (`email.require_solid_reference`).

### Installation

1. Unter **Actions** → neuester Lauf von „Linux server build“ das Artefakt herunterladen: `deal-server-linux-x86_64` für normale PCs/Server, `deal-server-linux-aarch64` für Raspberry Pi 4/5 und andere ARM64-Server. Es enthält das Programm (statisch gelinkt, keine Abhängigkeiten), `install.sh`, `dealctl` und die systemd-Unit.
2. Auf dem Server entpacken und installieren:
   ```bash
   sudo sh install.sh ./deal-server
   ```
3. E-Mail eintragen (Abschnitt `"email"`):
   ```bash
   sudo -u deal-app nano /var/lib/deal-app/config.json
   ```
   ```json
   "email": {
     "enabled": true,
     "smtp_host": "smtp.gmail.com",
     "smtp_port": 587,
     "security": "starttls",
     "username": "dein.name@gmail.com",
     "password": "App-Passwort",
     "from": "Deal-App <dein.name@gmail.com>",
     "to": ["dein.name@gmail.com"],
     "min_discount_pct": 50,
     "require_solid_reference": true,
     "max_mails_per_run": 10
   }
   ```
   `security`: `starttls` (Port 587), `tls` (Port 465) oder `none` (nur lokaler Mailserver). Gmail und viele andere Anbieter verlangen ein App-Passwort statt des normalen Passworts. Statt in der Datei kann das Passwort auch als `DEAL_APP_SMTP_PASSWORD=…` in `/etc/deal-app/secrets.env` stehen. Die `config.json` ist nur für den Dienstbenutzer lesbar.
4. Testen und starten:
   ```bash
   dealctl test-mail
   ```
   ```bash
   sudo systemctl enable --now deal-server
   ```
   ```bash
   journalctl -u deal-server -f
   ```

### Bedienung per Kommandozeile

```bash
dealctl recent 20
```

```bash
dealctl watch add "https://www.amazon.de/dp/B0BHJJ9Y77" 149
```

```bash
dealctl watch list
```

Nach Änderungen an der `config.json` den Dienst neu starten (`sudo systemctl restart deal-server`). Update: neues Artefakt herunterladen und erneut `sudo sh install.sh ./deal-server` ausführen.

Preisalarm-Mails prüfen (markiert nichts als gelesen):

```bash
dealctl test-imap
```

Amazon-Abrufe (Merkliste, Nachprüfung) funktionieren am Heimanschluss. Von gemieteten Servern in Rechenzentren blockt Amazon erfahrungsgemäß. Die App pausiert dann und meldet Feed-Deals ungeprüft; ggf. `"amazon_enabled": false` setzen. Läuft der Server über eine IP im Ausland (VPN/VPS), zeigt Amazon einen ausländischen Lieferort bzw. eine fremde Währung; die App erkennt das, meldet es einmal im Log und verwirft dann keine Deals fälschlich als „nicht verfügbar“.

## Bauen

Voraussetzung: [Rust](https://rustup.rs) (stable), unter Windows mit den MSVC Build Tools.

```bash
cargo run --release
```

Die fertige Datei liegt unter `target\release\deal-app.exe`. Jeder Push baut außerdem über GitHub Actions eine Windows-Exe (Artefakt `deal-app-windows`) und die Linux-Server-Pakete.

Linux-Server selbst bauen:

```bash
cargo build --release --no-default-features --features server --bin deal-server
```

Tests (der Live-Test ruft die echten Feeds ab):

```bash
cargo test
```

```bash
cargo test live_feeds -- --ignored --nocapture
```

## Aufbau

| Datei | Inhalt |
|---|---|
| `src/lib.rs` | Gemeinsamer Kern für Desktop-App und Server |
| `src/main.rs` | Desktop-App: Start, Fenster (Feature `gui`) |
| `src/bin/deal-server.rs` | Linux-Server: Dauerbetrieb, Kommandozeile (Feature `server`) |
| `src/mailer.rs` | E-Mail-Versand per SMTP |
| `src/mailalerts.rs` | Preisalarm-Mails per IMAP einlesen |
| `deploy/` | systemd-Unit, Installationsskript, `dealctl` |
| `src/app.rs` | Oberfläche (egui, Minimal Dark): Deals, Gelesen, Merkliste, Einstellungen, Protokoll |
| `src/umgebung.rs` | SDK der App-Umgebung mit dem Design, unveränderte Kopie, nicht bearbeiten |
| `src/worker.rs` | Hintergrund-Thread mit eigenem Zeitplan je Quelle, Nachprüfung, Duplikat-Schutz, Benachrichtigung |
| `src/feeds.rs` | RSS-Feeds lesen, Händler/Preis/Keepa-Werte auswerten, ASIN über mydealz-Weiterleitung ermitteln |
| `src/amazon.rs` | amazon.de-Produktseite auslesen (Preis, Verfügbarkeit, Verkäufer), Bot-Prüfung erkennen |
| `src/keepa.rs` | Keepa-API-Client (optional) |
| `src/deals.rs` | Deal-Modell, Rabattberechnung, Preis-Parsing |
| `src/store.rs` | SQLite: gemeldete Deals, Merkliste, eigener Preisverlauf |
| `src/notifier.rs` | Windows-Toast-Benachrichtigungen |
| `src/config.rs` | Einstellungen (JSON) |
| `src/demo.rs` | Beispieldaten für den Keepa-Demo-Modus |

## Meldewege

- **Windows-Benachrichtigung**: Klick auf die Meldung öffnet das Angebot im Browser.
- **Telegram und Discord**: in den Einstellungen einen Telegram-Bot mit Chat-ID oder einen Discord-Webhook eintragen. "Testnachricht senden" prüft die Angaben, das Ergebnis steht im Protokoll. Höchstens zehn Meldungen je Runde, der Rest als Zusammenfassung. Gilt auch für den Server.
- **Merkliste füllen**: Unter Amazon direkt übernimmt die App auf Wunsch jeden Feed-Deal mit ASIN auf die Merkliste, bis 60 Artikel. So meldet sie weitere Preisstürze eines Artikels.

Im Hintergrund läuft die App am besten in der [App-Umgebung](https://github.com/derBarbar03/Rust-App-Umgebung): Mit Infobereich und Start mit Windows arbeitet sie unsichtbar weiter.

**Ruhezeit**: Unter Benachrichtigungen, etwa von 22 bis 7 Uhr. In dieser Zeit gibt es keine Windows-Meldungen, Telegram- oder Discord-Nachrichten, neue Deals landen nur in der Liste. Gilt auch für den Linux-Server.

**CSV**: "Preisverlauf als CSV" auf der Merkliste speichert alle eigenen Messungen unter Downloads, mit Semikolon und Dezimalkomma für Excel.
