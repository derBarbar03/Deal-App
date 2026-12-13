//! Desktop-Benachrichtigungen (unter Windows als Toast im Info-Center).

use crate::deals::{FoundDeal, eur};

pub fn notify_deal(deal: &FoundDeal) {
    show(&headline(deal), &format!("{}\n{}", deal.title, deal.source));
}

/// Kurzfassung für die Toast-Überschrift, z. B. "-32 % · 149,99 € (Ø 219,00 €)".
pub fn headline(deal: &FoundDeal) -> String {
    let mut parts = Vec::new();
    if deal.target_reached {
        parts.push("Wunschpreis erreicht".to_string());
    }
    if let Some(d) = deal.discount_pct
        && d > 0.0
    {
        parts.push(format!("-{d:.0} %"));
    }
    match (deal.price, deal.reference) {
        (Some(p), Some(r)) => parts.push(format!(
            "{} statt {} ({})",
            eur(p),
            eur(r),
            deal.reference_label
        )),
        (Some(p), None) => parts.push(eur(p)),
        _ => {}
    }
    if deal.is_all_time_low {
        parts.push("Tiefstpreis".into());
    }
    if parts.is_empty() {
        parts.push("Neuer Deal".into());
    }
    parts.join(" · ")
}

pub fn notify_summary(count: usize) {
    show(
        &format!("{count} neue Deals gefunden"),
        "Details in der Deal-App",
    );
}

fn show(summary: &str, body: &str) {
    let result = notify_rust::Notification::new()
        .appname("Deal-App")
        .summary(summary)
        .body(body)
        .show();
    if let Err(e) = result {
        eprintln!("Benachrichtigung fehlgeschlagen: {e}");
    }
}
