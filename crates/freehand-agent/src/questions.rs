//! `request_user_input` (`questions.py`): questions belong to the interactive host. A late answer is a user
//! message, not a second tool result.
//!
//! The tool has two shapes, and the difference is the whole point of the module:
//!
//! * `wait` false (the default) — the call returns at once with `{"status": "pending", "request_id": …}`, so the
//!   model can keep working while the person answers; the answer then arrives as a **new user message** whose first
//!   line is `Reply to <id>:`.
//! * `wait` true — the call blocks until [`Questions::answer`] resolves it (or the turn is cancelled) and returns
//!   the answers as the tool result.
//!
//! Tools execute in order, so only one call can be blocked at a time (`self.waiting`). The host's lock is never
//! held while waiting: the wait is a condition variable that also wakes every [`WAIT_POLL_S`] to re-check the stop
//! button, which is what `self.ready.wait(0.1)` does upstream.

use std::sync::{Condvar, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

/// `self.ready.wait(0.1)`: how long a blocked call sleeps before it re-checks the stop button.
pub const WAIT_POLL_S: f64 = 0.1;

/// `questions.SPEC`: the `request_user_input` schema, byte-for-byte what `tool_specs` entries look like.
pub fn spec() -> Value {
    json!({
        "type": "function",
        "name": "request_user_input",
        "description": "Ask the person one to three questions. By default this returns immediately; continue independent work. Any reply arrives as a new user message with the request ID. Set wait to true if blocked: the tool then returns the answers instead. Options are suggestions; free text is always available. Silence is not consent.",
        "parameters": {
            "type": "object",
            "properties": {
                "wait": {
                    "type": "boolean",
                    "description": "Wait for the answers instead of continuing. Default false.",
                },
                "questions": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": 3,
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": {"type": "string", "description": "The complete question."},
                            "options": {"type": "array", "items": {"type": "string"}, "maxItems": 6},
                        },
                        "required": ["title"],
                        "additionalProperties": false,
                    },
                },
            },
            "required": ["questions"],
            "additionalProperties": false,
        },
    })
}

/// Why a `request_user_input` call did not produce a result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuestionError {
    /// `Cancelled` (`agent.Agent._check_cancel`): the person stopped the turn while the tool was waiting.
    Cancelled,
    /// A `ValueError` out of `validate`/`__call__`: the model's to see as the tool result, not a crash.
    Invalid(String),
}

/// `questions.validate(args)`: the schema `SPEC` describes, enforced before anything is queued.
///
/// Every message is upstream's, because the model reads them: they become the tool result on the
/// `the tool call failed (ValueError: …)` branch.
pub fn validate(args: &Value) -> Result<(), String> {
    let Some(map) = args.as_object() else {
        return Err("expected questions and an optional boolean wait".to_string());
    };
    if map.keys().any(|key| key != "questions" && key != "wait")
        || !matches!(map.get("wait"), None | Some(Value::Bool(_)))
    {
        return Err("expected questions and an optional boolean wait".to_string());
    }
    let Some(questions) = map.get("questions").and_then(Value::as_array) else {
        return Err("provide one to three questions".to_string());
    };
    if questions.is_empty() || questions.len() > 3 {
        return Err("provide one to three questions".to_string());
    }
    for question in questions {
        let Some(entry) = question.as_object() else {
            return Err("each question needs a title and optional options".to_string());
        };
        if entry.keys().any(|key| key != "title" && key != "options") {
            return Err("each question needs a title and optional options".to_string());
        }
        let options: &[Value] = match entry.get("options") {
            None => &[],
            Some(Value::Array(items)) if items.len() <= 6 => items,
            _ => return Err("provide at most six options per question".to_string()),
        };
        for text in std::iter::once(entry.get("title")).chain(options.iter().map(Some)) {
            let ok = text
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty() && text.chars().count() <= 500 && printable(text));
            if !ok {
                return Err("use non-empty, single-line questions and options up to 500 characters each".to_string());
            }
        }
    }
    Ok(())
}

