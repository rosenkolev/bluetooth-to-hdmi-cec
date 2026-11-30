//! Run as a normal user. The container starts as root only to hand the data folder and the
//! devices (CEC adapter, input devices) to that user; then it drops root before any thread
//! starts. As a normal user the app can reach BlueZ over D-Bus, and nothing else that needs
//! root. CAP_NET_ADMIN is kept when the container has it (CEC monitor mode).

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

const CAP_NET_ADMIN: u32 = 12;

/// Drop root if it is safe. Must run before any thread starts. Returns why it stayed root.
pub fn drop_root(data_dir: &Path, http_port: u16, cec_device: &str) -> Option<String> {
    if unsafe { libc::geteuid() } != 0 {
        return None;
    }
    if std::env::var("RUN_AS_ROOT").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true")) {
        return Some("RUN_AS_ROOT is set".into());
    }
    if http_port < 1024 {
        return Some(format!("HTTP port {http_port} is below 1024"));
    }
    let env = |k: &str| std::env::var(k).ok().and_then(|v| v.trim().parse::<u32>().ok()).filter(|&v| v != 0);
    let owner = std::fs::metadata(data_dir).ok().filter(|m| m.uid() != 0).map(|m| (m.uid(), m.gid()));
    let uid = env("PUID").or(owner.map(|o| o.0)).unwrap_or(1000);
    let gid = env("PGID").or(owner.map(|o| o.1)).unwrap_or(uid);

    // Groups of the devices, so the user can still open them.
    let mut nodes = vec![cec_device.to_string()];
    nodes.extend(
        std::fs::read_dir("/dev/input").into_iter().flatten().flatten().map(|e| e.path().display().to_string()),
    );
    // INPUT_GID: the host's input group, for phones that connect after start (no
    // /dev/input/event node yet to read the group from).
    let mut groups: Vec<u32> = env("INPUT_GID").into_iter().collect();
    for node in &nodes {
        let Ok(meta) = std::fs::metadata(node) else { continue };
        if meta.gid() != 0 && !groups.contains(&meta.gid()) {
            groups.push(meta.gid());
        }
        let bits =
            if groups.contains(&meta.gid()) { meta.permissions().mode() >> 3 } else { meta.permissions().mode() };
        if node == cec_device && bits & 0o6 != 0o6 {
            return Some(format!("{node} is only usable by root"));
        }
    }
    if let Err(e) = chown_tree(data_dir, uid, gid) {
        if std::fs::metadata(data_dir).map(|m| m.uid() != uid).unwrap_or(true) {
            return Some(format!("cannot hand {} to user {uid}: {e}", data_dir.display()));
        }
    }
    // Without KEEPCAPS the kernel clears every capability when the uid changes. It is set only
    // to keep NET_ADMIN (CEC monitor mode), and then everything else is dropped explicitly.
    let keep_net_admin = caps().is_ok_and(|c| c.permitted & (1 << CAP_NET_ADMIN) != 0);
    let check = |r: libc::c_int| if r == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) };
    let switched = unsafe {
        let gids: Vec<libc::gid_t> = groups.iter().map(|&g| g as libc::gid_t).collect();
        check(libc::setgroups(gids.len() as _, gids.as_ptr()))
            .and_then(|_| check(libc::setresgid(gid, gid, gid)))
            .and_then(|_| if keep_net_admin { check(libc::prctl(libc::PR_SET_KEEPCAPS, 1, 0, 0, 0)) } else { Ok(()) })
            .and_then(|_| check(libc::setresuid(uid, uid, uid)))
    };
    if let Err(e) = switched {
        return Some(format!("cannot switch to user {uid}: {e} (needs CHOWN, SETUID, SETGID)"));
    }
    if keep_net_admin {
        unsafe { libc::prctl(libc::PR_SET_KEEPCAPS, 0, 0, 0, 0) };
        if let Err(e) = set_caps(1 << CAP_NET_ADMIN).or_else(|_| set_caps(0)) {
            // Still holding SETUID/SETGID/CHOWN as user {uid} would let it become root again.
            log::error!("cannot drop capabilities after switching to user {uid}: {e}; stopping");
            std::process::exit(1);
        }
    }
    log::info!("running as user {uid}");
    None
}

fn chown_tree(path: &Path, uid: u32, gid: u32) -> std::io::Result<()> {
    std::os::unix::fs::lchown(path, Some(uid), Some(gid))?;
    if path.is_dir() && !path.is_symlink() {
        for entry in std::fs::read_dir(path)? {
            chown_tree(&entry?.path(), uid, gid)?;
        }
    }
    Ok(())
}

#[repr(C)]
struct CapHeader {
    version: u32,
    pid: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CapData {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

const CAP_V3: u32 = 0x2008_0522;

fn caps() -> std::io::Result<CapData> {
    let mut hdr = CapHeader { version: CAP_V3, pid: 0 };
    let mut data = [CapData::default(); 2];
    let r = unsafe { libc::syscall(libc::SYS_capget, &mut hdr as *mut CapHeader, data.as_mut_ptr()) };
    if r == 0 {
        Ok(data[0])
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// Set effective and permitted to `mask` (lower 32 capabilities); nothing above.
fn set_caps(mask: u32) -> std::io::Result<()> {
    let mut hdr = CapHeader { version: CAP_V3, pid: 0 };
    let data = [CapData { effective: mask, permitted: mask, inheritable: 0 }, CapData::default()];
    let r = unsafe { libc::syscall(libc::SYS_capset, &mut hdr as *mut CapHeader, data.as_ptr()) };
    if r == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
