//! Produktkategorie anhand des Deal-Titels erkennen (Stichwort-Regeln).
//!
//! Die Regeln werden der Reihe nach geprüft; spezifische Fälle stehen vorne,
//! z. B. "Gaming-PC mit RTX 5070" (Komplett-PC, nicht Grafikkarte),
//! "Laptop mit 16 GB RAM" (Notebook) oder "externe SSD" (Zubehör, nicht SSD).

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;

/// Hauptkategorie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MainCategory {
    Components,
    CompletePcs,
    Notebooks,
    Monitors,
    Accessories,
    Network,
    Other,
}

impl MainCategory {
    pub const ALL: [MainCategory; 7] = [
        MainCategory::Components,
        MainCategory::CompletePcs,
        MainCategory::Notebooks,
        MainCategory::Monitors,
        MainCategory::Accessories,
        MainCategory::Network,
        MainCategory::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MainCategory::Components => "PC-Bauteile",
            MainCategory::CompletePcs => "Komplett-PCs",
            MainCategory::Notebooks => "Notebooks & Tablets",
            MainCategory::Monitors => "Monitore",
            MainCategory::Accessories => "Zubehör & Peripherie",
            MainCategory::Network => "Netzwerk & NAS",
            MainCategory::Other => "Sonstiges",
        }
    }

    /// Unterkategorien dieser Hauptkategorie.
    pub fn subs(self) -> impl Iterator<Item = Category> {
        Category::ALL.into_iter().filter(move |c| c.main() == self)
    }
}

/// Unterkategorie (jede gehört zu genau einer Hauptkategorie).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Category {
    // PC-Bauteile
    Gpu,
    Cpu,
    Mainboard,
    Ram,
    Ssd,
    Hdd,
    Psu,
    Case,
    Cooling,
    // Komplett-PCs
    GamingPc,
    MiniPc,
    DesktopPc,
    // Notebooks & Tablets
    Notebook,
    Tablet,
    // Monitore
    Monitor,
    // Zubehör & Peripherie
    Keyboard,
    Mouse,
    Headset,
    Webcam,
    Speaker,
    Controller,
    ExternalStorage,
    CablesHubs,
    Printer,
    // Netzwerk & NAS
    Router,
    Nas,
    NetworkOther,
    // Sonstiges
    Other,
}

impl Category {
    pub const ALL: [Category; 28] = [
        Category::Gpu,
        Category::Cpu,
        Category::Mainboard,
        Category::Ram,
        Category::Ssd,
        Category::Hdd,
        Category::Psu,
        Category::Case,
        Category::Cooling,
        Category::GamingPc,
        Category::MiniPc,
        Category::DesktopPc,
        Category::Notebook,
        Category::Tablet,
        Category::Monitor,
        Category::Keyboard,
        Category::Mouse,
        Category::Headset,
        Category::Webcam,
        Category::Speaker,
        Category::Controller,
        Category::ExternalStorage,
        Category::CablesHubs,
        Category::Printer,
        Category::Router,
        Category::Nas,
        Category::NetworkOther,
        Category::Other,
    ];

    pub fn main(self) -> MainCategory {
        use Category::*;
        match self {
            Gpu | Cpu | Mainboard | Ram | Ssd | Hdd | Psu | Case | Cooling => {
                MainCategory::Components
            }
            GamingPc | MiniPc | DesktopPc => MainCategory::CompletePcs,
            Notebook | Tablet => MainCategory::Notebooks,
            Monitor => MainCategory::Monitors,
            Keyboard | Mouse | Headset | Webcam | Speaker | Controller | ExternalStorage
            | CablesHubs | Printer => MainCategory::Accessories,
            Router | Nas | NetworkOther => MainCategory::Network,
            Other => MainCategory::Other,
        }
    }

