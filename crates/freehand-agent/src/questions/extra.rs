//! The 0.2.1 side of `questions`: draft tracking, watched windows, turn-end expiry and reopening.
//!
//! The state lives in [`super::Inner`]; these are the same `impl Questions` calls as the core ones.

use super::*;

impl Questions {
    /// `questions.Questions.draft` (0.2.1): whether the form for *key* holds typed text.
    pub fn draft(&self, key: &str, active: bool) {
        let mut inner = self.lock();
        if let Some(entry) = inner.drafts.get_mut(key) {
            *entry = active;
        }
    }

    /// `watch(notify)` (0.2.1): register a live form that is asked for its drafts when a turn ends.
    pub fn watch(&self, notify: std::sync::Arc<dyn Fn(Value) + Send + Sync>) -> u64 {
        let mut inner = self.lock();
        inner.window_seq += 1;
        let id = inner.window_seq;
        inner.windows.push((id, notify));
        id
    }

    /// `unwatch(notify)` (0.2.1): the form went away.
    pub fn unwatch(&self, window: u64) {
        let mut inner = self.lock();
        inner.windows.retain(|(id, _)| *id != window);
        inner.checks.retain(|_, id| *id != window);
        self.checked.notify_all();
    }

    /// `report_drafts(check, ids)` (0.2.1): a form reported the requests it holds text for.
    pub fn report_drafts(&self, check: &str, ids: &[String]) {
        let mut inner = self.lock();
        if inner.checks.remove(check).is_none() {
            return; // late, repeated, or from a previous turn
        }
        for key in ids {
            if let Some(entry) = inner.drafts.get_mut(key) {
                *entry = true;
            }
        }
        self.checked.notify_all();
    }

    /// `finish_turn(success)` (0.2.1): ask every live form for its drafts, then expire requests nobody typed in.
    pub fn finish_turn(&self, success: bool) {
        let checks: Vec<(String, std::sync::Arc<dyn Fn(Value) + Send + Sync>)> = {
            let mut inner = self.lock();
            if !success || inner.drafts.is_empty() {
                inner.drafts.clear();
                return;
            }
            inner.checks.clear();
            let windows = inner.windows.clone();
            let mut list = Vec::new();
            for (id, window) in windows {
                // `uuid.uuid4().hex`: 32 lowercase hex characters, opaque to the page.
                let check = format!("{}{}{}", random_hex12(), random_hex12(), &random_hex12()[..8]);
                inner.checks.insert(check.clone(), id);
                list.push((check, window));
            }
            list
        };
        for (check, window) in &checks {
            window(json!({"type": "question_drafts", "check": check}));
        }
        let mut inner = self.lock();
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        while !inner.checks.is_empty() {
            let now = std::time::Instant::now();
            if now >= deadline {
                break;
            }
            let (guard, _) = self
                .checked
                .wait_timeout(inner, deadline - now)
                .unwrap_or_else(|error| error.into_inner());
            inner = guard;
        }
        inner.checks.clear();
        let expired: Vec<String> = inner
            .drafts
            .iter()
            .filter(|(key, drafted)| {
                !**drafted
                    && !inner
                        .pending
                        .iter()
                        .find(|(pending, _)| pending == *key)
                        .map(|(_, request)| request.get("wait").and_then(Value::as_bool).unwrap_or(false))
                        .unwrap_or(false)
            })
            .map(|(key, _)| key.clone())
            .collect();
        inner.drafts.clear();
        if !expired.is_empty() {
            for key in &expired {
                inner.pending.retain(|(pending, _)| pending != key);
            }
            drop(inner);
            (self.changed)();
        }
    }

    /// `reopen(text)` (0.2.1): a reply taken back before the model read it puts its questions back, draft included.
    pub fn reopen(&self, text: &str) -> bool {
        let head = text.split('\n').next().unwrap_or("");
        // Upstream slices `head[9:-1]` after `startswith("Reply to ")`: it drops the last character whatever it
        // is, so a reply shortened without its colon still matches what the id was.
        let Some(rest) = head.strip_prefix("Reply to ") else {
            return false;
        };
        let mut chars = rest.chars();
        chars.next_back();
        let key: String = chars.collect();
        let mut inner = self.lock();
        let Some(index) = inner.replied.iter().position(|(stored, _)| stored == &key) else {
            return false;
        };
        let (_, request) = inner.replied.remove(index);
        let id = request
            .get("id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or(key);
        inner.pending.push((id, request));
        drop(inner);
        (self.changed)();
        true
    }
}
