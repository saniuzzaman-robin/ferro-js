mod convert;
mod error;
mod ops;

use std::sync::Arc;
use std::time::{Duration, Instant};

use ferro_core::{ExtendedJson, Json, Outcome};
use futures::lock::Mutex;
use futures::TryStreamExt;
use mongodb::bson::{doc, Bson, Document};
use mongodb::error::{TRANSIENT_TRANSACTION_ERROR, UNKNOWN_TRANSACTION_COMMIT_RESULT};
use mongodb::options::ClientOptions;
use mongodb::{Client, Cursor};
use napi::bindgen_prelude::*;
use napi::threadsafe_function::{ErrorStrategy, ThreadsafeFunction};
use napi::{JsFunction, JsObject};
use napi_derive::napi;

use crate::convert::{MongoValue, ResultFormat};
use crate::error::{mongo_error, MongoResult};
use crate::ops::{
    MongoAggregateOptions, MongoBulkWriteOptions, MongoBulkWriteResult, MongoFindOneAndOptions,
    MongoFindOneOptions, MongoFindOptions, MongoIndexOptions, MongoInsertManyResult,
    MongoUpdateOptions, MongoUpdateResult, SharedSession, Target,
};

/// Give up retrying an unknown commit result after this many attempts.
const MAX_COMMIT_ATTEMPTS: u32 = 5;
/// `withTransaction` re-runs the callback on `TransientTransactionError` for at most this long
/// (the same 120 s the official drivers use).
const TRANSACTION_RETRY_WINDOW: Duration = Duration::from_secs(120);

#[napi(object)]
pub struct MongoConnectOptions {
    pub app_name: Option<String>,
    pub max_pool_size: Option<u32>,
    pub min_pool_size: Option<u32>,
    /// Give up opening a connection after this many ms (driver default: 10000).
    pub connect_timeout_ms: Option<u32>,
    /// Give up finding a suitable server after this many ms (driver default: 30000).
    pub server_selection_timeout_ms: Option<u32>,
    /// How documents are returned: `"extended"` (default; Extended JSON such as
    /// `{ "$oid": "..." }` and `{ "$date": { "$numberLong": "..." } }`), `"relaxed"` (dates as ISO
    /// strings) or `"native"` (`ObjectId` as hex string, `Date`, `Buffer`, `BigInt` for large int64).
    #[napi(ts_type = "'extended' | 'relaxed' | 'native'")]
    pub result_format: Option<String>,
}

#[napi(object)]
pub struct MongoCloseOptions {
    /// Wait until every session and cursor object has been garbage collected or closed (default: false).
    pub wait_for_resources: Option<bool>,
}

fn rejected<T>(result: MongoResult<T>) -> Result<Outcome<T>> {
    Ok(Outcome::from(result))
}

/// Multi-threaded native MongoDB client backed by the official Rust `mongodb` driver + `tokio`.
///
/// Inputs may contain `Date`, `BigInt`, `Buffer` and Extended JSON (`{ "$oid": "..." }`); results
/// follow `resultFormat`. Failed calls reject with an `Error` whose `.code` is the server's
/// numeric code (`11000` = duplicate key) plus `codeName` / `errorLabels`, or a `MONGO_*` string
/// code for client-side failures. Use `collection(db, name)` for the full per-collection API.
#[napi]
pub struct MongoClient {
    client: Client,
    format: ResultFormat,
}

impl MongoClient {
    fn target(&self, db: String, coll: String) -> Target {
        Target {
            client: self.client.clone(),
            db,
            coll,
            session: None,
            format: self.format,
        }
    }
}

