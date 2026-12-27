//! A test double for [`Backend`](crate::backend::Backend).
//!
//! It records what the service asked for and can fail or block deliberately,
//! so the service's ordering and cleanup can be tested without libtorrent.

use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

use crate::backend::{Backend, BackendAddRequest, BackendEvent, BackendStatus};
use crate::{
    AddInput, AdvancedOptions, EngineError, EngineFuture, FileEntry, Peer, SessionLimits, TaskId,
    TorrentKey, TorrentLimits, Tracker,
};

#[derive(Clone)]
pub(crate) enum AddBehaviour {
    Ok,
    Fail(String),
    /// Signals `started`, waits for `gate`, then succeeds.
    Blocked {
        started: std::sync::Arc<Notify>,
        gate: std::sync::Arc<Notify>,
    },
}

#[derive(Clone)]
pub(crate) enum MoveBehaviour {
    /// Emits `StorageMoved` from inside the call, like a fast rename.
    Succeed,
    /// Emits `StorageMovedFailed`; the call itself is accepted.
    Fail(String),
    /// The engine refuses the move outright, before any alert.
    Reject(String),
    /// No alert until the test emits one with `emit`.
    Manual,
}

pub(crate) struct FakeBackend {
    key: TorrentKey,
    add_behaviour: Mutex<AddBehaviour>,
    calls: Mutex<Vec<&'static str>>,
    files: Mutex<Vec<FileEntry>>,
    status: Mutex<Option<BackendStatus>>,
    limits: Mutex<SessionLimits>,
    ip_filter: Mutex<Vec<(IpAddr, IpAddr)>>,
    selection: Mutex<Vec<u32>>,
    advanced: Mutex<AdvancedOptions>,
    torrent_limits: Mutex<TorrentLimits>,
    trackers: Mutex<Vec<Tracker>>,
    last_add: Mutex<Option<BackendAddRequest>>,
    remove_flags: Mutex<Vec<bool>>,
    move_behaviour: Mutex<MoveBehaviour>,
    last_move: Mutex<Option<String>>,
    sink: Mutex<Option<UnboundedSender<BackendEvent>>>,
    status_event: Mutex<Option<BackendEvent>>,
    shutdown: AtomicBool,
}

impl FakeBackend {
    pub(crate) fn new(key: TorrentKey) -> FakeBackend {
        FakeBackend {
            key,
            add_behaviour: Mutex::new(AddBehaviour::Ok),
            calls: Mutex::new(Vec::new()),
            files: Mutex::new(Vec::new()),
            status: Mutex::new(None),
            limits: Mutex::new(SessionLimits::unlimited()),
            ip_filter: Mutex::new(Vec::new()),
            selection: Mutex::new(Vec::new()),
            advanced: Mutex::new(AdvancedOptions::default()),
            torrent_limits: Mutex::new(TorrentLimits::default()),
            trackers: Mutex::new(Vec::new()),
            last_add: Mutex::new(None),
            remove_flags: Mutex::new(Vec::new()),
            move_behaviour: Mutex::new(MoveBehaviour::Succeed),
            last_move: Mutex::new(None),
            sink: Mutex::new(None),
            status_event: Mutex::new(None),
            shutdown: AtomicBool::new(false),
        }
    }

    pub(crate) fn set_add_behaviour(&self, behaviour: AddBehaviour) {
        *self.add_behaviour.lock().expect("fake lock") = behaviour;
    }

    pub(crate) fn set_files(&self, files: Vec<FileEntry>) {
        *self.files.lock().expect("fake lock") = files;
    }

    pub(crate) fn set_status(&self, status: Option<BackendStatus>) {
        *self.status.lock().expect("fake lock") = status;
    }

    pub(crate) fn limits(&self) -> SessionLimits {
        *self.limits.lock().expect("fake lock")
    }

    pub(crate) fn ip_filter(&self) -> Vec<(IpAddr, IpAddr)> {
        self.ip_filter.lock().expect("fake lock").clone()
    }

    pub(crate) fn selection(&self) -> Vec<u32> {
        self.selection.lock().expect("fake lock").clone()
    }

