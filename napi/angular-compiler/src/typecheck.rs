//! Spike: type checking a tsconfig with in-memory files on top, in the binding.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, Once, PoisonError};

use napi::bindgen_prelude::{AsyncTask, Error, Result};
use napi::{Env, Task};
use napi_derive::napi;
use oxc_angular_typecheck::{Overlay, Session, Settings, configure, translate};

#[napi(object)]
pub struct TypeCheckDiagnostic {
    pub code: i32,
    pub category: i32,
    pub file: Option<String>,
    /// The id of the type-check block (`tcb1`), when the diagnostic is about a template.
    pub tcb: Option<String>,
    pub start: Option<u32>,
    pub end: Option<u32>,
    pub message: String,
}

/// A program that stays loaded between checks. Checks run on a thread of the libuv pool, one at a time.
#[napi]
pub struct TypeCheckSession(Arc<Mutex<Session>>);

pub struct CheckTask {
    session: Arc<Mutex<Session>>,
    changed: Vec<String>,
}

impl Task for CheckTask {
    type Output = Vec<TypeCheckDiagnostic>;
    type JsValue = Vec<TypeCheckDiagnostic>;

    fn compute(&mut self) -> Result<Self::Output> {
        let mut session = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        if !self.changed.is_empty() {
            let changed: Vec<&str> = self.changed.iter().map(String::as_str).collect();
            session.update(&changed);
        }
        let files = session.source_files();
        Ok(session
            .diagnostics(&files)
            .iter()
            .filter_map(|diagnostic| {
                let file = diagnostic.file().map(|file| file.file_name().to_string());
                let location = translate::translate(diagnostic);
                if location.is_none()
                    && file.as_ref().is_some_and(|name| name.ends_with(".ngtypecheck.ts"))
                {
                    return None;
                }
                Some(TypeCheckDiagnostic {
                    code: diagnostic.code(),
                    category: diagnostic.category() as i32,
                    file,
                    tcb: location.map(|location| location.id.to_string()),
                    start: location.map_or(diagnostic.pos(), |location| Some(location.start)),
                    end: location.map_or(diagnostic.end(), |location| Some(location.end)),
                    message: translate::message_text(diagnostic),
                })
            })
            .collect())
    }

    fn resolve(&mut self, _env: Env, output: Self::Output) -> Result<Self::JsValue> {
        Ok(output)
    }
}

#[napi]
impl TypeCheckSession {
    #[napi(constructor)]
    pub fn new(
        tsconfig: String,
        files: HashMap<String, String>,
        checkers: Option<i64>,
        fast: Option<bool>,
    ) -> Result<Self> {
        static CONFIGURED: Once = Once::new();
        let settings = Settings { checkers, fast: fast.unwrap_or_default() };
        CONFIGURED.call_once(|| configure(settings));
        let overlay = Overlay::default();
        for (path, text) in &files {
            overlay.set(path, text);
        }
        let session =
            Session::open(&tsconfig, Arc::new(overlay), settings).map_err(Error::from_reason)?;
        Ok(Self(Arc::new(Mutex::new(session))))
    }

    /// Checks the whole program, after replacing the files of `changes`.
    #[napi]
    pub fn check(&self, changes: Option<HashMap<String, String>>) -> AsyncTask<CheckTask> {
        let changes = changes.unwrap_or_default();
        let session = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for (path, text) in &changes {
            session.overlay().set(path, text);
        }
        drop(session);
        AsyncTask::new(CheckTask {
            session: Arc::clone(&self.0),
            changed: changes.into_keys().collect(),
        })
    }
}
