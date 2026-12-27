//! The public backend: a handle to the session actor.
//!
//! Every call sends a command and awaits a reply. `Backend::status` is
//! asynchronous because the answer lives on the session thread; nothing here
//! blocks on libtorrent.
//!
//! The backend is cheap to clone so a caller can keep a probe (for the listen
//! port or a diagnostic peer connection) while the engine service owns
//! another handle. The session thread stops when the last clone is dropped.

use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use anon_engine_core::{
    AddInput, AdvancedOptions, Backend, BackendAddRequest, BackendEvent, BackendStatus,
    EngineError, EngineFuture, FileEntry, Peer, SessionLimits, TaskId, TorrentKey, TorrentLimits,
    Tracker,
};
use rbtorrent::AddTorrentParams;
use tokio::sync::mpsc::{self, UnboundedSender};
use tokio::sync::oneshot;

use crate::actor::{self, Command};
use crate::config::SessionConfig;
use crate::mapping::{key_from_params, map_engine_error};

fn params_from_input(input: &AddInput) -> Result<AddTorrentParams, EngineError> {
    match input {
        AddInput::Magnet(uri) => AddTorrentParams::from_magnet_uri(uri).map_err(map_engine_error),
        AddInput::TorrentFile(path) => {
            AddTorrentParams::from_torrent_file(path.as_path()).map_err(map_engine_error)
        }
    }
}

pub struct LibtorrentBackend {
    inner: Arc<Inner>,
}

struct Inner {
    commands: mpsc::UnboundedSender<Command>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    closed: AtomicBool,
}

impl Clone for LibtorrentBackend {
    fn clone(&self) -> LibtorrentBackend {
        LibtorrentBackend {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl LibtorrentBackend {
    /// Starts the session thread and waits until the session exists. A failure
    /// here is reported, never hidden behind a backend that cannot work.
    pub fn start(config: SessionConfig) -> Result<LibtorrentBackend, EngineError> {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (startup_tx, startup_rx) = std::sync::mpsc::channel();
        let thread =
            actor::spawn(config, receiver, startup_tx).map_err(|error| EngineError::Internal {
                message: format!("could not start the session thread: {error}"),
            })?;
        match startup_rx.recv() {
            Ok(Ok(())) => Ok(LibtorrentBackend {
                inner: Arc::new(Inner {
                    commands,
                    thread: Mutex::new(Some(thread)),
                    closed: AtomicBool::new(false),
                }),
            }),
            Ok(Err(message)) => {
                let _ = thread.join();
                Err(EngineError::Engine { message })
            }
            Err(_) => Err(EngineError::Internal {
                message: "the session thread stopped during startup".to_owned(),
            }),
        }
    }

    /// The TCP port the session listens on, or `0` while it is not listening.
    ///
    /// Adapter-level helper: it is not part of the engine contract, but a
    /// caller that connects peers directly (tests, diagnostics) needs it.
    pub async fn listen_port(&self) -> Result<u16, EngineError> {
        self.roundtrip(|reply| Command::ListenPort { reply }).await
    }

    /// Asks the engine to connect to a specific peer. Adapter-level helper for
    /// tests and diagnostics; production peer discovery is the engine's job.
    pub async fn connect_peer(
        &self,
        task_id: &TaskId,
        addr: SocketAddr,
    ) -> Result<(), EngineError> {
        let task_id = task_id.clone();
        self.roundtrip(move |reply| Command::ConnectPeer {
            task_id,
            addr,
            reply,
        })
        .await
    }

    async fn roundtrip<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, EngineError>>) -> Command,
    ) -> Result<T, EngineError> {
        if self.inner.closed.load(Ordering::SeqCst) {
            return Err(EngineError::Shutdown);
        }
        let (reply, response) = oneshot::channel();
        self.inner
            .commands
            .send(command(reply))
            .map_err(|_| EngineError::Shutdown)?;
        match response.await {
            Ok(result) => result,
            Err(_) => Err(EngineError::Shutdown),
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.closed.store(true, Ordering::SeqCst);
        let (reply, _response) = oneshot::channel();
        let _ = self.commands.send(Command::Shutdown { reply });
        let thread = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

impl Backend for LibtorrentBackend {
    fn set_event_sink(&self, sink: UnboundedSender<BackendEvent>) {
        let _ = self.inner.commands.send(Command::SetEventSink { sink });
    }

    fn identify(&self, input: &AddInput) -> Result<TorrentKey, EngineError> {
        let params = params_from_input(input)?;
        key_from_params(&params)
    }

    fn trackers(&self, input: &AddInput) -> Result<Vec<Tracker>, EngineError> {
        let params = params_from_input(input)?;
        Ok(params
            .trackers()
            .map(|(url, tier)| {
                Tracker::new(url.into_owned(), tier.clamp(0, i32::from(u8::MAX)) as u8)
            })
            .collect())
    }

    fn add(&self, task_id: TaskId, request: BackendAddRequest) -> EngineFuture<'_, ()> {
        Box::pin(self.roundtrip(move |reply| Command::Add {
            task_id,
            request,
            reply,
        }))
    }

    fn cancel_add<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::CancelAdd { task_id, reply }))
    }

