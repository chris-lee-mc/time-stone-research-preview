use serde_json::{Map, Value, json};

use crate::{Error, Result};

pub const RETRY_SUFFIX: &str = "\nCompletion was not independently confirmed. Recheck the same observation and choose one action, ASK, or DONE.";

pub fn retry_prompt(original: &str) -> String {
    format!("{original}{RETRY_SUFFIX}")
}

pub struct CompletionGate<F> {
    record: Map<String, Value>,
    readback: F,
    retry_used: bool,
    pending: bool,
}

impl<F> CompletionGate<F>
where
    F: FnMut(Map<String, Value>) -> Result<Value>,
{
    pub fn new(record: Map<String, Value>, readback: F) -> Result<Self> {
        if record.get("status") != Some(&json!("RUNNING"))
            || record.get("closed") == Some(&json!(true))
        {
            return Err(Error(
                "completion gate requires an open running record and readback",
            ));
        }
        Ok(Self {
            record,
            readback,
            retry_used: false,
            pending: false,
        })
    }

    pub fn record(&self) -> &Map<String, Value> {
        &self.record
    }

    pub fn retry_used(&self) -> bool {
        self.retry_used
    }

    pub fn mark_closed(&mut self) {
        self.record.insert("closed".into(), json!(true));
    }

    fn check_readback(&mut self) -> bool {
        let mut candidate = self.record.clone();
        candidate.insert("status".into(), json!("DONE"));
        matches!((self.readback)(candidate), Ok(Value::Bool(true)))
    }

    pub fn guard_stop(&mut self) {
        self.record.insert("status".into(), json!("GUARD_STOP"));
        self.record.insert("verified".into(), json!(false));
    }

    pub fn attempt(&mut self) -> Result<bool> {
        if self.pending
            || self.record.get("closed") == Some(&json!(true))
            || self.record.get("status") != Some(&json!("RUNNING"))
        {
            self.guard_stop();
            return Err(Error("completion attempt outside running desktop"));
        }
        self.record.insert("verified".into(), json!(false));
        let accepted = self.check_readback();
        if accepted {
            self.pending = true;
            self.record.insert("status".into(), json!("VERIFYING"));
        } else if self.retry_used {
            self.guard_stop();
        } else {
            self.retry_used = true;
        }
        Ok(accepted)
    }

    pub fn post_close(&mut self) -> Result<bool> {
        let pending = std::mem::take(&mut self.pending);
        if !pending
            || self.record.get("closed") != Some(&json!(true))
            || self.record.get("status") != Some(&json!("VERIFYING"))
        {
            self.guard_stop();
            return Err(Error(
                "post-close check requires accepted live readback and closure",
            ));
        }
        self.guard_stop();
        let accepted = self.check_readback();
        self.record
            .insert("post_close_guard".into(), json!({"accepted": accepted}));
        self.record.insert("verified".into(), json!(accepted));
        if accepted {
            self.record.insert("status".into(), json!("DONE"));
        }
        Ok(accepted)
    }
}
