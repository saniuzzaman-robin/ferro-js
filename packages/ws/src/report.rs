use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use ferro_core::CodedError;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction, ThreadsafeFunctionCallMode};

/// The same error is reported at most once per this long, so a dead Redis does not flood `onError`.
const REPORT_THROTTLE: Duration = Duration::from_secs(5);

pub type ErrorFn = ThreadsafeFunction<CodedError, ErrorStrategy::Fatal>;

/// Delivers background failures (Redis bus, TLS handshakes) to the optional `onError` callback.
pub struct Reporter {
    on_error: Option<ErrorFn>,
    last: Mutex<HashMap<String, Instant>>,
}

impl Reporter {
    pub fn new(on_error: Option<ErrorFn>) -> Self {
        Self {
            on_error,
            last: Mutex::new(HashMap::new()),
        }
    }

    pub fn report(&self, err: CodedError) {
        let Some(on_error) = &self.on_error else {
            return;
        };
        let key = format!(
            "{}:{}",
            err.code,
            err.message.chars().take(60).collect::<String>()
        );
        if let Ok(mut last) = self.last.lock() {
            let now = Instant::now();
            if last
                .get(&key)
                .is_some_and(|t| now.duration_since(*t) < REPORT_THROTTLE)
            {
                return;
            }
            last.insert(key, now);
            if last.len() > 256 {
                last.retain(|_, t| now.duration_since(*t) < REPORT_THROTTLE);
            }
        }
        on_error.call(err, ThreadsafeFunctionCallMode::NonBlocking);
    }
}