    pub fn label(self) -> &'static str {
        use Category::*;
        match self {
            Gpu => "Grafikkarten",
            Cpu => "Prozessoren (CPU)",
            Mainboard => "Mainboards",
            Ram => "Arbeitsspeicher (RAM)",
            Ssd => "SSDs",
            Hdd => "Festplatten (HDD)",
            Psu => "Netzteile",
            Case => "Gehäuse",
            Cooling => "Kühlung & Lüfter",
            GamingPc => "Gaming-PCs",
            MiniPc => "Mini-PCs",
            DesktopPc => "Desktop-PCs",
            Notebook => "Notebooks",
            Tablet => "Tablets",
            Monitor => "Monitore",
            Keyboard => "Tastaturen",
            Mouse => "Mäuse & Mauspads",
            Headset => "Headsets & Kopfhörer",
            Webcam => "Webcams & Mikrofone",
            Speaker => "Lautsprecher",
            Controller => "Controller",
            ExternalStorage => "Externe Speicher & USB-Sticks",
            CablesHubs => "Kabel, Hubs & Ladegeräte",
            Printer => "Drucker",
            Router => "Router & WLAN",
            Nas => "NAS",
            NetworkOther => "Sonstiges Netzwerk",
            Other => "Sonstiges",
        }
    }

    /// Kurzform für Badges, z. B. "PC-Bauteile › Grafikkarten".
    pub fn path(self) -> String {
        if self.main() == MainCategory::Other || self.main().label() == self.label() {
            self.label().to_string()
        } else {
            format!("{} › {}", self.main().label(), self.label())
        }
    }
}

/// Regel: Kategorie + Muster (eines muss passen) + Ausschlussmuster (keines darf passen).
struct Rule {
    category: Category,
    any: Regex,
    unless: Option<Regex>,
}

