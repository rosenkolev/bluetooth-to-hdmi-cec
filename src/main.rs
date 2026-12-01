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
    log::info!("bluetooth-to-hdmi-cec {VERSION} starting");
    let adapters = cec::sys::adapters();
    if adapters.is_empty() {
        log::error!(
            "No HDMI-CEC adapter (/dev/cecN) found; stopping. Check on the host: ls /dev/cec* \
             (none: the kernel has no CEC driver for the HDMI ports). Docker: mount the host's /dev \
             read-only at /host/dev, or pass each adapter (devices: - /dev/cec0)."
        );
        std::process::exit(1);
    }
    // Before any thread starts: become a normal user when that is safe.
    let peek = config::Config::peek(&data_dir);
    let paths: Vec<String> = adapters.iter().map(|a| a.1.clone()).collect();
    let root_reason = privilege::drop_root(&data_dir, peek.http.port, &paths);

    // One gateway per HDMI port. /data holds HDMI 1 and the board settings (HTTP, MQTT,
    // Bluetooth, phone keys); HDMI 2 and up have their own folder, /data/cec1, ...
    let board = config::Config::load(&data_dir, 0);
    let ports: Vec<(u32, String, PathBuf, config::Config)> = adapters
        .into_iter()
        .map(|(n, path)| {
            let dir = if n == 0 { data_dir.clone() } else { data_dir.join(format!("cec{n}")) };
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::error!("cannot create {}: {e}", dir.display());
            }
            let mut cfg = config::Config::load(&dir, n);
            cfg.share_board_settings(&board);
            cfg.save(&dir);
            let state = if cfg.cec.enabled { "on" } else { "turned off (cec.enabled)" };
            log::info!("HDMI {}: {path}, \"{}\", {state}", n + 1, cfg.name);
            (n, path, dir, cfg)
        })
        .collect();

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    rt.block_on(async move {
        let gateways: Vec<_> = ports.into_iter().map(|(n, path, dir, cfg)| app::App::new(n, path, dir, cfg)).collect();
        for app in &gateways {
            if let Some(reason) = &root_reason {
                app.set_problem(app::Problem::new("root", app::Level::Info, "Runs as root", reason.clone()));
            }
            tokio::spawn(app.clone().run_saver());
            if app.cfg().cec.enabled {
                tokio::spawn(cec::bus::run(app.clone()));
                tokio::spawn(session::run(app.clone()));
                tokio::spawn(mqtt::run(app.clone()));
            }
        }
        // Phone keys and pairing belong to the board: the first port that is on handles them.
        let main = gateways.iter().find(|a| a.cfg().cec.enabled).unwrap_or(&gateways[0]).clone();
        if main.cfg().cec.enabled {
            tokio::spawn(hid::run(main.clone()));
            tokio::spawn(bluez::run(main.clone()));
        }
        tokio::spawn(web::run(gateways.clone(), main));
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).expect("signal");
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = term.recv() => {}
        }
        log::info!("stopping");
        for app in &gateways {
            app.flush();
        }
    });
}