#[napi]
impl MongoClient {
    /// Connect to a MongoDB cluster using a `mongodb://` or `mongodb+srv://` URI.
    #[napi(factory, catch_unwind)]
    pub async fn connect(uri: String, options: Option<MongoConnectOptions>) -> Result<Self> {
        let mut client_options = ClientOptions::parse(&uri)
            .await
            .map_err(|e| Error::from_reason(format!("Invalid MongoDB URI: {e}")))?;

        let mut format = ResultFormat::default();
        if let Some(opts) = options {
            if let Some(app_name) = opts.app_name {
                client_options.app_name = Some(app_name);
            }
            if let Some(max_pool) = opts.max_pool_size {
                client_options.max_pool_size = Some(max_pool);
            }
            if let Some(min_pool) = opts.min_pool_size {
                client_options.min_pool_size = Some(min_pool);
            }
            if let Some(ms) = opts.connect_timeout_ms {
                client_options.connect_timeout = Some(Duration::from_millis(u64::from(ms)));
            }
            if let Some(ms) = opts.server_selection_timeout_ms {
                client_options.server_selection_timeout =
                    Some(Duration::from_millis(u64::from(ms)));
            }
            format = ResultFormat::parse(opts.result_format.as_deref())?;
        }

        let client = Client::with_options(client_options)
            .map_err(|e| Error::from_reason(format!("Failed to initialize MongoDB client: {e}")))?;
        Ok(Self { client, format })
    }

    #[napi(catch_unwind, ts_return_type = "Promise<boolean>")]
    pub async fn ping(&self, db_name: Option<String>) -> Result<Outcome<bool>> {
        let db = self.client.database(db_name.as_deref().unwrap_or("admin"));
        let result = db
            .run_command(doc! { "ping": 1 })
            .await
            .map(|_| true)
            .map_err(|e| mongo_error("MongoDB ping failed", &e));
        rejected(result)
    }

