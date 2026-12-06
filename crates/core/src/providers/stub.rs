//! An in-process provider for tests: replays a script of outcomes and
//! records every request. Not loadable by name.

use super::{Provider, RunRequest};
use std::collections::VecDeque;
use std::io;
use std::path::Path;
use std::sync::Mutex;

/// One scripted `run`: exit status and the stdout capture to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Exit(i32, String),
}

#[derive(Debug, Default)]
pub struct Stub {
    script: Mutex<VecDeque<Outcome>>,
    calls: Mutex<Vec<RunRequest>>,
}

impl Stub {
    pub fn scripted(outcomes: Vec<Outcome>) -> Self {
        Stub {
            script: Mutex::new(outcomes.into()),
            calls: Mutex::default(),
        }
    }

    /// Every request `run` received, in order.
    pub fn calls(&self) -> Vec<RunRequest> {
        self.calls.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn read(path: &Path) -> String {
    std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

impl Provider for Stub {
    fn name(&self) -> &str {
        "stub"
    }

    /// Writes the scripted capture to `json_out`, an empty `err_out`, and
    /// returns the scripted status. Errors once the script is exhausted.
    fn run(&self, req: &RunRequest) -> io::Result<i32> {
        self.calls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(req.clone());
        let next = self
            .script
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front();
        let Some(Outcome::Exit(code, stdout)) = next else {
            return Err(io::Error::other("stub provider: script exhausted"));
        };
        std::fs::write(&req.json_out, stdout)?;
        std::fs::write(&req.err_out, "")?;
        Ok(code)
    }

    /// The capture as written, trailing newlines stripped: the stub does
    /// not parse JSON.
    fn json_text(&self, capture: &Path) -> String {
        read(capture).trim_end_matches('\n').to_owned()
    }

    /// The capture as written.
    fn json_text_raw(&self, capture: &Path) -> Vec<u8> {
        std::fs::read(capture).unwrap_or_default()
    }

    fn usage_table(&self, _capture: &Path) -> String {
        "## Token Usage\n".to_owned()
    }

    fn is_auth_failure(&self, capture: &Path) -> bool {
        read(capture).contains("STUB-AUTH-FAIL")
    }

    fn model_alias(&self, raw: &str) -> String {
        raw.to_owned()
    }

    fn preamble_extra(&self, _task_file: &Path) -> String {
        String::new()
    }
}
