//! Desktop-Benachrichtigungen (unter Windows als Toast im Info-Center).
//! Ein Klick auf die Meldung öffnet das Angebot im Browser.

use crate::deals::FoundDeal;

/// Meldet einen Deal. `link` öffnet sich beim Klick auf die Meldung.
pub fn notify_deal(deal: &FoundDeal, link: Option<String>) {
    show(&headline(deal), &format!("{}\n{}", deal.title, deal.source), link);
}

/// Kurzfassung für die Toast-Überschrift, z. B. "-32 % · 149,99 € (Ø 219,00 €)".
pub fn headline(deal: &FoundDeal) -> String {
    crate::kanaele::kopfzeile(deal)
}

pub fn notify_summary(count: usize) {
    show(&format!("{count} neue Deals gefunden"), "Details in der Deal-App", None);
}

fn show(summary: &str, body: &str, link: Option<String>) {
    let result = notify_rust::Notification::new().appname("Deal-App").summary(summary).body(body).show();
    match result {
        Ok(handle) => klick_oeffnet(handle, link),
        Err(e) => eprintln!("Benachrichtigung fehlgeschlagen: {e}"),
    }
}

/// Wartet im Hintergrund auf einen Klick auf die Meldung und öffnet dann den Link.
/// Der Faden endet, sobald die Meldung angeklickt, geschlossen oder abgelaufen ist.
#[cfg(windows)]
fn klick_oeffnet(handle: notify_rust::NotificationHandle, link: Option<String>) {
    let Some(link) = link else { return };
    std::thread::spawn(move || {
        let _ = handle.wait_for_response(move |r: &notify_rust::NotificationResponse| {
            if matches!(r, notify_rust::NotificationResponse::Default) {
                let _ = open::that(&link);
            }
        });
    });
}

#[cfg(not(windows))]
fn klick_oeffnet<H>(_handle: H, _link: Option<String>) {}
