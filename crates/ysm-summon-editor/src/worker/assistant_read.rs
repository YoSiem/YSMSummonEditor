//! Read-only requests made by a live assistant turn on the editor's database worker.
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use super::Command;
use ysm_data::SummonRepository;

type Repository<'a> = Result<&'a mut (dyn SummonRepository + 'static), String>;
pub struct AssistantRead(Box<dyn Fn(Repository<'_>) + Send>);

impl AssistantRead {
    pub(super) fn finish(&self, repository: Repository<'_>) {
        (self.0)(repository);
    }
}

#[derive(Clone)]
pub struct AssistantReader {
    pub(super) commands: Sender<Command>,
    pub(super) connection: Arc<AtomicU64>,
    pub(super) generation: u64,
    pub(super) cancel: Option<Arc<AtomicBool>>,
}

impl AssistantReader {
    pub fn cancellable(mut self, cancel: Arc<AtomicBool>) -> Self {
        self.cancel = Some(cancel);
        self
    }

    /// Only called from the chat thread. The closure is application code, never generated code.
    pub fn query<T: Send + 'static>(
        &self,
        read: impl Fn(&mut dyn SummonRepository) -> ysm_data::Result<T> + Send + 'static,
    ) -> Result<T, String> {
        let (tx, rx) = channel();
        let cancelled = self.cancel.clone();
        let connection = Arc::clone(&self.connection);
        let generation = self.generation;
        let job = AssistantRead(Box::new(move |repository| {
            let result = if cancelled.as_ref().is_some_and(|c| c.load(Ordering::Acquire)) {
                Err("Cancelled.".into())
            } else if connection.load(Ordering::Acquire) != generation {
                Err("The editor connection changed. Start a new request.".into())
            } else {
                repository.and_then(|repo| {
                    read(repo).map_err(|e| match e {
                        ysm_data::DataError::Invalid(reason) | ysm_data::DataError::NotFound(reason) => reason,
                        _ => "The editor could not read the requested game records.".into(),
                    })
                })
            };
            let _ = tx.send(result);
        }));
        self.commands.send(Command::AssistantRead(job)).map_err(|_| "The database worker stopped.")?;
        let deadline = std::time::Instant::now() + Duration::from_secs(40);
        loop {
            if self.cancel.as_ref().is_some_and(|c| c.load(Ordering::Acquire)) {
                return Err("Cancelled.".into());
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(result) => return result,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) if std::time::Instant::now() < deadline => continue,
                Err(_) => return Err("The game data lookup did not finish.".into()),
            }
        }
    }
}
