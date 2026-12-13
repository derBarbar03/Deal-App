//! Demo-Datenquelle: erzeugt zufällige, klar als DEMO markierte Deals,
//! damit sich die Oberfläche ohne Keepa-API-Key ausprobieren lässt.

use crate::keepa::KeepaDeal;

const PRODUCTS: &[(&str, i64)] = &[
    ("[DEMO] Grafikkarte RTX-Klasse 16 GB GDDR7", 89_900),
    ("[DEMO] Grafikkarte Mittelklasse 12 GB", 42_900),
    ("[DEMO] NVMe SSD 2 TB PCIe 4.0 M.2", 15_900),
    ("[DEMO] NVMe SSD 4 TB PCIe 5.0 M.2", 39_900),
    ("[DEMO] DDR5 RAM 32 GB Kit (2x16 GB) 6000 MT/s", 11_900),
    ("[DEMO] Prozessor 8 Kerne / 16 Threads, Sockel AM5", 34_900),
    ("[DEMO] Mainboard ATX B-Chipsatz WLAN", 18_900),
    ("[DEMO] Gaming-Monitor 27 Zoll 1440p 165 Hz IPS", 32_900),
    ("[DEMO] Netzteil 850 W 80+ Gold modular", 12_900),
    ("[DEMO] CPU-Luftkühler Dual Tower", 6_900),
    ("[DEMO] Mechanische Tastatur TKL", 8_900),
    ("[DEMO] Gaming-Maus kabellos 60 g", 7_900),
];

/// 0–3 zufällige Deals im Keepa-Format.
pub fn generate(price_type_index: usize) -> Vec<KeepaDeal> {
    let count = rand::random_range(0..=3);
    let now_km = (chrono::Utc::now().timestamp() / 60) - 21_564_000;
    (0..count)
        .map(|_| {
            let (title, base) = PRODUCTS[rand::random_range(0..PRODUCTS.len())];
            let discount: f64 = rand::random_range(0.12..0.45);
            let price = ((base as f64 * (1.0 - discount)) as i64 / 100) * 100 - 1;
            let mut current = vec![-1; price_type_index + 1];
            current[price_type_index] = price;
            let mut avg90 = vec![-1; price_type_index + 1];
            avg90[price_type_index] = base;
            let mut avg_day = vec![-1; price_type_index + 1];
            avg_day[price_type_index] = base;
            let mut delta = vec![0; price_type_index + 1];
            delta[price_type_index] = (discount * 100.0) as i64;
            KeepaDeal {
                asin: format!("DEMO{:06}", rand::random_range(0..1_000_000)),
                title: Some(title.to_string()),
                avg: vec![Some(avg_day), None, None, Some(avg90)],
                delta_percent: vec![Some(delta)],
                current,
                creation_date: now_km,
                last_update: now_km,
                ..Default::default()
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn generates_parseable_deals() {
        for _ in 0..20 {
            for d in super::generate(0) {
                let p = d.current_price(0).unwrap();
                let a = d.avg_price(crate::keepa::interval::DAYS_90, 0).unwrap();
                assert!(p < a);
            }
        }
    }
}