    fn pause<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Pause { task_id, reply }))
    }

    fn resume<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Resume { task_id, reply }))
    }

    fn recheck<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Recheck { task_id, reply }))
    }

    fn reannounce<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Reannounce { task_id, reply }))
    }

    fn move_storage<'a>(
        &'a self,
        task_id: &'a TaskId,
        new_dir: String,
        relocate: bool,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::MoveStorage {
            task_id,
            new_dir,
            relocate,
            reply,
        }))
    }

    fn set_file_priorities<'a>(
        &'a self,
        task_id: &'a TaskId,
        priorities: Vec<anon_engine_core::FilePriority>,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::SetFilePriorities {
            task_id,
            priorities,
            reply,
        }))
    }

    fn info_section<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<u8>> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::InfoSection { task_id, reply }))
    }

    fn remove<'a>(&'a self, task_id: &'a TaskId, delete_data: bool) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Remove {
            task_id,
            delete_data,
            reply,
        }))
    }

    fn files<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<FileEntry>> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Files { task_id, reply }))
    }

    fn peers<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Vec<Peer>> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Peers { task_id, reply }))
    }

    fn set_selection<'a>(
        &'a self,
        task_id: &'a TaskId,
        selected: Vec<u32>,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::SetSelection {
            task_id,
            selected,
            reply,
        }))
    }

    fn set_advanced<'a>(
        &'a self,
        task_id: &'a TaskId,
        advanced: AdvancedOptions,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::SetAdvanced {
            task_id,
            advanced,
            reply,
        }))
    }

    fn set_torrent_limits<'a>(
        &'a self,
        task_id: &'a TaskId,
        limits: TorrentLimits,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::SetTorrentLimits {
            task_id,
            limits,
            reply,
        }))
    }

    fn set_trackers<'a>(
        &'a self,
        task_id: &'a TaskId,
        trackers: Vec<Tracker>,
    ) -> EngineFuture<'a, ()> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::SetTrackers {
            task_id,
            trackers,
            reply,
        }))
    }

    fn status<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Option<BackendStatus>> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Status { task_id, reply }))
    }

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()> {
        Box::pin(self.roundtrip(move |reply| Command::SetSessionLimits { limits, reply }))
    }

    fn set_ip_filter(&self, ranges: Vec<(IpAddr, IpAddr)>) -> EngineFuture<'_, ()> {
        Box::pin(self.roundtrip(move |reply| Command::SetIpFilter { ranges, reply }))
    }

    fn shutdown(&self) -> EngineFuture<'_, ()> {
        Box::pin(async move {
            if self.inner.closed.swap(true, Ordering::SeqCst) {
                return Ok(());
            }
            let (reply, response) = oneshot::channel();
            self.inner
                .commands
                .send(Command::Shutdown { reply })
                .map_err(|_| EngineError::Shutdown)?;
            match response.await {
                Ok(result) => result?,
                Err(_) => return Err(EngineError::Shutdown),
            }
            let thread = self
                .inner
                .thread
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
            if let Some(thread) = thread {
                let _ = tokio::task::spawn_blocking(move || thread.join()).await;
            }
            Ok(())
        })
    }
}
