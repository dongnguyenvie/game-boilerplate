// The Tauri 2 shell: a window that loads the web app. The game is the page it shows; the shell adds
// only the store plugin (apps/desktop/src/shell.ts) and passes `?…` arguments to the page as its
// query, so the web client's URL parameters work on the desktop too:
// `Game.app/Contents/MacOS/Game "?renderer=2d"`, `Game.exe "?renderer=2d"`, `game "?renderer=2d"`.
use std::path::PathBuf;
use tauri::{WebviewUrl, WebviewWindowBuilder};

fn main_result(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let query: Vec<String> = std::env::args()
        .skip(1)
        .filter_map(|arg| arg.strip_prefix('?').map(str::to_owned))
        .collect();
    // `index.html` with no query: the page every Tauri app opens. Tauri joins a path onto the app's
    // own URL (the dev server, or `tauri://localhost`), and the asset protocol reads a request's path
    // without its query.
    let page = if query.is_empty() {
        "index.html".to_owned()
    } else {
        format!("index.html?{}", query.join("&"))
    };
    WebviewWindowBuilder::new(app, "main", WebviewUrl::App(PathBuf::from(page)))
        .title("Game")
        .inner_size(1280.0, 720.0)
        .resizable(true)
        .build()?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_store::Builder::default().build())
        .setup(|app| main_result(app).map_err(|e| e.into()))
        .run(tauri::generate_context!());
    if let Err(error) = app {
        eprintln!("desktop: {error}");
        std::process::exit(1);
    }
}
