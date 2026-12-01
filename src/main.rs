/// Release version: APP_VERSION at build time (set by CI from the git tag), else Cargo.toml.
pub const VERSION: &str = match option_env!("APP_VERSION") {
    Some(v) if !v.is_empty() => v,
    _ => env!("CARGO_PKG_VERSION"),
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
use std::time::Duration;

/// How long to wait at start for the CEC driver (it may load after the container starts).
const ADAPTER_WAIT: Duration = Duration::from_secs(60);

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).format_timestamp_secs().init();
    let data_dir = PathBuf::from(std::env::var("DATA_DIR").unwrap_or_else(|_| "/data".into()));
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        log::error!("cannot create data dir {}: {e}", data_dir.display());
    }
    log::info!("bluetooth-to-hdmi-cec {VERSION} starting");
    let adapters = find_adapters();
    if adapters.is_empty() {
        log::error!(
            "No HDMI-CEC adapter (/dev/cecN) found; stopping. Check on the host: ls /dev/cec* \
             (none: the kernel has no CEC driver for the HDMI ports). Docker: mount the host's /dev \
             read-only at /host/dev, or pass each adapter (devices: - /dev/cec0)."
        );
        std::process::exit(1);
    }

    // One gateway per HDMI port. /data/config.json holds the board settings (HTTP, MQTT,
    // Bluetooth, phone keys); each port has a folder named after its hardware port.
    let dirs: Vec<PathBuf> = adapters.iter().map(|a| data_dir.join(&a.key)).collect();
    // Before any thread starts: become a normal user when that is safe.
    let enabled: Vec<String> = adapters
        .iter()
        .zip(&dirs)
        .filter(|(_, dir)| config::Config::peek(dir).cec.enabled)
        .map(|(a, _)| a.path.clone())
        .collect();
    let peek = config::Config::peek(&data_dir);
    let root_reason = privilege::drop_root(&data_dir, peek.http.port, &enabled);

    let board = config::Config::load_board(&data_dir);
    board.save_board(&data_dir);
    let ports: Vec<_> = adapters
        .into_iter()
        .zip(dirs)
        .map(|(a, dir)| {
            if let Err(e) = std::fs::create_dir_all(&dir) {
                log::error!("cannot create {}: {e}", dir.display());
            }
            let cfg = config::Config::load_port(&dir, a.number, &board);
            cfg.save_port(&dir);
            let state = if cfg.cec.enabled { "on" } else { "turned off (cec.enabled)" };
            log::info!("HDMI {}: {} ({}), \"{}\", {state}", a.number + 1, a.path, a.key, cfg.name);
            (a, dir, cfg)
        })
        .collect();

    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("tokio runtime");
    rt.block_on(async move {
        let gateways: Vec<_> =
            ports.into_iter().map(|(a, dir, cfg)| app::App::new(a.number, a.path, dir, cfg)).collect();
        for app in &gateways {
            if let Some(reason) = &root_reason {
                app.set_problem(app::Problem::new("root", app::Level::Info, "Runs as root", reason.clone()));
            }
            tokio::spawn(app.clone().run_saver());
            if app.cfg().cec.enabled {
                tokio::spawn(cec::bus::run(app.clone()));
                tokio::spawn(session::run(app.clone()));
                tokio::spawn(mqtt::run(app.clone()));
            } else {
                // Remove what an earlier run left on the broker for this port.
                tokio::spawn(mqtt::retire(app.clone()));
            }
        }
        // Phone keys and pairing belong to the board: the first port that is on handles them.
        let main = gateways.iter().find(|a| a.cfg().cec.enabled).unwrap_or(&gateways[0]).clone();
        if main.cfg().cec.enabled {
            tokio::spawn(hid::run(main.clone()));
            tokio::spawn(bluez::run(main.clone()));
        }
        tokio::spawn(bluez::share_host_id(gateways.clone()));
        tokio::spawn(web::run(gateways.clone(), main, data_dir, board.unreadable));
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

/// The adapters, waiting up to `ADAPTER_WAIT` for the first one. Port keys are made unique.
fn find_adapters() -> Vec<cec::sys::Found> {
    let start = std::time::Instant::now();
    let mut found = cec::sys::adapters();
    if found.is_empty() {
        log::warn!("no HDMI-CEC adapter yet; waiting up to {}s for the driver", ADAPTER_WAIT.as_secs());
    }
    while found.is_empty() && start.elapsed() < ADAPTER_WAIT {
        std::thread::sleep(Duration::from_secs(5));
        found = cec::sys::adapters();
    }
    let mut seen = std::collections::HashSet::new();
    for a in &mut found {
        if !seen.insert(a.key.clone()) {
            a.key = format!("{}-cec{}", a.key, a.number);
        }
    }
    found
}
