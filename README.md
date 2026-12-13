# Deal-App

Windows-Desktop-App in Rust, die Amazon.de nach **deutlich reduzierten Elektronik-/PC-Artikeln** durchsucht und per Windows-Benachrichtigung meldet. Inspiriert von r/dropperdeals.

## Funktionen

- Regelmäßige Abfrage (Standard alle 3 Minuten) der Preisänderungen der letzten 24 h in *Computer & Zubehör* und *Elektronik & Foto*
- **Deal-Kriterium:** aktueller Preis mindestens X % (Standard 20 %) unter dem **90-Tage-Durchschnitt**, nicht unter dem Amazon-Streichpreis
- **Live-Nachprüfung:** Kandidaten werden vor der Meldung über Keepa frisch bei Amazon abgefragt (`update=0`). Erscheint der Preis nicht mehr, wird nichts gemeldet
- Markierungen: Allzeit-Tief, Tiefstpreis 90 Tage, Blitzangebot, Warehouse-Zustand
- Preistypen: Amazon (Verkauf durch Amazon), Neu (Marktplatz), Warehouse, Buy Box
- Filter: Preisbereich, Mindestbewertung, Kategorien (Browse-Node-IDs), Stichwörter (ein-/ausschließen)
- Duplikat-Schutz: ein Artikel wird innerhalb von 24 h nur erneut gemeldet, wenn er nochmals günstiger wird
- Verlauf in SQLite, Links zu Amazon und zum Keepa-Preisverlauf
- Demo-Modus ohne API-Key

## Datenquelle: Keepa

Amazon bietet keine offizielle Schnittstelle, die Preisverläufe liefert oder Preisstürze über ganze Kategorien findet:

| Option | Preis | Verlauf / "günstiger als normal" | Kategorie-weite Deal-Suche | Anmerkung |
|---|---|---|---|---|
| **Keepa API** (gewählt) | ab ca. 49 €/Monat | ✅ | ✅ (Deals-Endpunkt) | Live-Abruf bei Amazon per `update=0` möglich |
| Amazon Creators API (Nachfolger der PA-API 5) | kostenlos | ❌ müsste selbst aufgebaut werden | ❌ nur Suche bzw. ASIN-Abfrage | Erfordert ein Amazon-Partnerkonto, vermutlich wie bei der PA-API mit qualifizierten Verkäufen. Strenge Abfragelimits |
| Amazon-Seiten scrapen | – | ❌ | ❌ | Verstößt gegen die Amazon-AGB, Captchas, Sperren |

Der Code kapselt Keepa in `src/keepa.rs`. Eine weitere Quelle, etwa die Creators API für eine Merkliste, lässt sich später ergänzen.

### Token-Verbrauch (Schätzung, nicht verifiziert)

- Deals-Abfrage: ca. 5 Tokens pro Preistyp und Durchlauf
- Nachprüfung: ca. 1 Token pro Kandidat, live ggf. 1 weiterer

Mit dem kleinsten Keepa-Plan (20 Tokens/Minute = 1.200/Stunde) reicht das für 1-Minuten-Intervalle mit mehreren Preistypen. Den aktuellen Token-Stand zeigt die Kopfzeile der App.

## Einrichtung

1. Keepa-API-Abo abschließen und Key kopieren: https://keepa.com/#!api
2. App starten → **Einstellungen** → API-Key eintragen → *Demo-Modus* ausschalten → **Speichern**

Daten (Einstellungen + `deals.db`) liegen unter `%APPDATA%\DealApp\data`.

## Bauen

Voraussetzung: [Rust](https://rustup.rs) (stable), unter Windows mit den MSVC Build Tools.

```bash
cargo run --release
```

Die fertige Datei liegt unter `target\release\deal-app.exe`. Jeder Push baut außerdem über GitHub Actions eine Windows-Exe (Artefakt `deal-app-windows`).

Cross-Build von Linux aus:

```bash
rustup target add x86_64-pc-windows-gnu
```

```bash
cargo build --release --target x86_64-pc-windows-gnu
```

## Aufbau

| Datei | Inhalt |
|---|---|
| `src/main.rs` | Start, Fenster |
| `src/app.rs` | Oberfläche (egui): Deal-Liste, Einstellungen, Protokoll |
| `src/worker.rs` | Hintergrund-Thread: Abfrage → Filter → Nachprüfung → Speichern → Benachrichtigen |
| `src/keepa.rs` | Keepa-API-Client (`/deal`, `/product`, `/token`) |
| `src/deals.rs` | Deal-Bewertung (Rabatt ggü. Ø 90 Tage, Filter) |
| `src/store.rs` | SQLite-Verlauf und Duplikat-Erkennung |
| `src/notifier.rs` | Windows-Toast-Benachrichtigungen |
| `src/config.rs` | Einstellungen (JSON) |
| `src/demo.rs` | Beispieldaten für den Demo-Modus |

## Ideen für die nächsten Schritte

- Tray-Icon + Autostart, damit die App unsichtbar im Hintergrund läuft
- Klick auf Benachrichtigung öffnet direkt das Angebot
- Merkliste: bestimmte ASINs mit Wunschpreis überwachen
- Zusätzliche Kanäle (Discord-Webhook, Telegram)
- Preisverlaufs-Diagramm in der App