/// `str.isprintable()`: no control character, no line/paragraph separator, no format character, and a separator
/// counts only when it is the plain space. `\n` and `\t` are the ones the message names ("single-line").
fn printable(text: &str) -> bool {
    text.chars().all(|c| {
        c == ' '
            || !(c.is_control()
                || matches!(
                    c,
                    '\u{a0}'            // NO-BREAK SPACE (a separator, but not `' '`)
                        | '\u{2028}'    // LINE SEPARATOR
                        | '\u{2029}'    // PARAGRAPH SEPARATOR
                        | '\u{200b}'    // ZERO WIDTH SPACE
                        | '\u{200e}'    // LEFT-TO-RIGHT MARK
                        | '\u{200f}'    // RIGHT-TO-LEFT MARK
                        | '\u{feff}'    // ZERO WIDTH NO-BREAK SPACE
                        | '\u{fffe}'
                        | '\u{ffff}'
                ))
    })
}

/// `questions.receipt(result)`: the label and the body an interface shows for a `request_user_input` result.
///
/// A result that is not JSON at all (an error text, an unknown tool) has no label: the caller shows it as it is.
pub fn receipt(result: &str) -> (String, String) {
    let Ok(data) = serde_json::from_str::<Value>(result) else {
        return (String::new(), result.to_string());
    };
    match data.get("status").and_then(Value::as_str) {
        Some("pending") => ("Asked".to_string(), "Sent to the conversation".to_string()),
        Some("skipped") => ("Skipped".to_string(), "Skipped".to_string()),
        _ => {
            let answers = data
                .get("answers")
                .and_then(Value::as_array)
                .map(|answers| {
                    answers
                        .iter()
                        .map(|answer| {
                            format!(
                                "{} → {}",
                                answer.get("question").and_then(Value::as_str).unwrap_or(""),
                                answer.get("answer").and_then(Value::as_str).unwrap_or("")
                            )
                        })
                        .collect::<Vec<String>>()
                        .join("\n")
                })
                .unwrap_or_default();
            ("Answered".to_string(), answers)
        }
    }
}

/// One host's pending questions (`questions.Questions`).
///
/// The host installs it on the agent (`Agent::install_user_input`); the tool call (`Questions::call`) and the
/// interface's answer (`Questions::answer`) then meet here, on whatever thread each of them runs.
pub struct Questions {
    inner: Mutex<Inner>,
    /// `self.ready`: wakes the blocked call when a `wait` request is answered. A condition variable rather than a
    /// semaphore because the waiter also has to wake on the stop button.
    ready: Condvar,
    /// `self.changed`: "the pending list changed" — what the host's UI re-reads.
    changed: Box<dyn Fn() + Send + Sync>,
    /// `self.send`: deliver a `Reply to <id>:` message into the conversation. `Err` puts the request back in the
    /// pending list, exactly as upstream's `except Exception: self.pending[key] = request; raise`.
    send: Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>,
}

#[derive(Default)]
struct Inner {
    /// `self.pending`: the open requests, in insertion order (Python's `dict` order).
    pending: Vec<(String, Value)>,
    /// `self.waiting`: the result a blocked call returns, once the person answered it.
    waiting: Option<Value>,
    /// `self.ready`'s flag: `Event.clear()` / `Event.set()`.
    ready: bool,
}

