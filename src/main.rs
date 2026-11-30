/// Release version: APP_VERSION at build time (set by CI from the git tag), else Cargo.toml.
pub const VERSION: &str = match option_env!("APP_VERSION") {
    Some(v) => v,
    None => env!("CARGO_PKG_VERSION"),
};

mod app;
mod bluez;
mod catalog;
mod cec;
mod command;
mod config;
mod hid;
mod mqtt;
mod net;
mod privilege;
mod quirks;
mod session;
mod store;
mod web;

use std::path::PathBuf;

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).format_timestamp_secs().init();
    let data_dir = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        log::error!("cannot create data dir {}: {e}", data_dir.display());
    }
    // Before any thread starts: become a normal user when that is safe.
    let peek = config::Config::peek(&data_dir);
    let root_reason = privilege::drop_root(&data_dir, peek.http.port, &peek.cec.device);
    let cfg = config::Config::load(&data_dir);
    cfg.save(&data_dir);
    log::info!("bluetooth-to-hdmi-cec {VERSION} starting as \"{}\"", cfg.name);

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    rt.block_on(async move {
        let app = app::App::new(data_dir, cfg);
        if let Some(reason) = root_reason {
            app.set_problem(app::Problem::new("root", app::Level::Info, "Runs as root", reason));
        }
        tokio::spawn(app.clone().run_saver());
        tokio::spawn(cec::bus::run(app.clone()));
        tokio::spawn(session::run(app.clone()));
        tokio::spawn(mqtt::run(app.clone()));
        tokio::spawn(web::run(app.clone()));
        tokio::spawn(hid::run(app.clone()));
        tokio::spawn(bluez::run(app.clone()));
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        log::info!("stopping");
        app.flush();
    });
}
