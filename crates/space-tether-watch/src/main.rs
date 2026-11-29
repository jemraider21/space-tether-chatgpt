use anyhow::{Result, ensure};
use space_tether_common::{
    atomic_write,
    watch::{self, Report, State},
};
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Read},
    os::unix::{
        fs::{FileTypeExt, PermissionsExt},
        net::UnixListener,
    },
    time::Duration,
};
fn main() -> Result<()> {
    let socket = watch::socket()?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(socket.with_extension("lock"))?;
    lock.try_lock()?;
    if let Ok(metadata) = fs::symlink_metadata(&socket) {
        ensure!(metadata.file_type().is_socket(), "Socket path occupied");
        fs::remove_file(&socket)?;
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    let snapshot = socket.with_extension("json");
    atomic_write(&snapshot, b"{}")?;
    std::thread::spawn(move || {
        let mut sessions = BTreeMap::new();
        for stream in listener.incoming().flatten() {
            if stream
                .set_read_timeout(Some(Duration::from_secs(1)))
                .is_err()
            {
                continue;
            }
            let mut reader = BufReader::new(stream);
            loop {
                let mut line = String::new();
                let read = Read::by_ref(&mut reader).take(4097).read_line(&mut line);
                if !matches!(read, Ok(1..=4096)) || !line.ends_with('\n') {
                    break;
                }
                let Ok(r) = serde_json::from_str::<Report>(&line) else {
                    continue;
                };
                if r.validate().is_err() {
                    continue;
                }
                if r.state == State::Done {
                    sessions.remove(&r.session);
                } else {
                    sessions.insert(r.session.clone(), r);
                }
                if let Err(e) = atomic_write(&snapshot, &serde_json::to_vec(&sessions).unwrap()) {
                    eprintln!("{e}");
                }
            }
        }
    });
    space_tether_applet::run::<true>()?;
    Ok(())
}
