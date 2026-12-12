//! Maps `mongodb` driver errors to JS errors.
//!
//! Server-side failures keep the server's numeric error code as `.code` (`11000` for a duplicate
//! key, like the Node driver) plus `codeName`, `errorLabels` (comma separated) and, for batch
//! writes, `index`. Client-side failures use `MONGO_*` string codes.

use ferro_core::CodedError;
use mongodb::error::{Error, ErrorKind, WriteFailure};

pub type MongoResult<T> = std::result::Result<T, CodedError>;

pub fn client_error(code: &str, message: impl Into<String>) -> CodedError {
    CodedError::new(code, message)
}

pub fn invalid(message: impl Into<String>) -> CodedError {
    CodedError::new("MONGO_INVALID_ARGUMENT", message)
}

/// The server omits `codeName` on write errors; fill in the ones callers match on.
fn well_known_name(code: i32) -> Option<&'static str> {
    match code {
        11000 | 11001 | 12582 => Some("DuplicateKey"),
        121 => Some("DocumentValidationFailure"),
        50 => Some("MaxTimeMSExpired"),
        112 => Some("WriteConflict"),
        _ => None,
    }
}

fn server(code: i32, code_name: Option<&str>, message: &str, context: &str) -> CodedError {
    let err = CodedError::numeric(
        i64::from(code),
        format!("{context}: {message} (code {code})"),
    );
    match code_name
        .filter(|n| !n.is_empty())
        .or_else(|| well_known_name(code))
    {
        Some(name) => err.with_prop("codeName", name),
        None => err,
    }
}

pub fn mongo_error(context: &str, e: &Error) -> CodedError {
    let mut err = match &*e.kind {
        ErrorKind::Command(c) => server(c.code, Some(&c.code_name), &c.message, context),
        ErrorKind::Write(WriteFailure::WriteError(w)) => {
            server(w.code, w.code_name.as_deref(), &w.message, context)
        }
        ErrorKind::Write(WriteFailure::WriteConcernError(w)) => {
            server(w.code, Some(&w.code_name), &w.message, context)
        }
        ErrorKind::InsertMany(im) => match (&im.write_errors, &im.write_concern_error) {
            (Some(errors), _) if !errors.is_empty() => {
                let first = &errors[0];
                server(
                    first.code,
                    first.code_name.as_deref(),
                    &first.message,
                    context,
                )
                .with_prop("index", first.index.to_string())
            }
            (_, Some(w)) => server(w.code, Some(&w.code_name), &w.message, context),
            _ => CodedError::new("MONGO_CLIENT", format!("{context}: {e}")),
        },
        ErrorKind::BulkWrite(bw) => match bw.write_errors.iter().min_by_key(|(i, _)| **i) {
            Some((index, w)) => server(w.code, w.code_name.as_deref(), &w.message, context)
                .with_prop("index", index.to_string()),
            None => CodedError::new("MONGO_CLIENT", format!("{context}: {e}")),
        },
        ErrorKind::Authentication { .. } => {
            CodedError::new("MONGO_AUTH", format!("{context}: {e}"))
        }
        ErrorKind::ServerSelection { .. } => {
            CodedError::new("MONGO_SERVER_SELECTION", format!("{context}: {e}"))
        }
        ErrorKind::Io(_) | ErrorKind::ConnectionPoolCleared { .. } => {
            CodedError::new("MONGO_NETWORK", format!("{context}: {e}"))
        }
        ErrorKind::DnsResolve { .. } => CodedError::new("MONGO_DNS", format!("{context}: {e}")),
        ErrorKind::InvalidArgument { .. } => {
            CodedError::new("MONGO_INVALID_ARGUMENT", format!("{context}: {e}"))
        }
        ErrorKind::Transaction { .. } => {
            CodedError::new("MONGO_TRANSACTION", format!("{context}: {e}"))
        }
        _ => CodedError::new("MONGO_CLIENT", format!("{context}: {e}")),
    };
    let labels: Vec<&str> = e.labels().iter().map(String::as_str).collect();
    if !labels.is_empty() {
        err = err.with_prop("errorLabels", labels.join(","));
    }
    err
}
