//! Preisverlauf der Merkliste als CSV, so dass Excel ihn in deutscher Einstellung direkt öffnet:
//! Semikolon als Trenner, Dezimalkomma, Datum als TT.MM.JJJJ HH:MM.

use crate::store::WatchItem;

fn feld(s: &str) -> String {
    if s.contains([';', '"', '\n']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

fn betrag(cents: i64) -> String {
    format!("{},{:02}", cents / 100, (cents % 100).abs())
}

fn zeit(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default()
}

/// Eine Zeile je Messung. `verlauf` liefert für eine ASIN die Messungen als (Unix-Zeit, Cent).
pub fn merkliste_csv(items: &[WatchItem], verlauf: impl Fn(&str) -> Vec<(i64, i64)>) -> String {
    let mut out = String::from("ASIN;Titel;Zeitpunkt;Preis €;Wunschpreis €\r\n");
    for it in items {
        let titel = feld(it.title.as_deref().unwrap_or(""));
        let wunsch = it.target.map(betrag).unwrap_or_default();
        for (t, p) in verlauf(&it.asin) {
            out.push_str(&format!("{};{titel};{};{};{wunsch}\r\n", it.asin, zeit(t), betrag(p)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_fuer_excel() {
        let items = vec![
            WatchItem { asin: "B01".into(), title: Some("SSD; 2 TB \"Pro\"".into()), target: Some(9_999), ..Default::default() },
            WatchItem { asin: "B02".into(), title: None, ..Default::default() },
        ];
        let csv = merkliste_csv(&items, |a| if a == "B01" { vec![(1_700_000_000, 12_345), (1_700_100_000, 9_900)] } else { vec![] });
        let zeilen: Vec<&str> = csv.split("\r\n").collect();
        assert_eq!(zeilen[0], "ASIN;Titel;Zeitpunkt;Preis €;Wunschpreis €");
        assert!(zeilen[1].starts_with("B01;\"SSD; 2 TB \"\"Pro\"\"\";"), "{}", zeilen[1]);
        assert!(zeilen[1].ends_with(";123,45;99,99"), "{}", zeilen[1]);
        assert!(zeilen[2].ends_with(";99,00;99,99"));
        assert_eq!(zeilen.len(), 4, "zwei Messungen, Kopf, leere letzte Zeile");
    }
}
