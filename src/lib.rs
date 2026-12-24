//! Gemeinsamer Kern der Deal-App: Quellen, Bewertung, Speicher und Hintergrund-Worker.
//! Genutzt von der Desktop-Oberfläche (`deal-app`, Feature `gui`) und dem
//! Linux-Serverprogramm (`deal-server`, Feature `server`).

pub mod amazon;
pub mod category;
pub mod config;
pub mod deals;
pub mod demo;
pub mod export;
pub mod feeds;
pub mod kanaele;
pub mod keepa;
pub mod mailalerts;
#[cfg(feature = "server")]
pub mod mailer;
#[cfg(feature = "gui")]
pub mod notifier;
pub mod store;
pub mod worker;