    pub(crate) fn advanced(&self) -> AdvancedOptions {
        *self.advanced.lock().expect("fake lock")
    }

    pub(crate) fn torrent_limits(&self) -> TorrentLimits {
        *self.torrent_limits.lock().expect("fake lock")
    }

    pub(crate) fn set_source_trackers(&self, trackers: Vec<Tracker>) {
        *self.trackers.lock().expect("fake lock") = trackers;
    }

    pub(crate) fn trackers(&self) -> Vec<Tracker> {
        self.trackers.lock().expect("fake lock").clone()
    }

    pub(crate) fn last_add_request(&self) -> Option<BackendAddRequest> {
        self.last_add.lock().expect("fake lock").clone()
    }

    pub(crate) fn remove_flags(&self) -> Vec<bool> {
        self.remove_flags.lock().expect("fake lock").clone()
    }

    pub(crate) fn set_move_behaviour(&self, behaviour: MoveBehaviour) {
        *self.move_behaviour.lock().expect("fake lock") = behaviour;
    }

    pub(crate) fn last_move(&self) -> Option<String> {
        self.last_move.lock().expect("fake lock").clone()
    }

    pub(crate) fn is_shutdown(&self) -> bool {
        self.shutdown.load(Ordering::SeqCst)
    }

    pub(crate) fn clear_calls(&self) {
        self.calls.lock().expect("fake lock").clear();
    }

    pub(crate) fn count_calls(&self, name: &str) -> usize {
        self.calls
            .lock()
            .expect("fake lock")
            .iter()
            .filter(|call| **call == name)
            .count()
    }

    /// Pretends the engine raised a notification.
    pub(crate) fn emit(&self, event: BackendEvent) {
        let sink = self.sink.lock().expect("fake lock");
        if let Some(sink) = sink.as_ref() {
            let _ = sink.send(event);
        }
    }

    /// Publishes `event` from inside the next `status` call, which is how a
    /// notification lands in the middle of a snapshot.
    pub(crate) fn emit_on_next_status(&self, event: BackendEvent) {
        *self.status_event.lock().expect("fake lock") = Some(event);
    }

    fn record(&self, name: &'static str) {
        self.calls.lock().expect("fake lock").push(name);
    }
}

impl Backend for FakeBackend {
    fn set_event_sink(&self, sink: UnboundedSender<BackendEvent>) {
        self.record("set_event_sink");
        *self.sink.lock().expect("fake lock") = Some(sink);
    }

    fn identify(&self, _input: &AddInput) -> Result<TorrentKey, EngineError> {
        Ok(self.key)
    }

    fn trackers(&self, _input: &AddInput) -> Result<Vec<Tracker>, EngineError> {
        self.record("trackers");
        Ok(self.trackers.lock().expect("fake lock").clone())
    }

