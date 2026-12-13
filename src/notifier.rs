//! Desktop-Benachrichtigungen (unter Windows als Toast im Info-Center).

use crate::deals::{FoundDeal, eur};

pub fn notify_deal(deal: &FoundDeal) {
    let mut headline = format!(
        "-{:.0} % · {} (Ø90 {})",
        deal.discount_pct,
        eur(deal.price),
        eur(deal.avg90)
    );
    if deal.is_all_time_low {
        headline.push_str(" · Allzeit-Tief");
    } else if deal.is_lowest90 {
        headline.push_str(" · Tiefstpreis 90 T.");
    }
    let body = format!("{}\n{}", deal.title, deal.price_type.label());
    show(&headline, &body);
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
