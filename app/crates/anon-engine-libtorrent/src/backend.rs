//! The public backend: a handle to the session actor.
//!
//! Every call sends a command and awaits a reply. `Backend::status` is
//! asynchronous because the answer lives on the session thread; nothing here
//! blocks on libtorrent.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use anon_engine_core::{
    AddInput, Backend, BackendAddRequest, BackendStatus, EngineError, EngineFuture, FileEntry,
    SessionLimits, TaskId, TorrentKey,
};
use rbtorrent::AddTorrentParams;
use tokio::sync::{mpsc, oneshot};

use crate::actor::{self, Command};
use crate::config::SessionConfig;
use crate::mapping::{key_from_params, map_engine_error};

pub struct LibtorrentBackend {
    commands: mpsc::UnboundedSender<Command>,
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    closed: AtomicBool,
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
                commands,
                thread: Mutex::new(Some(thread)),
                closed: AtomicBool::new(false),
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

    async fn roundtrip<T>(
        &self,
        command: impl FnOnce(oneshot::Sender<Result<T, EngineError>>) -> Command,
    ) -> Result<T, EngineError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(EngineError::Shutdown);
        }
        let (reply, response) = oneshot::channel();
        self.commands
            .send(command(reply))
            .map_err(|_| EngineError::Shutdown)?;
        match response.await {
            Ok(result) => result,
            Err(_) => Err(EngineError::Shutdown),
        }
    }
}

impl Backend for LibtorrentBackend {
    fn identify(&self, input: &AddInput) -> Result<TorrentKey, EngineError> {
        match input {
            AddInput::Magnet(uri) => {
                let params = AddTorrentParams::from_magnet_uri(uri).map_err(map_engine_error)?;
                key_from_params(&params)
            }
            AddInput::TorrentFile(path) => {
                let params = AddTorrentParams::from_torrent_file(path.as_path())
                    .map_err(map_engine_error)?;
                key_from_params(&params)
            }
        }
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

    fn status<'a>(&'a self, task_id: &'a TaskId) -> EngineFuture<'a, Option<BackendStatus>> {
        let task_id = task_id.clone();
        Box::pin(self.roundtrip(move |reply| Command::Status { task_id, reply }))
    }

    fn set_session_limits(&self, limits: SessionLimits) -> EngineFuture<'_, ()> {
        Box::pin(self.roundtrip(move |reply| Command::SetSessionLimits { limits, reply }))
    }

    fn shutdown(&self) -> EngineFuture<'_, ()> {
        Box::pin(async move {
            if self.closed.swap(true, Ordering::SeqCst) {
                return Ok(());
            }
            let (reply, response) = oneshot::channel();
            self.commands
                .send(Command::Shutdown { reply })
                .map_err(|_| EngineError::Shutdown)?;
            match response.await {
                Ok(result) => result?,
                Err(_) => return Err(EngineError::Shutdown),
            }
            let thread = self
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

impl Drop for LibtorrentBackend {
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