    /// A handle for one collection with the full API (cursors, bulk writes, indexes, ...).
    #[napi(catch_unwind)]
    pub fn collection(&self, db_name: String, collection_name: String) -> MongoCollection {
        MongoCollection {
            target: self.target(db_name, collection_name),
        }
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn find(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
        options: Option<MongoFindOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(
            self.target(db_name, collection_name)
                .find(filter, options)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any | null>")]
    pub async fn find_one(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
        options: Option<MongoFindOneOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(
            self.target(db_name, collection_name)
                .find_one(filter, options)
                .await,
        )
    }

    /// Insert one document and return its `_id`.
    #[napi(catch_unwind, ts_return_type = "Promise<any>")]
    pub async fn insert_one(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any>")] document: ExtendedJson,
    ) -> Result<Outcome<MongoValue>> {
        rejected(
            self.target(db_name, collection_name)
                .insert_one(document)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoInsertManyResult>")]
    pub async fn insert_many(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Array<Record<string, any>>")] documents: Vec<ExtendedJson>,
    ) -> Result<Outcome<MongoInsertManyResult>> {
        rejected(
            self.target(db_name, collection_name)
                .insert_many(documents)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoUpdateResult>")]
    pub async fn update_one(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any> | Array<Record<string, any>>")]
        update: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> Result<Outcome<MongoUpdateResult>> {
        rejected(
            self.target(db_name, collection_name)
                .update(false, filter, update, options)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoUpdateResult>")]
    pub async fn update_many(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any> | Array<Record<string, any>>")]
        update: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> Result<Outcome<MongoUpdateResult>> {
        rejected(
            self.target(db_name, collection_name)
                .update(true, filter, update, options)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn delete_one(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
    ) -> Result<Outcome<i64>> {
        rejected(
            self.target(db_name, collection_name)
                .delete(false, filter)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn delete_many(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
    ) -> Result<Outcome<i64>> {
        rejected(
            self.target(db_name, collection_name)
                .delete(true, filter)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn count_documents(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
    ) -> Result<Outcome<i64>> {
        rejected(
            self.target(db_name, collection_name)
                .count_documents(filter)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn aggregate(
        &self,
        db_name: String,
        collection_name: String,
        #[napi(ts_arg_type = "Array<Record<string, any>>")] pipeline: Vec<ExtendedJson>,
        options: Option<MongoAggregateOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(
            self.target(db_name, collection_name)
                .aggregate(pipeline, options)
                .await,
        )
    }

    /// Start a session for causal consistency or multi-document transactions; use
    /// `session.collection(db, name)` for operations inside it.
    #[napi(catch_unwind, ts_return_type = "Promise<MongoSession>")]
    pub async fn start_session(&self) -> Result<Outcome<MongoSession>> {
        let result = self
            .client
            .start_session()
            .await
            .map(|s| MongoSession {
                inner: Arc::new(Mutex::new(s)),
                client: self.client.clone(),
                format: self.format,
            })
            .map_err(|e| mongo_error("MongoDB startSession failed", &e));
        rejected(result)
    }

    /// Run `callback(session)` inside a transaction: committed when the returned promise resolves
    /// (the commit is retried when its outcome is unknown), aborted when it rejects or throws (the
    /// error is re-thrown). Like the official drivers' helper, the callback is re-run on a
    /// `TransientTransactionError` (also when the commit fails with one) for up to 120 seconds, so
    /// it must be safe to run more than once.
    #[napi(catch_unwind, ts_return_type = "Promise<any>")]
    pub fn with_transaction(
        &self,
        env: Env,
        #[napi(ts_arg_type = "(session: MongoSession) => Promise<any> | any")] callback: JsFunction,
    ) -> Result<JsObject> {
        // An async wrapper turns synchronous throws and non-promise returns into a promise, so a
        // misbehaving callback can never reach the threadsafe-function fatal-error path.
        let wrapper_factory: JsFunction = env
            .run_script(
                "((fn) => async (session) => { try { return { ok: true, value: await fn(session) }; } catch (err) { const l = err && err.errorLabels; return { ok: false, message: err && err.message !== undefined ? String(err.message) : String(err), code: err && err.code, labels: Array.isArray(l) ? l.join(',') : String(l ?? '') }; } })",
            )
            .map_err(|e| Error::from_reason(format!("Failed to wrap transaction callback: {e}")))?;
        let wrapped: JsFunction = wrapper_factory.call(None, &[callback])?.try_into()?;
        let callback: ThreadsafeFunction<MongoSession, ErrorStrategy::Fatal> =
            wrapped.create_threadsafe_function(0, |ctx| Ok(vec![ctx.value]))?;

        let client = self.client.clone();
        let format = self.format;
        env.spawn_future(run_transaction(client, format, callback))
    }

    /// Close all connections and stop background monitoring. By default this does **not** wait for
    /// open sessions / cursors (JS objects that live until garbage collection, so waiting could
    /// block forever): abort or commit transactions and `close()` cursors first. Pass
    /// `{ waitForResources: true }` to wait for them to be released instead.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn close(&self, options: Option<MongoCloseOptions>) -> Result<Outcome<()>> {
        let wait = options.and_then(|o| o.wait_for_resources).unwrap_or(false);
        self.client.clone().shutdown().immediate(!wait).await;
        Ok(Outcome::Ok(()))
    }
}

/// What the JS wrapper around the user's callback reports (see `with_transaction`).
struct CallbackFailure {
    message: String,
    code: Option<CodedErrorCode>,
    labels: String,
    transient: bool,
}

enum CodedErrorCode {
    Text(String),
    Number(i64),
}

impl CallbackFailure {
    fn from_wrapper(obj: &serde_json::Map<String, serde_json::Value>) -> Self {
        let labels = obj
            .get("labels")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        Self {
            message: obj
                .get("message")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("Transaction callback failed")
                .to_owned(),
            code: match obj.get("code") {
                Some(serde_json::Value::String(s)) => Some(CodedErrorCode::Text(s.clone())),
                Some(serde_json::Value::Number(n)) => n.as_i64().map(CodedErrorCode::Number),
                _ => None,
            },
            labels: labels.to_owned(),
            transient: labels.split(',').any(|l| l == TRANSIENT_TRANSACTION_ERROR),
        }
    }

    /// Re-create the callback's error for the caller: message, `.code` and `.errorLabels` survive.
    fn into_error(self) -> ferro_core::CodedError {
        let err = match self.code {
            Some(CodedErrorCode::Number(n)) => ferro_core::CodedError::numeric(n, self.message),
            Some(CodedErrorCode::Text(c)) => ferro_core::CodedError::new(c, self.message),
            None => ferro_core::CodedError::new("GenericFailure", self.message),
        };
        if self.labels.is_empty() {
            err
        } else {
            err.with_prop("errorLabels", self.labels)
        }
    }
}

async fn run_transaction(
    client: Client,
    format: ResultFormat,
    callback: ThreadsafeFunction<MongoSession, ErrorStrategy::Fatal>,
) -> Result<Outcome<Json>> {
    let started = async {
        client
            .start_session()
            .await
            .map(|session| Arc::new(Mutex::new(session)))
            .map_err(|e| mongo_error("MongoDB startSession failed", &e))
    }
    .await;
    let shared = match started {
        Ok(s) => s,
        Err(e) => return Ok(Outcome::Err(e)),
    };
    let retry_until = Instant::now() + TRANSACTION_RETRY_WINDOW;

    // One pass per attempt; a `TransientTransactionError` (from the callback or the commit) starts
    // the next one while the retry window is open.
    loop {
        if let Err(e) = shared.lock().await.start_transaction().await {
            return Ok(Outcome::Err(mongo_error(
                "MongoDB startTransaction failed",
                &e,
            )));
        }
        let handle = MongoSession {
            inner: shared.clone(),
            client: client.clone(),
            format,
        };
        let outcome: Result<Json> = async {
            let promise: Promise<Json> = callback.call_async(handle).await?;
            promise.await
        }
        .await;

        // Unwrap the JS wrapper's `{ ok, value | message, code, labels }`.
        let value = match outcome {
            Ok(Json(serde_json::Value::Object(mut obj))) => {
                if obj.get("ok") == Some(&serde_json::Value::Bool(true)) {
                    Ok(obj.remove("value").unwrap_or(serde_json::Value::Null))
                } else {
                    Err(Ok(CallbackFailure::from_wrapper(&obj)))
                }
            }
            Ok(_) => Err(Err(Error::from_reason(
                "Unexpected transaction callback result",
            ))),
            Err(e) => Err(Err(e)),
        };

        match value {
            Ok(value) => {
                let mut attempt = 0;
                let committed = loop {
                    attempt += 1;
                    let result = shared.lock().await.commit_transaction().await;
                    match result {
                        Err(e)
                            if e.contains_label(UNKNOWN_TRANSACTION_COMMIT_RESULT)
                                && attempt < MAX_COMMIT_ATTEMPTS => {}
                        other => break other,
                    }
                };
                match committed {
                    Ok(()) => return Ok(Outcome::Ok(Json(value))),
                    Err(e)
                        if e.contains_label(TRANSIENT_TRANSACTION_ERROR)
                            && Instant::now() < retry_until => {}
                    Err(e) => {
                        return Ok(Outcome::Err(mongo_error(
                            "MongoDB commitTransaction failed",
                            &e,
                        )))
                    }
                }
            }
            Err(failure) => {
                // Best effort: the callback's own error is what the caller needs to see.
                let _ = shared.lock().await.abort_transaction().await;
                match failure {
                    Ok(f) if f.transient && Instant::now() < retry_until => {}
                    Ok(f) => return Ok(Outcome::Err(f.into_error())),
                    Err(e) => return Err(e),
                }
            }
        }
    }
}

/// A MongoDB session, optionally with an open transaction (see `MongoClient.startSession`).
#[napi]
pub struct MongoSession {
    inner: SharedSession,
    client: Client,
    format: ResultFormat,
}

#[napi]
impl MongoSession {
    /// A collection handle whose operations run in this session (and its transaction).
    #[napi(catch_unwind)]
    pub fn collection(&self, db_name: String, collection_name: String) -> MongoCollection {
        MongoCollection {
            target: Target {
                client: self.client.clone(),
                db: db_name,
                coll: collection_name,
                session: Some(self.inner.clone()),
                format: self.format,
            },
        }
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn start_transaction(&self) -> Result<Outcome<()>> {
        let result = self
            .inner
            .lock()
            .await
            .start_transaction()
            .await
            .map_err(|e| mongo_error("MongoDB startTransaction failed", &e));
        rejected(result)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn commit_transaction(&self) -> Result<Outcome<()>> {
        let result = self
            .inner
            .lock()
            .await
            .commit_transaction()
            .await
            .map_err(|e| mongo_error("MongoDB commitTransaction failed", &e));
        rejected(result)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn abort_transaction(&self) -> Result<Outcome<()>> {
        let result = self
            .inner
            .lock()
            .await
            .abort_transaction()
            .await
            .map_err(|e| mongo_error("MongoDB abortTransaction failed", &e));
        rejected(result)
    }
}

/// One collection (see `MongoClient.collection` / `MongoSession.collection`).
#[napi]
pub struct MongoCollection {
    target: Target,
}

#[napi]
impl MongoCollection {
    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn find(
        &self,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
        options: Option<MongoFindOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(self.target.find(filter, options).await)
    }

    /// Like `find`, but streams: call `next()` on the returned cursor instead of loading every
    /// document at once. Not available on session-bound collections.
    #[napi(catch_unwind, ts_return_type = "Promise<MongoCursor>")]
    pub async fn find_cursor(
        &self,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
        options: Option<MongoFindOptions>,
    ) -> Result<Outcome<MongoCursor>> {
        let format = self.target.format;
        rejected(
            self.target
                .find_cursor(filter, options)
                .await
                .map(|cursor| MongoCursor {
                    cursor: Mutex::new(Some(cursor)),
                    format,
                }),
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any | null>")]
    pub async fn find_one(
        &self,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
        options: Option<MongoFindOneOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(self.target.find_one(filter, options).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any>")]
    pub async fn insert_one(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] document: ExtendedJson,
    ) -> Result<Outcome<MongoValue>> {
        rejected(self.target.insert_one(document).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoInsertManyResult>")]
    pub async fn insert_many(
        &self,
        #[napi(ts_arg_type = "Array<Record<string, any>>")] documents: Vec<ExtendedJson>,
    ) -> Result<Outcome<MongoInsertManyResult>> {
        rejected(self.target.insert_many(documents).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoUpdateResult>")]
    pub async fn update_one(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any> | Array<Record<string, any>>")]
        update: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> Result<Outcome<MongoUpdateResult>> {
        rejected(self.target.update(false, filter, update, options).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<MongoUpdateResult>")]
    pub async fn update_many(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any> | Array<Record<string, any>>")]
        update: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> Result<Outcome<MongoUpdateResult>> {
        rejected(self.target.update(true, filter, update, options).await)
    }

    /// Replace the whole matching document (no update operators allowed in `replacement`).
    #[napi(catch_unwind, ts_return_type = "Promise<MongoUpdateResult>")]
    pub async fn replace_one(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any>")] replacement: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> Result<Outcome<MongoUpdateResult>> {
        rejected(
            self.target
                .replace_one(filter, replacement, options.and_then(|o| o.upsert))
                .await,
        )
    }

    /// Atomically update one document and return it (the version before the update unless
    /// `returnDocument: "after"`), or `null` when nothing matched.
    #[napi(catch_unwind, ts_return_type = "Promise<any | null>")]
    pub async fn find_one_and_update(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        #[napi(ts_arg_type = "Record<string, any> | Array<Record<string, any>>")]
        update: ExtendedJson,
        options: Option<MongoFindOneAndOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(
            self.target
                .find_one_and_update(filter, update, options)
                .await,
        )
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any | null>")]
    pub async fn find_one_and_delete(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
        options: Option<MongoFindOneOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(self.target.find_one_and_delete(filter, options).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn delete_one(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
    ) -> Result<Outcome<i64>> {
        rejected(self.target.delete(false, filter).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn delete_many(
        &self,
        #[napi(ts_arg_type = "Record<string, any>")] filter: ExtendedJson,
    ) -> Result<Outcome<i64>> {
        rejected(self.target.delete(true, filter).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<number>")]
    pub async fn count_documents(
        &self,
        #[napi(ts_arg_type = "Record<string, any> | undefined | null")] filter: Option<
            ExtendedJson,
        >,
    ) -> Result<Outcome<i64>> {
        rejected(self.target.count_documents(filter).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn aggregate(
        &self,
        #[napi(ts_arg_type = "Array<Record<string, any>>")] pipeline: Vec<ExtendedJson>,
        options: Option<MongoAggregateOptions>,
    ) -> Result<Outcome<MongoValue>> {
        rejected(self.target.aggregate(pipeline, options).await)
    }

    /// Run mixed write operations in order. Each operation is an object with one key:
    /// `{ insertOne: { document } }`, `{ updateOne: { filter, update, upsert? } }`,
    /// `{ updateMany: ... }`, `{ replaceOne: { filter, replacement, upsert? } }`,
    /// `{ deleteOne: { filter } }` or `{ deleteMany: { filter } }`. A failing operation rejects
    /// with its server code and `index`; earlier operations stay applied unless inside a transaction.
    #[napi(catch_unwind, ts_return_type = "Promise<MongoBulkWriteResult>")]
    pub async fn bulk_write(
        &self,
        #[napi(ts_arg_type = "Array<Record<string, any>>")] operations: Vec<ExtendedJson>,
        options: Option<MongoBulkWriteOptions>,
    ) -> Result<Outcome<MongoBulkWriteResult>> {
        rejected(self.target.bulk_write(operations, options).await)
    }

    /// Create an index and return its name.
    #[napi(catch_unwind, ts_return_type = "Promise<string>")]
    pub async fn create_index(
        &self,
        #[napi(ts_arg_type = "Record<string, 1 | -1 | string>")] keys: ExtendedJson,
        options: Option<MongoIndexOptions>,
    ) -> Result<Outcome<String>> {
        rejected(self.target.create_index(keys, options).await)
    }

    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn list_indexes(&self) -> Result<Outcome<MongoValue>> {
        rejected(self.target.list_indexes().await)
    }
}

/// A streaming cursor over `find` results (see `MongoCollection.findCursor`).
#[napi]
pub struct MongoCursor {
    cursor: Mutex<Option<Cursor<Document>>>,
    format: ResultFormat,
}

#[napi]
impl MongoCursor {
    /// The next document, or `null` when the cursor is exhausted (or closed).
    #[napi(catch_unwind, ts_return_type = "Promise<any | null>")]
    pub async fn next(&self) -> Result<Outcome<MongoValue>> {
        let mut guard = self.cursor.lock().await;
        let Some(cursor) = guard.as_mut() else {
            return rejected(Ok(MongoValue::new(Bson::Null, self.format)));
        };
        let result = cursor
            .try_next()
            .await
            .map(|d| MongoValue::new(d.map_or(Bson::Null, Bson::Document), self.format))
            .map_err(|e| mongo_error("MongoDB cursor error", &e));
        rejected(result)
    }

    /// Read up to `limit` more documents (all remaining ones by default) and exhaust the cursor.
    #[napi(catch_unwind, ts_return_type = "Promise<any[]>")]
    pub async fn to_array(&self, limit: Option<u32>) -> Result<Outcome<MongoValue>> {
        let mut guard = self.cursor.lock().await;
        let Some(cursor) = guard.as_mut() else {
            return rejected(Ok(MongoValue::docs(Vec::new(), self.format)));
        };
        let mut docs = Vec::new();
        let max = limit.map_or(usize::MAX, |l| l as usize);
        while docs.len() < max {
            match cursor.try_next().await {
                Ok(Some(d)) => docs.push(d),
                Ok(None) => break,
                Err(e) => return rejected(Err(mongo_error("MongoDB cursor error", &e))),
            }
        }
        rejected(Ok(MongoValue::docs(docs, self.format)))
    }

    /// Release the server-side cursor.
    #[napi(catch_unwind, ts_return_type = "Promise<void>")]
    pub async fn close(&self) -> Result<Outcome<()>> {
        self.cursor.lock().await.take();
        Ok(Outcome::Ok(()))
    }
}
