use std::sync::Mutex;

use tauri::{Manager, RunEvent, WebviewUrl, WebviewWindowBuilder};

/// Managed state holding the running embedded `citeseek` server handle.
struct ServerState(Mutex<Option<citeseek::ServerHandle>>);

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  tauri::Builder::default()
    .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
      if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
      }
    }))
    .manage(ServerState(Mutex::new(None)))
    .setup(|app| {
      if cfg!(debug_assertions) {
        app.handle().plugin(
          tauri_plugin_log::Builder::default()
            .level(log::LevelFilter::Info)
            .build(),
        )?;
      }

      let resource_dir = app
        .path()
        .resource_dir()
        .map_err(|e| std::io::Error::other(format!("gagal menentukan resource dir: {e}")))?;
      let static_dir = resource_dir.join("static");

      let config = citeseek::Config::from_env();
      let options = citeseek::ServerOptions {
        data_dir: None,
        static_dir: Some(static_dir),
        port: 8787,
      };
      let server = tauri::async_runtime::block_on(citeseek::start_server(config, options))
        .map_err(|e| std::io::Error::other(format!("gagal menjalankan server CiteSeek: {e}")))?;
      let url = server.url().to_string();

      {
        let state = app.state::<ServerState>();
        let mut guard = state
          .0
          .lock()
          .map_err(|_| std::io::Error::other("state server CiteSeek terkunci"))?;
        *guard = Some(server);
      }

      WebviewWindowBuilder::new(app, "main", WebviewUrl::External(url.parse()?))
        .title("CiteSeek")
        .inner_size(1280.0, 800.0)
        .center()
        .resizable(true)
        .build()?;

      Ok(())
    })
    .build(tauri::generate_context!())
    .expect("error while building tauri application")
    .run(|app_handle, event| {
      if let RunEvent::Exit = event {
        let state = app_handle.state::<ServerState>();
        let server = match state.0.lock() {
          Ok(mut guard) => guard.take(),
          Err(_) => None,
        };
        if let Some(server) = server {
          tauri::async_runtime::block_on(async {
            if let Err(e) = server.shutdown().await {
              log::error!("gagal mematikan server CiteSeek: {e}");
            }
          });
        }
      }
    });
}
