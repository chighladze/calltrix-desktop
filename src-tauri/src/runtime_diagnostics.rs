//! Local launch observations. An unfinished launch does not prove a crash.
use crate::models::StartupRecoveryNotice;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
};

/// Hash the executable once on the blocking history worker. This identifies
/// locally modified and packaged binaries even when they share a version.
pub(crate) fn binary_build_id() -> Option<&'static str> {
    static ID: OnceLock<Option<String>> = OnceLock::new();
    ID.get_or_init(|| {
        let mut file = File::open(std::env::current_exe().ok()?).ok()?;
        let mut digest = Sha256::new();
        std::io::copy(&mut file, &mut digest).ok()?;
        Some(format!("{:x}", digest.finalize()))
    })
    .as_deref()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum PreviousRun {
    FirstLaunch,
    Completed,
    Interrupted,
    Unreadable,
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Marker {
    launch: uuid::Uuid,
}
pub(crate) struct RuntimeDiagnostics {
    directory: PathBuf,
    launch: uuid::Uuid,
    previous: PreviousRun,
    start_written: bool,
    shutdown_finished: AtomicBool,
    panic_observed: AtomicBool,
}
fn read_marker(path: &Path) -> Result<Marker, std::io::Error> {
    let mut bytes = Vec::new();
    File::open(path)?.take(513).read_to_end(&mut bytes)?;
    if bytes.len() > 512 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let marker: Marker =
        serde_json::from_slice(&bytes).map_err(|_| std::io::ErrorKind::InvalidData)?;
    if marker.launch.get_version_num() != 4 {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    Ok(marker)
}
fn write_marker(path: &Path, launch: uuid::Uuid) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(&Marker { launch })?;
    let parent = path.parent().ok_or(std::io::ErrorKind::InvalidInput)?;
    let temporary = parent.join(format!(".runtime-{}.tmp", uuid::Uuid::new_v4()));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        // Replace the directory entry, rather than opening the target after a
        // symlink check. A concurrent replacement cannot redirect the write.
        std::fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    result
}
fn previous(directory: &Path) -> PreviousRun {
    match read_marker(&directory.join("runtime-start.json")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => PreviousRun::FirstLaunch,
        Err(_) => PreviousRun::Unreadable,
        Ok(start) => match read_marker(&directory.join("runtime-complete.json")) {
            Ok(end) if end.launch == start.launch => PreviousRun::Completed,
            _ => PreviousRun::Interrupted,
        },
    }
}
impl RuntimeDiagnostics {
    pub(crate) fn launch_id(&self) -> uuid::Uuid {
        self.launch
    }
    pub(crate) fn start(directory: &Path) -> Arc<Self> {
        let previous = previous(directory);
        let launch = uuid::Uuid::new_v4();
        let start_written = write_marker(&directory.join("runtime-start.json"), launch).is_ok();
        Arc::new(Self {
            directory: directory.into(),
            launch,
            previous,
            start_written,
            shutdown_finished: AtomicBool::new(false),
            panic_observed: AtomicBool::new(false),
        })
    }
    pub(crate) fn install_panic_hook(self: &Arc<Self>) {
        let runtime = Arc::clone(self);
        // Never format panic payloads, paths or stacks; even a media-thread panic
        // performs only an atomic store here, with no allocation, logging or I/O.
        std::panic::set_hook(Box::new(move |_| {
            runtime.panic_observed.store(true, Ordering::Release);
        }));
    }
    pub(crate) fn startup_notice(&self) -> Option<StartupRecoveryNotice> {
        (matches!(self.previous,PreviousRun::Interrupted|PreviousRun::Unreadable)||!self.start_written).then(||StartupRecoveryNotice{
            kind:"runtime".into(),severity:"warning".into(),
            message:"The previous session may not have completed normally. This does not prove a crash.".into(),
            action:"Review call state and audio devices before continuing.".into(),
        })
    }
    pub(crate) fn finish_shutdown(&self) {
        self.shutdown_finished.store(true, Ordering::Release);
    }
    pub(crate) fn complete_exit(&self) {
        if self.start_written
            && self.shutdown_finished.load(Ordering::Acquire)
            && !self.panic_observed.load(Ordering::Acquire)
            && read_marker(&self.directory.join("runtime-start.json"))
                .is_ok_and(|m| m.launch == self.launch)
        {
            let _ = write_marker(&self.directory.join("runtime-complete.json"), self.launch);
        }
    }
    pub(crate) fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({"previousRun":self.previous,"launchId":self.launch,"panicObserved":self.panic_observed.load(Ordering::Acquire),"journalAvailable":self.start_written})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn marker_replacement_does_not_write_through_an_existing_hard_link() {
        let dir = std::env::temp_dir().join(format!("calltrix-marker-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let victim = dir.join("victim.txt");
        let marker = dir.join("runtime-start.json");
        std::fs::write(&victim, b"sentinel").unwrap();
        std::fs::hard_link(&victim, &marker).unwrap();
        let launch = uuid::Uuid::new_v4();
        write_marker(&marker, launch).unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"sentinel");
        assert_eq!(read_marker(&marker).unwrap().launch, launch);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_finished_shutdown_and_matching_exit_mark_the_launch_complete() {
        let dir = std::env::temp_dir().join(format!("calltrix-runtime-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let first = RuntimeDiagnostics::start(&dir);
        assert_eq!(first.previous, PreviousRun::FirstLaunch);
        first.complete_exit();
        assert_eq!(previous(&dir), PreviousRun::Interrupted);
        first.finish_shutdown();
        first.complete_exit();
        assert_eq!(previous(&dir), PreviousRun::Completed);
        let second = RuntimeDiagnostics::start(&dir);
        first.complete_exit();
        assert_eq!(previous(&dir), PreviousRun::Interrupted);
        second.finish_shutdown();
        second.panic_observed.store(true, Ordering::Release);
        second.complete_exit();
        assert_eq!(previous(&dir), PreviousRun::Interrupted);
        std::fs::write(dir.join("runtime-start.json"), vec![b'x'; 513]).unwrap();
        assert_eq!(previous(&dir), PreviousRun::Unreadable);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
