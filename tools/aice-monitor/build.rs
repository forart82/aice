use std::env;
use std::fs;
use std::path::PathBuf;

const PLACEHOLDER_HTML: &str = "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>AICE Monitor</title><link rel=\"stylesheet\" href=\"/styles.css\"></head><body><main><h1>AICE Monitor</h1><p>API online. UI assets pending merge.</p></main><script src=\"/app.js\"></script></body></html>\n";
const PLACEHOLDER_CSS: &str = "body{font-family:system-ui,sans-serif;background:#0d1117;color:#e6edf3;margin:2rem;}\n";
const PLACEHOLDER_JS: &str = "console.info('aice-monitor API ready');\n";
const PLACEHOLDER_LOGS_JS: &str = "window.AiceMonitorLogs = { init() {} };\n";
const PLACEHOLDER_SVG: &str = "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\"><rect x=\"2\" y=\"2\" width=\"60\" height=\"60\" rx=\"15\" fill=\"#6D28D9\"/><path fill=\"none\" stroke=\"#FFFFFF\" stroke-width=\"5.8\" stroke-linecap=\"round\" stroke-linejoin=\"round\" d=\"M8 35 H17 L21 41 L28 15 L36 49 L43 26 L47 35 H56\"/><circle cx=\"50\" cy=\"14\" r=\"4.8\" fill=\"#34D399\"/></svg>\n";

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let web_dir = manifest_dir.join("web");

    println!("cargo:rerun-if-changed={}", web_dir.display());

    let text_assets = [
        ("INDEX_HTML", "index.html", PLACEHOLDER_HTML),
        ("STYLES_CSS", "styles.css", PLACEHOLDER_CSS),
        ("APP_JS", "app.js", PLACEHOLDER_JS),
        ("LOGS_JS", "logs.js", PLACEHOLDER_LOGS_JS),
        ("FAVICON_SVG", "favicon.svg", PLACEHOLDER_SVG),
    ];

    let mut code = String::new();
    for (const_name, file_name, fallback) in text_assets {
        let path = web_dir.join(file_name);
        println!("cargo:rerun-if-changed={}", path.display());
        if path.is_file() {
            let escaped = path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
            code.push_str(&format!(
                "pub const {const_name}: &str = include_str!(\"{escaped}\");\n"
            ));
        } else {
            let escaped = fallback
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            code.push_str(&format!("pub const {const_name}: &str = \"{escaped}\";\n"));
        }
    }

    let ico_path = web_dir.join("favicon.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    if ico_path.is_file() {
        let escaped = ico_path.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"");
        code.push_str(&format!(
            "pub const FAVICON_ICO: &[u8] = include_bytes!(\"{escaped}\");\n"
        ));
    } else {
        code.push_str("pub const FAVICON_ICO: &[u8] = &[];\n");
    }

    fs::write(out_dir.join("web_assets.rs"), code).expect("write OUT_DIR/web_assets.rs");
}
