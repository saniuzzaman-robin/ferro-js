//! Maps `tokio-postgres` / `deadpool` failures to JS errors with a useful `.code`.
//!
//! Database errors carry the SQLSTATE (`"23505"`, `"42P01"`, ...) as `.code`, plus `detail`,
//! `hint`, `constraint`, `table`, `column` and `schema` when the server sent them. Everything
//! else gets a `PG_*` code.

use deadpool_postgres::PoolError;
use ferro_core::CodedError;

pub type PgResult<T> = std::result::Result<T, CodedError>;

pub fn bad_param(message: impl Into<String>) -> CodedError {
    CodedError::new("PG_PARAM", message)
}

pub fn bad_value(message: impl Into<String>) -> CodedError {
    CodedError::new("PG_DECODE", message)
}

/// `Display` of an error plus its `source()` chain (`tokio_postgres::Error` alone prints just
/// "error connecting to server").
fn chain(e: &(dyn std::error::Error + 'static)) -> String {
    let mut out = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !out.contains(&text) {
            out.push_str(": ");
            out.push_str(&text);
        }
        source = s.source();
    }
    out
}

pub fn db_error(context: &str, e: &tokio_postgres::Error) -> CodedError {
    let Some(db) = e.as_db_error() else {
        return CodedError::new("PG_CLIENT", format!("{context}: {}", chain(e)));
    };
    let mut message = format!("{context}: {}", db.message());
    if let Some(detail) = db.detail() {
        message.push_str(&format!(" ({detail})"));
    }
    if let Some(constraint) = db.constraint() {
        message.push_str(&format!(" [constraint: {constraint}]"));
    }
    let mut err = CodedError::new(db.code().code(), message);
    let props = [
        ("detail", db.detail()),
        ("hint", db.hint()),
        ("constraint", db.constraint()),
        ("table", db.table()),
        ("column", db.column()),
        ("schema", db.schema()),
    ];
    for (name, value) in props {
        if let Some(value) = value {
            err = err.with_prop(name, value);
        }
    }
    err
}

pub fn pool_error(e: PoolError) -> CodedError {
    match e {
        PoolError::Timeout(kind) => CodedError::new(
            "PG_POOL_TIMEOUT",
            format!(
                "Timed out waiting for a Postgres connection ({kind:?}); raise poolTimeoutMs/connectTimeoutMs or maxSize"
            ),
        ),
        PoolError::Backend(e) => db_error("Postgres connection error", &e),
        PoolError::Closed => CodedError::new("PG_POOL_CLOSED", "Postgres pool is closed"),
        other => CodedError::new("PG_POOL", format!("Postgres pool error: {other}")),
    }
}