fn rule(category: Category, any: &str, unless: Option<&str>) -> Rule {
    Rule {
        category,
        any: Regex::new(&format!("(?i){any}")).expect("gültiges Muster"),
        unless: unless.map(|u| Regex::new(&format!("(?i){u}")).expect("gültiges Muster")),
    }
}

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    use Category::*;
    vec![
        // Nicht-PC-Geräte, die sonst Hardware-Stichwörter enthalten (TVs, Konsolen, Handys).
        rule(
            Other,
            r"\b(smart[- ]?tv|fernseher|oled[- ]tv|qled|playstation|ps5|xbox|nintendo|switch 2|smartphone|iphone|galaxy s\d|pixel \d)\b",
            Some(r"\b(controller|gamepad|ssd|headset|monitor)\b"),
        ),
        // Komplett-PCs und Notebooks vor den Bauteilen ("Gaming-PC mit RTX …").
        rule(
            Notebook,
            r"\b(laptop|notebook|macbook|chromebook|ultrabook|surface laptop|zenbook|vivobook|expertbook|thinkpad|thinkbook|ideapad|yoga slim|elitebook|probook|latitude|inspiron|xps \d+|legion \d|rog strix g|rog zephyrus|tuf gaming [af]\d\d|swift go|aspire \d)\b",
            Some(
                r"\b(rucksack|tasche|sleeve|ständer|kühler|netzteil|ladegerät|hülle|hub|dock|halterung)\s+für\b|\bfür\s+(laptops?|notebooks?|macbooks?)\b|\b(laptop|notebook)[- ](rucksack|tasche|ständer|hülle|kühler|netzteil|sleeve|schloss)",
            ),
        ),
        rule(
            Tablet,
            r"\b(tablet|ipad|galaxy tab|idea tab|fire (hd|max)|surface pro)\b",
            Some(r"\b(hülle|case|cover|ständer|halterung)\b"),
        ),
        rule(
            MiniPc,
            r"\b(mini[- ]?pc|nuc|mac mini|micro[- ]pc|optiplex \d+ micro|thinkcentre m\d+q?|raspberry\s?pi)\b",
            None,
        ),
        rule(
            GamingPc,
            r"\b(gaming[- ]?pc|gamer[- ]?pc|gaming[- ]rechner|komplett[- ]?pc|gaming[- ]desktop)\b",
            None,
        ),
        rule(
            DesktopPc,
            r"\b(desktop[- ]?pc|workstation|all[- ]in[- ]one[- ]pc|imac|prodesk|elitedesk|optiplex|thinkcentre)\b",
            Some(r"grafikkarte|\bgpu\b"),
        ),
        // Monitore (auch ohne das Wort "Monitor": Zoll/Hz/Auflösung).
        rule(
            Monitor,
            r"\b(monitor|bildschirm|gaming[- ]display)\b|\b\d{2}(?:[,.]\d)?\s?(?:zoll|”|\x22|'')\s.*\b\d{2,3}\s?hz\b|\b(wqhd|uwqhd)\b",
            Some(r"\b(halterung|monitorarm|monitor[- ]?arm|lightbar|kabel|baby)\b"),
        ),
        // NAS-Geräte vor den Bauteilen (nennen RAM/CPU), aber nicht NAS-Festplatten.
        rule(
            Nas,
            r"\b(nas|nasync|diskstation|synology|qnap)\b",
            Some(r"\b(festplatte|hdd|ssd|ironwolf|wd red|exos|n300)\b"),
        ),
        // Externe Speicher vor SSD/HDD.
        rule(
            ExternalStorage,
            r"\b(externe?n?\s+(ssd|festplatte|hdd)|portable\s+ssd|usb[- ]sticks?|speicherkarten?|micro\s?sd|sd[- ]karten?|flash[- ]laufwerk)\b",
            None,
        ),
        // PC-Bauteile.
        rule(
            Mainboard,
            r"\b(mainboard|motherboard|[abhxz]\d{3}m?(-[a-z]+)?\s|[abhxz]\d{3}m?\b.*\b(sockel|am[45]|lga ?1[78]\d\d))\b",
            None,
        ),
        rule(
            Gpu,
            r"\b(grafikkarte|geforce|rtx\s?\d{4}|gtx\s?\d{3,4}|radeon\s?(rx|pro)|rx\s?\d{4}\s?(xt|gre)?|arc\s?[ab]\d{2,3})\b",
            None,
        ),
        rule(
            Case,
            r"\b(pc[- ]?gehäuse|gehäuse|midi[- ]tower|mini[- ]tower|big[- ]tower)\b",
            Some(r"\b(festplattengehäuse|ssd[- ]gehäuse|externe?s?)\b"),
        ),
        rule(
            Cooling,
            r"(cpu[- ]?kühler|kühler\b|wasserkühlung|aio[- ]wasserkühlung|all[- ]in[- ]one[- ]?(flüssig|wasser)|lüfter\b|\bfans?\b|wärmeleitpaste|\bradiator\b)",
            Some(r"\b(laptop|notebook)\b"),
        ),
        rule(
            Cpu,
            r"\b(prozessor|ryzen\s?[3579]|ryzen\s?threadripper|core\s?i[3579]|core\s?ultra|xeon|athlon|\bcpu\b)",
            Some(r"\b(kühler|lüfter)\b"),
        ),
        rule(
            Ram,
            r"\b(ddr[345]|arbeitsspeicher|ram[- ]kit|so-?dimm|dimm)\b",
            None,
        ),
        rule(Ssd, r"\b(ssd|nvme|m\.2)\b", None),
        rule(
            Hdd,
            r"\b(festplatte|hdd|ironwolf|wd red|barracuda|exos|toshiba n300)\b",
            None,
        ),
        rule(
            Psu,
            r"\b(netzteil|psu|80\s?\+|80 plus)\b",
            Some(r"\b(usb|ladegerät|laptop|notebook|charger|gan)\b"),
        ),
        // Zubehör & Peripherie.
        rule(
            Keyboard,
            r"\b(tastatur|keyboard|keycaps|mx keys|handballenauflage)\b",
            None,
        ),
        rule(
            Mouse,
            r"\b(maus|mouse|mauspad|mousepad|gaming[- ]?mäuse)\b",
            None,
        ),
        rule(
            Headset,
            r"\b(headset|kopfhörer|in[- ]ear|earbuds|airpods)\b",
            None,
        ),
        rule(
            Speaker,
            r"\b(lautsprecher|speaker|soundbar|soundlink|subwoofer|boombox|jbl (xtreme|charge|flip|go|clip|boombox))\b",
            None,
        ),
        rule(
            Webcam,
            r"\b(webcam|mikrofon|microphone|streaming[- ]?kamera)\b",
            None,
        ),
        rule(
            Controller,
            r"\b(controller|gamepad|joystick|lenkrad)\b",
            None,
        ),
        rule(
            CablesHubs,
            r"\b(usb[- ]?hub|hub|dockingstation|dock|kabel|adapter|kvm|ladegerät|charger|powerbank)\b",
            None,
        ),
        rule(Printer, r"\b(drucker|printer|toner|tinte)\b", None),
        // Netzwerk & NAS.
        rule(
            Router,
            r"\b(router|fritz!?box|mesh|wlan|wi-?fi\s?[67]|repeater|access point)\b",
            None,
        ),
        rule(
            NetworkOther,
            r"\b(switch|powerline|netzwerk|ethernet|lan[- ]kabel)\b",
            None,
        ),
    ]
});