impl Questions {
    /// `Questions(lock, changed, send)`. The lock is the mutex inside: upstream shares the host's `RLock` because
    /// Python has no separate one; nothing here calls back into the host while holding it.
    pub fn new(
        changed: impl Fn() + Send + Sync + 'static,
        send: impl Fn(&str) -> Result<(), String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ready: Condvar::new(),
            changed: Box::new(changed),
            send: Box::new(send),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// `snapshot()`: the open requests, the ones that do **not** block first, each group in arrival order
    /// (`sorted(…, key=lambda q: not q["wait"])` is a stable sort).
    pub fn snapshot(&self) -> Vec<Value> {
        let inner = self.lock();
        let mut entries: Vec<&Value> = inner.pending.iter().map(|(_, request)| request).collect();
        entries.sort_by_key(|request| request.get("wait").and_then(Value::as_bool).unwrap_or(false));
        entries.into_iter().cloned().collect()
    }

    /// `__call__(args, check_cancel)`: validate, queue the request, and — only for `wait` — block for the answer.
    ///
    /// `cancelled` is `agent.Agent._check_cancel` as a question: `true` means the person stopped the turn. It is
    /// asked before the request is queued, on every wake of the waiting loop, and once more before the result is
    /// returned, which is the order upstream checks in.
    pub fn call(&self, args: &Value, cancelled: &dyn Fn() -> bool) -> Result<String, QuestionError> {
        validate(args).map_err(QuestionError::Invalid)?;
        let key = random_hex12();
        let wait = args.get("wait").and_then(Value::as_bool).unwrap_or(false);
        {
            let mut inner = self.lock();
            if cancelled() {
                return Err(QuestionError::Cancelled);
            }
            if wait {
                inner.ready = false;
                inner.waiting = None;
            }
            let request = json!({
                "id": key,
                "wait": wait,
                "questions": args.get("questions").cloned().unwrap_or_else(|| json!([])),
            });
            inner.pending.push((key.clone(), request));
            drop(inner);
            (self.changed)();
        }
        if !wait {
            return Ok(freehand_core::jsonpy::dumps(&json!({
                "status": "pending",
                "request_id": key,
            })));
        }
        // Tools execute in order, so only one call can be blocked. Never hold the host lock while waiting.
        let waiting = loop {
            let inner = self.lock();
            if inner.ready {
                break inner.waiting.clone().unwrap_or(Value::Null);
            }
            let (inner, _) = self
                .ready
                .wait_timeout(inner, Duration::from_secs_f64(WAIT_POLL_S))
                .unwrap_or_else(|error| error.into_inner());
            let done = inner.ready;
            let result = inner.waiting.clone();
            drop(inner);
            if done {
                break result.unwrap_or(Value::Null);
            }
            if cancelled() {
                return Err(QuestionError::Cancelled);
            }
        };
        if cancelled() {
            return Err(QuestionError::Cancelled);
        }
        Ok(freehand_core::jsonpy::dumps(&waiting))
    }

    /// `answer(key, answers)`: resolve one request. `None` is a skip; `Some` must answer every question.
    ///
    /// A `wait` request is handed to the blocked call; anything else becomes a `Reply to <id>:` user message, and
    /// a delivery failure puts the request back so the person can try again.
    pub fn answer(&self, key: &str, answers: Option<&[String]>) -> Result<(), String> {
        let (request, result) = {
            let mut inner = self.lock();
            let Some(index) = inner.pending.iter().position(|(k, _)| k == key) else {
                return Err("This question is no longer pending.".to_string());
            };
            let request = inner.pending[index].1.clone();
            let questions = request
                .get("questions")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut result = json!({
                "status": if answers.is_none() { "skipped" } else { "answered" },
                "request_id": key,
            });
            if let Some(answers) = answers {
                let valid = answers.len() == questions.len() && answers.iter().all(|answer| !answer.trim().is_empty());
                if !valid {
                    return Err("Answer each question before submitting.".to_string());
                }
                let pairs: Vec<Value> = questions
                    .iter()
                    .zip(answers.iter())
                    .map(|(question, answer)| {
                        json!({
                            "question": question.get("title").and_then(Value::as_str).unwrap_or(""),
                            "answer": answer.trim(),
                        })
                    })
                    .collect();
                if let Some(map) = result.as_object_mut() {
                    map.insert("answers".to_string(), Value::Array(pairs));
                }
            }
            inner.pending.remove(index);
            if request.get("wait").and_then(Value::as_bool).unwrap_or(false) {
                inner.waiting = Some(result.clone());
                inner.ready = true;
                self.ready.notify_all();
            }
            (request, result)
        };
        if !request.get("wait").and_then(Value::as_bool).unwrap_or(false) {
            let mut lines = vec![format!("Reply to {key}:")];
            if answers.is_none() {
                lines.push("Skipped.".to_string());
            }
            for item in result.get("answers").and_then(Value::as_array).into_iter().flatten() {
                lines.push(item.get("question").and_then(Value::as_str).unwrap_or("").to_string());
                lines.push(item.get("answer").and_then(Value::as_str).unwrap_or("").to_string());
            }
            if let Err(error) = (self.send)(&lines.join("\n")) {
                // The message never reached the conversation: the question is still open.
                self.lock().pending.push((key.to_string(), request));
                return Err(error);
            }
        }
        (self.changed)();
        Ok(())
    }

    /// `clear()`: drop every open request (the session ended, or the person did). A blocked call is left to the
    /// stop button — upstream clears `pending` only, never `waiting`/`ready`.
    pub fn clear(&self) {
        let mut inner = self.lock();
        if !inner.pending.is_empty() {
            inner.pending.clear();
            drop(inner);
            (self.changed)();
        }
    }
}

/// `uuid.uuid4().hex[:12]`: twelve hex characters, unique per call without adding a UUID dependency.
fn random_hex12() -> String {
    use sha2::Digest;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    let n = COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut hasher = sha2::Sha256::new();
    hasher.update(nanos.to_le_bytes());
    hasher.update(n.to_le_bytes());
    hasher.update(std::process::id().to_le_bytes());
    hasher
        .finalize()
        .iter()
        .take(6)
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn question(title: &str) -> Value {
        json!({"title": title})
    }

    #[test]
    fn the_spec_carries_the_prompt_contract() {
        let spec = spec();
        assert_eq!(spec["name"], "request_user_input");
        assert_eq!(spec["type"], "function");
        let params = &spec["parameters"];
        assert_eq!(params["required"], json!(["questions"]));
        assert_eq!(params["additionalProperties"], json!(false));
        assert_eq!(params["properties"]["wait"]["type"], "boolean");
        let questions = &params["properties"]["questions"];
        assert_eq!(
            (questions["minItems"].as_u64(), questions["maxItems"].as_u64()),
            (Some(1), Some(3))
        );
        assert_eq!(questions["items"]["required"], json!(["title"]));
        assert_eq!(questions["items"]["properties"]["options"]["maxItems"], json!(6));
        assert!(spec["description"].as_str().unwrap().contains("Silence is not consent"));
    }

    #[test]
    fn validate_takes_one_to_three_well_formed_questions() {
        assert!(validate(&json!({"questions": [question("Which branch?")]})).is_ok());
        assert!(validate(&json!({
            "wait": true,
            "questions": [
                {"title": "Which branch?", "options": ["main", "release"]},
                {"title": "Which files?"},
                {"title": "Which commit?"},
            ],
        }))
        .is_ok());
    }

    #[test]
    fn validate_refuses_every_shape_the_schema_forbids() {
        let cases: Vec<(Value, &str)> = vec![
            (
                json!(["not", "an", "object"]),
                "expected questions and an optional boolean wait",
            ),
            (
                json!({"questions": [question("q")], "extra": 1}),
                "expected questions and an optional boolean wait",
            ),
            (
                json!({"questions": [question("q")], "wait": "yes"}),
                "expected questions and an optional boolean wait",
            ),
            (json!({}), "provide one to three questions"),
            (json!({"questions": []}), "provide one to three questions"),
            (
                json!({"questions": [question("a"), question("b"), question("c"), question("d")]}),
                "provide one to three questions",
            ),
            (
                json!({"questions": ["a title"]}),
                "each question needs a title and optional options",
            ),
            (
                json!({"questions": [{"title": "q", "hint": "no"}]}),
                "each question needs a title and optional options",
            ),
            (
                json!({"questions": [{"title": "q", "options": "not a list"}]}),
                "provide at most six options per question",
            ),
            (
                json!({"questions": [{
                    "title": "q",
                    "options": ["1", "2", "3", "4", "5", "6", "7"],
                }]}),
                "provide at most six options per question",
            ),
            (
                json!({"questions": [{"title": "  "}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
            (
                json!({"questions": [{"title": "two\nlines"}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
            (
                json!({"questions": [{"title": "q", "options": ["tab\there"]}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
            (
                json!({"questions": [{"title": "q", "options": [7]}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
            (
                json!({"questions": [{"title": "x".repeat(501)}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
            (
                json!({"questions": [{"options": ["a"]}]}),
                "use non-empty, single-line questions and options up to 500 characters each",
            ),
        ];
        for (args, expected) in cases {
            assert_eq!(validate(&args).unwrap_err(), expected, "for {args}");
        }
        // 500 characters is the limit, not one past it: a multi-byte title counts characters, not bytes.
        let long = "问".repeat(500);
        assert!(validate(&json!({"questions": [{"title": long}]})).is_ok());
    }

    #[test]
    fn a_returning_call_is_pending_and_the_answer_arrives_as_a_user_message() {
        let sent = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = std::sync::Arc::clone(&sent);
        let questions = Questions::new(
            || {},
            move |text| {
                sink.lock().unwrap().push(text.to_string());
                Ok(())
            },
        );
        let result = questions
            .call(
                &json!({"questions": [{"title": "Which branch?", "options": ["main"]}]}),
                &|| false,
            )
            .expect("a non-waiting call returns at once");
        let parsed: Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed["status"], "pending");
        let key = parsed["request_id"].as_str().unwrap().to_string();
        assert_eq!(key.len(), 12);
        assert!(key.chars().all(|c| c.is_ascii_hexdigit()));

        // The request is visible to the host, with the id the receipt names.
        let open = questions.snapshot();
        assert_eq!(open.len(), 1);
        assert_eq!(open[0]["id"], key.as_str());
        assert_eq!(open[0]["wait"], false);
        assert_eq!(open[0]["questions"][0]["title"], "Which branch?");

        questions.answer(&key, Some(&["release".to_string()])).unwrap();
        assert_eq!(
            sent.lock().unwrap().as_slice(),
            ["Reply to ".to_string() + &key + ":\nWhich branch?\nrelease"],
            "the answer is a user message, not a second tool result"
        );
        assert!(questions.snapshot().is_empty());
        // Answering twice is refused, not silently dropped.
        assert_eq!(
            questions.answer(&key, None).unwrap_err(),
            "This question is no longer pending."
        );
    }

    #[test]
    fn a_skip_is_a_one_line_reply_and_a_partial_answer_is_refused() {
        let sent = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = std::sync::Arc::clone(&sent);
        let questions = Questions::new(
            || {},
            move |text| {
                sink.lock().unwrap().push(text.to_string());
                Ok(())
            },
        );
        let result = questions
            .call(&json!({"questions": [{"title": "A?"}, {"title": "B?"}]}), &|| false)
            .unwrap();
        let key = serde_json::from_str::<Value>(&result).unwrap()["request_id"]
            .as_str()
            .unwrap()
            .to_string();

        assert_eq!(
            questions.answer(&key, Some(&["only one".to_string()])).unwrap_err(),
            "Answer each question before submitting."
        );
        assert_eq!(
            questions
                .answer(&key, Some(&["a".to_string(), "   ".to_string()]))
                .unwrap_err(),
            "Answer each question before submitting."
        );
        assert!(sent.lock().unwrap().is_empty(), "a refused answer sends nothing");

        questions.answer(&key, None).unwrap();
        assert_eq!(sent.lock().unwrap().as_slice(), [format!("Reply to {key}:\nSkipped.")]);
    }

    #[test]
    fn a_waiting_call_returns_the_answers_as_the_tool_result() {
        let sent = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = std::sync::Arc::clone(&sent);
        let questions = std::sync::Arc::new(Questions::new(
            || {},
            move |text| {
                sink.lock().unwrap().push(text.to_string());
                Ok(())
            },
        ));
        let waiter = std::sync::Arc::clone(&questions);
        let handle = std::thread::spawn(move || {
            waiter
                .call(&json!({"wait": true, "questions": [{"title": "Ship it?"}]}), &|| false)
                .expect("the waiting call resolves")
        });
        // Wait for the request to be queued, then answer it from the "interface" thread.
        let key = loop {
            if let Some(request) = questions.snapshot().first() {
                break request["id"].as_str().unwrap().to_string();
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        questions.answer(&key, Some(&["yes".to_string()])).unwrap();
        let result: Value = serde_json::from_str(&handle.join().unwrap()).unwrap();
        assert_eq!(result["status"], "answered");
        assert_eq!(result["request_id"], key.as_str());
        assert_eq!(result["answers"], json!([{"question": "Ship it?", "answer": "yes"}]));
        assert!(
            sent.lock().unwrap().is_empty(),
            "a waiting answer is the tool result, so no user message is sent"
        );
        // `json.dumps(..., ensure_ascii=False)`: a CJK answer stays readable.
        let waiter = std::sync::Arc::clone(&questions);
        let handle = std::thread::spawn(move || {
            waiter
                .call(&json!({"wait": true, "questions": [{"title": "哪个分支?"}]}), &|| false)
                .unwrap()
        });
        let key = loop {
            match questions.snapshot().last() {
                Some(request) => break request["id"].as_str().unwrap().to_string(),
                None => std::thread::sleep(Duration::from_millis(5)),
            }
        };
        questions.answer(&key, Some(&["发布".to_string()])).unwrap();
        let raw = handle.join().unwrap();
        assert!(raw.contains("发布"), "ensure_ascii=False: {raw}");
    }

    #[test]
    fn cancelling_stops_a_waiting_call_and_sends_nothing() {
        let questions = std::sync::Arc::new(Questions::new(
            || {},
            |_text| Err("the conversation is gone".to_string()),
        ));
        let waiter = std::sync::Arc::clone(&questions);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = std::sync::Arc::clone(&cancel);
        let handle = std::thread::spawn(move || {
            waiter.call(
                &json!({"wait": true, "questions": [{"title": "Ship it?"}]}),
                &move || flag.load(std::sync::atomic::Ordering::SeqCst),
            )
        });
        std::thread::sleep(Duration::from_millis(50));
        cancel.store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(handle.join().unwrap(), Err(QuestionError::Cancelled));
        assert_eq!(
            questions.snapshot().len(),
            1,
            "`clear()` is what drops the request, not the stop button"
        );
        questions.clear();
        assert!(questions.snapshot().is_empty());

        // A skipped answer whose delivery fails leaves the question open for a retry.
        let questions = Questions::new(|| {}, |_text| Err("boom".to_string()));
        let result = questions
            .call(&json!({"questions": [{"title": "Q?"}]}), &|| false)
            .unwrap();
        let key = serde_json::from_str::<Value>(&result).unwrap()["request_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(questions.answer(&key, None).unwrap_err(), "boom");
        assert_eq!(questions.snapshot().len(), 1);
    }

    #[test]
    fn a_call_cancelled_before_it_queues_the_request_is_refused() {
        let questions = Questions::new(|| {}, |_text| Ok(()));
        assert_eq!(
            questions.call(&json!({"questions": [{"title": "Q?"}]}), &|| true),
            Err(QuestionError::Cancelled)
        );
        assert!(questions.snapshot().is_empty());
        assert_eq!(
            questions.call(&json!({"questions": []}), &|| true),
            Err(QuestionError::Invalid("provide one to three questions".to_string())),
            "validation runs before the stop button, as upstream's `validate` does"
        );
    }

    #[test]
    fn the_snapshot_puts_the_returning_requests_first() {
        let questions = std::sync::Arc::new(Questions::new(|| {}, |_text| Ok(())));
        // A waiting call blocks its own thread, which is why it is queued from one.
        let waiter = std::sync::Arc::clone(&questions);
        let handle = std::thread::spawn(move || {
            let _ = waiter.call(&json!({"wait": true, "questions": [{"title": "blocking"}]}), &|| false);
        });
        loop {
            if !questions.snapshot().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        questions
            .call(&json!({"questions": [{"title": "returning"}]}), &|| false)
            .unwrap();
        let titles: Vec<String> = questions
            .snapshot()
            .iter()
            .map(|request| request["questions"][0]["title"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(
            titles,
            ["returning", "blocking"],
            "non-waiting requests sort first, stably"
        );
        questions.clear();
        assert!(questions.snapshot().is_empty());
        drop(handle);
    }

    #[test]
    fn the_receipt_names_the_three_outcomes() {
        assert_eq!(
            receipt(r#"{"status": "pending", "request_id": "abc"}"#),
            ("Asked".to_string(), "Sent to the conversation".to_string())
        );
        assert_eq!(
            receipt(r#"{"status": "skipped", "request_id": "abc"}"#),
            ("Skipped".to_string(), "Skipped".to_string())
        );
        assert_eq!(
            receipt(
                r#"{"status":"answered","request_id":"abc","answers":[{"question":"A?","answer":"yes"},{"question":"B?","answer":"no"}]}"#
            ),
            ("Answered".to_string(), "A? → yes\nB? → no".to_string())
        );
        assert_eq!(
            receipt("unknown tool request_user_input"),
            (String::new(), "unknown tool request_user_input".to_string()),
            "a result that is not JSON has no label"
        );
    }
}
