// Name, Beschreibung und Symbol in die Windows-exe schreiben.
// Die App-Umgebung zeigt ProductName und FileDescription auf der Kachel der App.
const APP_NAME: &str = "Deal-App";

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        if std::path::Path::new("assets/icon.ico").exists() {
            res.set_icon("assets/icon.ico");
        }
        res.set("ProductName", APP_NAME);
        res.set("FileDescription", env!("CARGO_PKG_DESCRIPTION"));
        // Quelle für Updates in der App-Umgebung
        res.set("Repository", env!("CARGO_PKG_REPOSITORY"));
        if !cfg!(windows) {
            res.set_windres_path("x86_64-w64-mingw32-windres");
            res.set_ar_path("x86_64-w64-mingw32-ar");
        }
        // Nur für die Oberfläche, nicht für deal-server
        if let Err(e) = res.compile_for("deal-app") {
            println!("cargo:warning=Programmsymbol nicht eingebettet: {e}");
        }
    }
}