/// Kategorie eines Deals anhand seines Titels.
pub fn classify(title: &str) -> Category {
    RULES
        .iter()
        .find(|r| r.any.is_match(title) && !r.unless.as_ref().is_some_and(|u| u.is_match(title)))
        .map(|r| r.category)
        .unwrap_or(Category::Other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Category::*;

    #[test]
    fn classifies_real_deal_titles() {
        let cases = [
            (
                "ASUS TUF Gaming B850M-E WiFi Mainboard Sockel AMD AM5",
                Mainboard,
            ),
            (
                "ASUS PRIME B760M-A WIFI Mainboard (mATX, Intel LGA 1700, DDR5, Wi-Fi 6, PCIe 4.0, 2x M.2)",
                Mainboard,
            ),
            (
                "ASUS ROG Strix B850-G Gaming WiFi Mainboard, AMD AM5, Micro-ATX, DDR5, PCIe 5.0, WiFi 7",
                Mainboard,
            ),
            ("ASUS TUF Gaming 850W Gold EVO Gaming Netzteil", Psu),
            (
                "Zalman GigaMax III ZM850-GV3 850W PSU White Netzteil Weiss teilmodular",
                Psu,
            ),
            (
                "Sharkoon Rebel P20 1000W PC-Netzteil Weiß – ATX 3.1, vollmodular",
                Psu,
            ),
            (
                "Samsung 870 EVO SATA III 2,5 Zoll SSD, 500 GB, MZ-77E500B/EU interne SSD-Festplatte",
                Ssd,
            ),
            (
                "Verbatim Vi3000 1TB M.2 2280 NVME SSD (PCle Gen3, bis zu 3.100 MB/S)",
                Ssd,
            ),
            (
                "[Amazon] Crucial X9 Portable SSD 1TB – externe SSD, bis zu 1.050 MB/s",
                ExternalStorage,
            ),
            (
                "[128,18€ eff.] AMD Ryzen 5 7600X CPU [Tray] (6C/12T, 4.70-5.30 GHz)",
                Cpu,
            ),
            (
                "AMD Ryzen 9 9900X3D Tray Prozessor | 12C/24T, 4.4-5.5 GHz, AM5",
                Cpu,
            ),
            (
                "16GB GIGABYTE Radeon RX 9070 Gaming OC, 256bit GDDR6, 2x HDMI, 2x DP",
                Gpu,
            ),
            (
                "XFX Swift AMD Radeon RX 9070GRE Triple Fan Gaming Edition mit 12 GB GDDR6",
                Gpu,
            ),
            ("MSI RTX3090 GAMING X TRIO 24GB GDDR6X HDMI 3xDP", Gpu),
            (
                "ASUS TUF Gaming LC III 360 ARGB All-in-One-Flüssig-CPU-Kühler (360 mm Radiator)",
                Cooling,
            ),
            ("Kingston FURY Beast DDR5 32GB (2x16GB) 6000MT/s", Ram),
            ("Seagate IronWolf 8TB NAS Festplatte", Hdd),
            (
                "Microsoft Surface Laptop, 13\" | Snapdragon X Plus | 16GB RAM, 512GB SSD",
                Notebook,
            ),
            (
                "Lenovo Idea Tab Pro G2 13 Zoll Tablet Matt Anti Glare Tastatur und Stift",
                Tablet,
            ),
            (
                "[Amazon] Fire HD 8 Tablet (2024) – 8 Zoll HD, 64 GB Speicher",
                Tablet,
            ),
            (
                "Dell Optiplex 3060 Micro Mini PC - Intel i5 8500T, 8GB DDR4 RAM",
                MiniPc,
            ),
            (
                "HP EliteDesk 800 G8 Mini PC - Intel i5 11500, 16GB RAM",
                MiniPc,
            ),
            ("Gaming PC Ryzen 7 7800X3D, RTX 5070, 32 GB DDR5", GamingPc),
            (
                "GIGABYTE GO27Q32 27” OLED WQHD 320Hz, 300cd/m², Lieferung 2027",
                Monitor,
            ),
            ("LG UltraGear 27GR75Q Gaming Monitor 27 Zoll", Monitor),
            (
                "ASUS RT-BE90U BE9400 Wi-Fi 7 Tri-Band Router (6 GHz) für 119 € bei Amazon",
                Router,
            ),
            (
                "Amazon: UGREEN NASync DXP4800 GT 4-Bay NAS (Ryzen R2314, 8GB DDR4)",
                Nas,
            ),
            ("Logitech G Pro X2 Superstrike Gaming Maus", Mouse),
            ("Logitech MX Keys S Tastatur", Keyboard),
            (
                "Bose SoundLink Flex (2. Gen.) in Nebelgrau mit Mikrofon",
                Speaker,
            ),
            ("Xbox Series X – 1TB Schwarz", Other),
            (
                "Samsung GU55U7079HUXZG 55 Zoll 4K Crystal UHD Smart-TV",
                Other,
            ),
            ("Aqara Video Türklingel mit Kamera G410", Other),
            (
                "Battlefield 6 (Phantom Edition) - PS5 Playstation - Disc",
                Other,
            ),
            (
                "Alza.de: ARKN Intel Arc Pro B50 Workstation-Grafikkarte (16GB GDDR6, 4x Mini-DP)",
                Gpu,
            ),
            (
                "Proshop: DeepCool CG530 4F Midi-Tower PC-Gehäuse (ATX, Tempered Glass, 4x 120mm Lüfter)",
                Case,
            ),
            (
                "[ESM] HP EliteBook 865 G9 (16\" Ryzen 7 Pro 6850U, 16 GB DDR5, 500 GB NVMe)",
                Notebook,
            ),
            (
                "Macbook Neo 13'' A18 6-Core CPU 5-Core GPU - 8 GB - 256 GB SSD - inkl. Hülle",
                Notebook,
            ),
            ("Laptop-Rucksack 15,6 Zoll wasserdicht", Other),
            (
                "Logitech MX Keys S (graphit) mit Handballenauflage",
                Keyboard,
            ),
            (
                "(prime) Anker 30W USB C Ladegerät, GaN 511 Nano 3",
                CablesHubs,
            ),
            ("ELAC VARRO PS 500 Subwoofer | 500W RMS", Speaker),
            ("Raspberry PI 5 - 1 GB", MiniPc),
            ("Arctic P12 PWM PST Gehäuselüfter 5er Pack", Cooling),
        ];
        let wrong: Vec<String> = cases
            .iter()
            .filter(|(t, want)| classify(t) != *want)
            .map(|(t, want)| format!("{t}: erkannt {:?}, erwartet {want:?}", classify(t)))
            .collect();
        assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
    }

    #[test]
    fn categories_have_consistent_mains() {
        for m in MainCategory::ALL {
            assert!(m.subs().count() >= 1, "{m:?} ohne Unterkategorie");
        }
        assert_eq!(Gpu.path(), "PC-Bauteile › Grafikkarten");
        assert_eq!(Monitor.path(), "Monitore");
        assert_eq!(Other.path(), "Sonstiges");
    }
}

/// Kategorien der aktuellen echten Feed-Titel anzeigen (Netzwerk nötig):
/// `cargo test classify_live_titles -- --ignored --nocapture`
#[cfg(test)]
mod live {
    #[test]
    #[ignore]
    fn classify_live_titles() {
        let client = crate::feeds::FeedClient::default();
        for url in [
            "https://www.mydealz.de/rss/gruppe/hardware",
            "https://www.mydealz.de/rss/gruppe/pc-zubehoer",
            "https://www.mydealz.de/rss/gruppe/computer",
            "https://www.mydealz.de/rss/gruppe/elektronik",
        ] {
            for e in client.fetch(url).unwrap_or_default().iter().take(15) {
                println!(
                    "{:<45} | {}",
                    super::classify(&e.title).path(),
                    e.title.chars().take(80).collect::<String>()
                );
            }
        }
    }
}