    fn add(&self, _task_id: TaskId, request: BackendAddRequest) -> EngineFuture<'_, ()> {
        self.record("add");
        *self.last_add.lock().expect("fake lock") = Some(request);
        let behaviour = self.add_behaviour.lock().expect("fake lock").clone();
        Box::pin(async move {
            match behaviour {
                AddBehaviour::Ok => Ok(()),
                AddBehaviour::Fail(message) => Err(EngineError::Engine { message }),
                AddBehaviour::Blocked { started, gate } => {
                    started.notify_one();
                    gate.notified().await;
                    Ok(())
                }
            }
        })
    }

    fn cancel_add<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        self.record("cancel_add");
        Box::pin(async { Ok(()) })
    }

    fn pause<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        self.record("pause");
        Box::pin(async { Ok(()) })
    }

    fn resume<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        self.record("resume");
        Box::pin(async { Ok(()) })
    }

    fn recheck<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        self.record("recheck");
        Box::pin(async { Ok(()) })
    }

    fn reannounce<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        self.record("reannounce");
        Box::pin(async { Ok(()) })
    }

    fn move_storage<'a>(
        &'a self,
        task_id: &'a TaskId,
        new_dir: String,
        relocate: bool,
    ) -> EngineFuture<'a, ()> {
        self.record(if relocate {
            "relocate_storage"
        } else {
            "move_storage"
        });
        *self.last_move.lock().expect("fake lock") = Some(new_dir.clone());
        let behaviour = self.move_behaviour.lock().expect("fake lock").clone();
        let task_id = task_id.clone();
        match behaviour {
            MoveBehaviour::Succeed => {
                self.emit(BackendEvent::StorageMoved {
                    task_id,
                    save_path: new_dir,
                });
                Box::pin(async { Ok(()) })
            }
            MoveBehaviour::Fail(message) => {
                self.emit(BackendEvent::StorageMovedFailed { task_id, message });
                Box::pin(async { Ok(()) })
            }
            MoveBehaviour::Reject(message) => {
                Box::pin(async move { Err(EngineError::Engine { message }) })
            }
            MoveBehaviour::Manual => Box::pin(async { Ok(()) }),
        }
    }

    fn set_file_priorities<'a>(
        &'a self,
        _task_id: &'a TaskId,
        priorities: Vec<crate::FilePriority>,
    ) -> EngineFuture<'a, ()> {
        self.record("set_file_priorities");
        let mut files = self.files.lock().unwrap();
        for change in priorities {
            if let Some(file) = files.iter_mut().find(|file| file.index == change.index) {
                file.priority = change.priority;
                file.selected = change.priority != 0;
            }
        }
        Box::pin(async { Ok(()) })
    }

    fn info_section<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, Vec<u8>> {
        self.record("info_section");
        Box::pin(async { Ok(b"d4:name4:fake6:lengthi10ee".to_vec()) })
    }

    fn remove<'a>(&'a self, _task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()> {
        self.record("remove");
        self.remove_flags
            .lock()
            .expect("fake lock")
            .push(delete_data);
        Box::pin(async { Ok(()) })
    }

    fn files<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>> {
        self.record("files");
        let files = self.files.lock().expect("fake lock").clone();
        Box::pin(async move { Ok(files) })
    }

    fn peers<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, Vec<Peer>> {
        self.record("peers");
        Box::pin(async { Ok(Vec::new()) })
    }

    fn set_selection<'a>(
        &'a self,
        _task_id: &'a TaskId,
        selected: Vec<u32>,
    ) -> EngineFuture<'a, ()> {
        self.record("set_selection");
        *self.selection.lock().expect("fake lock") = selected;
        Box::pin(async { Ok(()) })
    }

    fn set_advanced<'a>(
        &'a self,
        _task_id: &'a TaskId,
        advanced: AdvancedOptions,
    ) -> EngineFuture<'a, ()> {
        self.record("set_advanced");
        *self.advanced.lock().expect("fake lock") = advanced;
        Box::pin(async { Ok(()) })
    }

    fn set_torrent_limits<'a>(
        &'a self,
        _task_id: &'a TaskId,
        limits: TorrentLimits,
    ) -> EngineFuture<'a, ()> {
        self.record("set_torrent_limits");
        *self.torrent_limits.lock().expect("fake lock") = limits;
        Box::pin(async { Ok(()) })
    }

    fn set_trackers<'a>(
        &'a self,
        _task_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()> {
        self.record("set_trackers");
        *self.trackers.lock().expect("fake lock") = trackers;
        Box::pin(async { Ok(()) })
    }

    fn status<'a>(&'a self, _task_id: &'a TaskId) -> EngineFuture<'a, Option<BackendStatus>> {
        self.record("status");
        let pending = self.status_event.lock().expect("fake lock").take();
        if let Some(event) = pending {
            self.emit(event);
        }
        let status = self.status.lock().expect("fake lock").clone();
        Box::pin(async move { Ok(status) })
    }

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()> {
        self.record("set_session_limits");
        *self.limits.lock().expect("fake lock") = limits;
        Box::pin(async { Ok(()) })
    }

    fn set_ip_filter(&self, ranges: Vec<(IpAddr, IpAddr)>) -> EngineFuture<'_, ()> {
        self.record("set_ip_filter");
        *self.ip_filter.lock().expect("fake lock") = ranges;
        Box::pin(async { Ok(()) })
    }

    fn shutdown(&self) -> EngineFuture<'_, ()> {
        self.record("shutdown");
        self.shutdown.store(true, Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }
}
