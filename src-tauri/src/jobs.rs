//! Background job queue. Every long operation (extract, create, add, delete,
//! test) runs on its own thread and reports progress to the UI through the
//! `job` event, so the window never freezes and jobs can run side by side.

use crate::engine::model::{CancelToken, EngineError, EngineResult, Progress};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub struct Jobs {
    next: AtomicU64,
    tokens: Mutex<HashMap<u64, CancelToken>>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobEvent {
    pub id: u64,
    pub kind: String,
    pub title: String,
    /// `running`, `done`, `failed` or `cancelled`.
    pub state: String,
    pub percent: f32,
    /// Bytes handled so far, when known.
    pub bytes: Option<u64>,
    pub current: Option<String>,
    pub error: Option<String>,
    pub error_kind: Option<String>,
    /// Where the result went (a folder or an archive path), for "Open folder".
    pub output: Option<String>,
    /// Archive the job changed, so the UI can reload it.
    pub archive: Option<String>,
    /// Extra data some jobs return (scan report, checksums, benchmark…).
    pub result: Option<serde_json::Value>,
    /// The job worked, but the user should know this (an incomplete archive).
    pub warning: Option<String>,
}

/// What a finished job hands back.
#[derive(Default)]
pub struct JobDone {
    /// Overrides the job's output path when it is only known at the end.
    pub output: Option<String>,
    pub result: Option<serde_json::Value>,
    pub warning: Option<String>,
}

impl From<()> for JobDone {
    fn from(_: ()) -> Self {
        JobDone::default()
    }
}

impl Jobs {
    pub fn cancel(&self, id: u64) {
        if let Some(t) = self.tokens.lock().expect("jobs poisoned").get(&id) {
            t.cancel();
        }
    }

    pub fn cancel_all(&self) {
        for t in self.tokens.lock().expect("jobs poisoned").values() {
            t.cancel();
        }
    }
}

pub struct JobSpec {
    pub kind: &'static str,
    pub title: String,
    pub output: Option<String>,
    pub archive: Option<String>,
}

pub fn spawn<F, R>(app: &AppHandle, spec: JobSpec, work: F) -> u64
where
    F: FnOnce(&CancelToken, &mut dyn FnMut(Progress)) -> EngineResult<R> + Send + 'static,
    R: Into<JobDone>,
{
    let jobs = app.state::<Jobs>();
    let id = jobs.next.fetch_add(1, Ordering::SeqCst) + 1;
    let token = CancelToken::default();
    jobs.tokens.lock().expect("jobs poisoned").insert(id, token.clone());

    let base = JobEvent {
        id,
        kind: spec.kind.to_string(),
        title: spec.title,
        state: "running".into(),
        percent: 0.0,
        bytes: None,
        current: None,
        error: None,
        error_kind: None,
        output: spec.output,
        archive: spec.archive,
        result: None,
        warning: None,
    };
    let _ = app.emit("job", &base);

    let app = app.clone();
    std::thread::spawn(move || {
        let mut last_emit = Instant::now() - Duration::from_secs(1);
        let mut last = base.clone();
        let result = {
            let mut report = |p: Progress| {
                last.percent = p.percent;
                last.bytes = p.bytes;
                if p.current.is_some() {
                    last.current = p.current;
                }
                if last_emit.elapsed() >= Duration::from_millis(80) {
                    last_emit = Instant::now();
                    let _ = app.emit("job", &last);
                }
            };
            work(&token, &mut report)
        };
        let mut done = last;
        match result {
            Ok(r) => {
                let r: JobDone = r.into();
                done.state = "done".into();
                done.percent = 100.0;
                if r.output.is_some() {
                    done.output = r.output;
                }
                done.result = r.result;
                done.warning = r.warning;
            }
            Err(EngineError::Cancelled) => done.state = "cancelled".into(),
            Err(e) => {
                done.state = "failed".into();
                done.error_kind = Some(e.kind().into());
                done.error = Some(e.to_string());
            }
        }
        done.current = None;
        let _ = app.emit("job", &done);
        app.state::<Jobs>().tokens.lock().expect("jobs poisoned").remove(&id);
    });
    id
}
