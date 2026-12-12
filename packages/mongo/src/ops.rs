//! Collection operations shared by `MongoClient`, `MongoCollection` and sessions.

use std::sync::Arc;
use std::time::Duration;

use ferro_core::{CodedError, ExtendedJson};
use futures::lock::Mutex;
use futures::TryStreamExt;
use mongodb::action::Find;
use mongodb::bson::{doc, Bson, Document};
use mongodb::options::{IndexOptions, ReturnDocument, UpdateModifications};
use mongodb::{Client, ClientSession, Cursor, IndexModel};
use napi_derive::napi;

use crate::convert::{docs, opt_doc, to_bson, to_doc, MongoValue, ResultFormat};
use crate::error::{client_error, invalid, mongo_error, MongoResult};

pub type SharedSession = Arc<Mutex<ClientSession>>;

/// Documents per `insert` / `update` / `delete` command in `bulkWrite`.
const BULK_CHUNK: usize = 1000;

#[napi(object)]
pub struct MongoFindOptions {
    pub limit: Option<i64>,
    pub skip: Option<i64>,
    #[napi(ts_type = "Record<string, any>")]
    pub sort: Option<ExtendedJson>,
    #[napi(ts_type = "Record<string, any>")]
    pub projection: Option<ExtendedJson>,
    /// Documents per network batch (cursor `getMore` size).
    pub batch_size: Option<u32>,
    /// Server-side time limit for the operation, in ms.
    pub max_time_ms: Option<u32>,
}

#[napi(object)]
pub struct MongoFindOneOptions {
    #[napi(ts_type = "Record<string, any>")]
    pub sort: Option<ExtendedJson>,
    #[napi(ts_type = "Record<string, any>")]
    pub projection: Option<ExtendedJson>,
    pub skip: Option<i64>,
    pub max_time_ms: Option<u32>,
}

#[napi(object)]
pub struct MongoAggregateOptions {
    pub batch_size: Option<u32>,
    pub max_time_ms: Option<u32>,
    /// Let stages spill to disk beyond the 100 MB memory limit.
    pub allow_disk_use: Option<bool>,
}

#[napi(object)]
pub struct MongoUpdateOptions {
    /// Insert a document when nothing matches (`upsertedId` is then set).
    pub upsert: Option<bool>,
    #[napi(ts_type = "Array<Record<string, any>>")]
    pub array_filters: Option<Vec<ExtendedJson>>,
}

#[napi(object)]
pub struct MongoUpdateResult {
    pub matched_count: i64,
    pub modified_count: i64,
    /// The `_id` of the inserted document for upserts (in the configured `resultFormat`).
    #[napi(ts_type = "any")]
    pub upserted_id: Option<MongoValue>,
}

#[napi(object)]
pub struct MongoInsertManyResult {
    pub inserted_count: u32,
    /// `_id`s in the order of the input documents.
    #[napi(ts_type = "any[]")]
    pub inserted_ids: MongoValue,
}

#[napi(object)]
pub struct MongoFindOneAndOptions {
    pub upsert: Option<bool>,
    /// `"before"` (default) or `"after"`: which version of the document to return.
    #[napi(ts_type = "'before' | 'after'")]
    pub return_document: Option<String>,
    #[napi(ts_type = "Record<string, any>")]
    pub sort: Option<ExtendedJson>,
    #[napi(ts_type = "Record<string, any>")]
    pub projection: Option<ExtendedJson>,
    #[napi(ts_type = "Array<Record<string, any>>")]
    pub array_filters: Option<Vec<ExtendedJson>>,
    pub max_time_ms: Option<u32>,
}

#[napi(object)]
pub struct MongoBulkWriteOptions {
    /// Stop at the first failing operation (default: true).
    pub ordered: Option<bool>,
}

#[napi(object)]
pub struct MongoBulkWriteResult {
    pub inserted_count: i64,
    pub matched_count: i64,
    pub modified_count: i64,
    pub deleted_count: i64,
    pub upserted_count: i64,
    /// `{ [operationIndex]: _id }` for upserts.
    #[napi(ts_type = "Record<string, any>")]
    pub upserted_ids: MongoValue,
}

#[napi(object)]
pub struct MongoIndexOptions {
    pub name: Option<String>,
    pub unique: Option<bool>,
    pub sparse: Option<bool>,
    /// TTL index: delete documents this many seconds after the indexed date.
    pub expire_after_seconds: Option<u32>,
    #[napi(ts_type = "Record<string, any>")]
    pub partial_filter_expression: Option<ExtendedJson>,
}

fn millis(ms: Option<u32>) -> Option<Duration> {
    ms.map(|v| Duration::from_millis(u64::from(v)))
}

fn non_negative(value: Option<i64>, name: &str) -> MongoResult<Option<u64>> {
    match value {
        Some(v) if v < 0 => Err(invalid(format!("{name} must be >= 0"))),
        Some(v) => Ok(Some(v as u64)),
        None => Ok(None),
    }
}

fn array_filters(filters: Option<Vec<ExtendedJson>>) -> MongoResult<Option<Vec<Document>>> {
    filters.map(|f| docs(f, "arrayFilters")).transpose()
}

/// An update is either an update document (`{ $set: ... }`) or an aggregation pipeline (array).
fn update_mods(update: ExtendedJson) -> MongoResult<UpdateModifications> {
    match to_bson(update, "update")? {
        Bson::Document(d) => Ok(UpdateModifications::Document(d)),
        Bson::Array(stages) => stages
            .into_iter()
            .map(|s| match s {
                Bson::Document(d) => Ok(d),
                _ => Err(invalid("update pipeline stages must be objects")),
            })
            .collect::<MongoResult<Vec<_>>>()
            .map(UpdateModifications::Pipeline),
        _ => Err(invalid(
            "update must be an object or an array of pipeline stages",
        )),
    }
}

fn pipeline_docs(pipeline: Vec<ExtendedJson>) -> MongoResult<Vec<Document>> {
    docs(pipeline, "pipeline stage")
}

fn configure_find<'a, S>(
    mut action: Find<'a, Document, S>,
    options: Option<MongoFindOptions>,
) -> MongoResult<Find<'a, Document, S>> {
    let Some(opts) = options else {
        return Ok(action);
    };
    if let Some(limit) = opts.limit {
        action = action.limit(limit);
    }
    if let Some(skip) = non_negative(opts.skip, "skip")? {
        action = action.skip(skip);
    }
    if let Some(sort) = opts.sort {
        action = action.sort(to_doc(sort, "sort")?);
    }
    if let Some(projection) = opts.projection {
        action = action.projection(to_doc(projection, "projection")?);
    }
    if let Some(batch) = opts.batch_size {
        action = action.batch_size(batch);
    }
    if let Some(max) = millis(opts.max_time_ms) {
        action = action.max_time(max);
    }
    Ok(action)
}

/// One `bulkWrite` operation.
enum BulkOp {
    Insert(Document),
    Update {
        q: Document,
        u: Bson,
        multi: bool,
        upsert: bool,
    },
    Delete {
        q: Document,
        limit: i32,
    },
}

impl BulkOp {
    fn kind(&self) -> u8 {
        match self {
            Self::Insert(_) => 0,
            Self::Update { .. } => 1,
            Self::Delete { .. } => 2,
        }
    }
}

fn parse_bulk_op(idx: usize, op: ExtendedJson) -> MongoResult<BulkOp> {
    let bad = |why: &str| invalid(format!("bulkWrite operation {idx}: {why}"));
    let serde_json::Value::Object(map) = op.0 else {
        return Err(bad("expected an object like { insertOne: { document } }"));
    };
    let mut entries = map.into_iter();
    let (Some((kind, body)), None) = (entries.next(), entries.next()) else {
        return Err(bad("expected exactly one operation key"));
    };
    let serde_json::Value::Object(body) = body else {
        return Err(bad(&format!("`{kind}` must be an object")));
    };
    let field = |name: &str| -> MongoResult<ExtendedJson> {
        body.get(name)
            .cloned()
            .map(ExtendedJson)
            .ok_or_else(|| bad(&format!("`{kind}` needs `{name}`")))
    };
    let upsert = body
        .get("upsert")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    Ok(match kind.as_str() {
        "insertOne" => BulkOp::Insert(to_doc(field("document")?, "document")?),
        "updateOne" | "updateMany" => BulkOp::Update {
            q: to_doc(field("filter")?, "filter")?,
            u: match update_mods(field("update")?)? {
                UpdateModifications::Document(d) => Bson::Document(d),
                UpdateModifications::Pipeline(p) => {
                    Bson::Array(p.into_iter().map(Bson::Document).collect())
                }
                _ => return Err(bad("unsupported update")),
            },
            multi: kind == "updateMany",
            upsert,
        },
        "replaceOne" => BulkOp::Update {
            q: to_doc(field("filter")?, "filter")?,
            u: Bson::Document(to_doc(field("replacement")?, "replacement")?),
            multi: false,
            upsert,
        },
        "deleteOne" | "deleteMany" => BulkOp::Delete {
            q: to_doc(field("filter")?, "filter")?,
            limit: i32::from(kind == "deleteOne"),
        },
        other => return Err(bad(&format!("unknown operation `{other}`"))),
    })
}

/// Where an operation runs: a collection, optionally inside a session (transaction).
#[derive(Clone)]
pub struct Target {
    pub client: Client,
    pub db: String,
    pub coll: String,
    pub session: Option<SharedSession>,
    pub format: ResultFormat,
}

macro_rules! with_session {
    ($self:ident, $guard:ident) => {
        let mut $guard = match &$self.session {
            Some(s) => Some(s.lock().await),
            None => None,
        };
    };
}

macro_rules! attach {
    ($action:ident, $guard:ident) => {
        if let Some(g) = $guard.as_mut() {
            $action = $action.session(&mut **g);
        }
    };
}

impl Target {
    fn collection(&self) -> mongodb::Collection<Document> {
        self.client
            .database(&self.db)
            .collection::<Document>(&self.coll)
    }

    fn value(&self, bson: Bson) -> MongoValue {
        MongoValue::new(bson, self.format)
    }

    pub async fn find(
        &self,
        filter: Option<ExtendedJson>,
        options: Option<MongoFindOptions>,
    ) -> MongoResult<MongoValue> {
        let filter = opt_doc(filter, "filter")?;
        let coll = self.collection();
        with_session!(self, guard);
        let found: Vec<Document> = match guard.as_mut() {
            Some(g) => {
                let mut cursor = configure_find(coll.find(filter), options)?
                    .session(&mut **g)
                    .await
                    .map_err(|e| mongo_error("MongoDB find failed", &e))?;
                cursor
                    .stream(g)
                    .try_collect()
                    .await
                    .map_err(|e| mongo_error("MongoDB cursor error", &e))?
            }
            None => configure_find(coll.find(filter), options)?
                .await
                .map_err(|e| mongo_error("MongoDB find failed", &e))?
                .try_collect()
                .await
                .map_err(|e| mongo_error("MongoDB cursor error", &e))?,
        };
        Ok(MongoValue::docs(found, self.format))
    }

    pub async fn find_cursor(
        &self,
        filter: Option<ExtendedJson>,
        options: Option<MongoFindOptions>,
    ) -> MongoResult<Cursor<Document>> {
        if self.session.is_some() {
            return Err(client_error(
                "MONGO_UNSUPPORTED",
                "findCursor is not available on a session-bound collection; use find() inside the transaction",
            ));
        }
        let filter = opt_doc(filter, "filter")?;
        configure_find(self.collection().find(filter), options)?
            .await
            .map_err(|e| mongo_error("MongoDB find failed", &e))
    }

    pub async fn find_one(
        &self,
        filter: Option<ExtendedJson>,
        options: Option<MongoFindOneOptions>,
    ) -> MongoResult<MongoValue> {
        let filter = opt_doc(filter, "filter")?;
        let coll = self.collection();
        let mut action = coll.find_one(filter);
        if let Some(opts) = options {
            if let Some(sort) = opts.sort {
                action = action.sort(to_doc(sort, "sort")?);
            }
            if let Some(projection) = opts.projection {
                action = action.projection(to_doc(projection, "projection")?);
            }
            if let Some(skip) = non_negative(opts.skip, "skip")? {
                action = action.skip(skip);
            }
            if let Some(max) = millis(opts.max_time_ms) {
                action = action.max_time(max);
            }
        }
        with_session!(self, guard);
        attach!(action, guard);
        let found = action
            .await
            .map_err(|e| mongo_error("MongoDB findOne failed", &e))?;
        Ok(self.value(found.map_or(Bson::Null, Bson::Document)))
    }

    pub async fn insert_one(&self, document: ExtendedJson) -> MongoResult<MongoValue> {
        let document = to_doc(document, "insert document")?;
        let coll = self.collection();
        let mut action = coll.insert_one(document);
        with_session!(self, guard);
        attach!(action, guard);
        let res = action
            .await
            .map_err(|e| mongo_error("MongoDB insertOne failed", &e))?;
        Ok(self.value(res.inserted_id))
    }

    pub async fn insert_many(
        &self,
        documents: Vec<ExtendedJson>,
    ) -> MongoResult<MongoInsertManyResult> {
        if documents.is_empty() {
            return Ok(MongoInsertManyResult {
                inserted_count: 0,
                inserted_ids: self.value(Bson::Array(Vec::new())),
            });
        }
        let documents = docs(documents, "insertMany document")?;
        let coll = self.collection();
        let mut action = coll.insert_many(documents);
        with_session!(self, guard);
        attach!(action, guard);
        let res = action
            .await
            .map_err(|e| mongo_error("MongoDB insertMany failed", &e))?;
        let mut ids: Vec<(usize, Bson)> = res.inserted_ids.into_iter().collect();
        ids.sort_by_key(|(i, _)| *i);
        Ok(MongoInsertManyResult {
            inserted_count: u32::try_from(ids.len()).unwrap_or(u32::MAX),
            inserted_ids: self.value(Bson::Array(ids.into_iter().map(|(_, id)| id).collect())),
        })
    }

    pub async fn update(
        &self,
        many: bool,
        filter: ExtendedJson,
        update: ExtendedJson,
        options: Option<MongoUpdateOptions>,
    ) -> MongoResult<MongoUpdateResult> {
        let filter = to_doc(filter, "filter")?;
        let update = update_mods(update)?;
        let (upsert, filters) = match options {
            Some(o) => (o.upsert, array_filters(o.array_filters)?),
            None => (None, None),
        };
        let coll = self.collection();
        with_session!(self, guard);
        let res = if many {
            let mut action = coll.update_many(filter, update);
            if let Some(u) = upsert {
                action = action.upsert(u);
            }
            if let Some(f) = filters {
                action = action.array_filters(f);
            }
            attach!(action, guard);
            action
                .await
                .map_err(|e| mongo_error("MongoDB updateMany failed", &e))?
        } else {
            let mut action = coll.update_one(filter, update);
            if let Some(u) = upsert {
                action = action.upsert(u);
            }
            if let Some(f) = filters {
                action = action.array_filters(f);
            }
            attach!(action, guard);
            action
                .await
                .map_err(|e| mongo_error("MongoDB updateOne failed", &e))?
        };
        Ok(MongoUpdateResult {
            matched_count: res.matched_count as i64,
            modified_count: res.modified_count as i64,
            upserted_id: res.upserted_id.map(|id| self.value(id)),
        })
    }

    pub async fn replace_one(
        &self,
        filter: ExtendedJson,
        replacement: ExtendedJson,
        upsert: Option<bool>,
    ) -> MongoResult<MongoUpdateResult> {
        let filter = to_doc(filter, "filter")?;
        let replacement = to_doc(replacement, "replacement")?;
        let coll = self.collection();
        let mut action = coll.replace_one(filter, replacement);
        if let Some(u) = upsert {
            action = action.upsert(u);
        }
        with_session!(self, guard);
        attach!(action, guard);
        let res = action
            .await
            .map_err(|e| mongo_error("MongoDB replaceOne failed", &e))?;
        Ok(MongoUpdateResult {
            matched_count: res.matched_count as i64,
            modified_count: res.modified_count as i64,
            upserted_id: res.upserted_id.map(|id| self.value(id)),
        })
    }

    pub async fn find_one_and_update(
        &self,
        filter: ExtendedJson,
        update: ExtendedJson,
        options: Option<MongoFindOneAndOptions>,
    ) -> MongoResult<MongoValue> {
        let filter = to_doc(filter, "filter")?;
        let update = update_mods(update)?;
        let coll = self.collection();
        let mut action = coll.find_one_and_update(filter, update);
        if let Some(o) = options {
            if let Some(u) = o.upsert {
                action = action.upsert(u);
            }
            match o.return_document.as_deref() {
                None | Some("before") => {}
                Some("after") => action = action.return_document(ReturnDocument::After),
                Some(other) => {
                    return Err(invalid(format!(
                        "returnDocument must be 'before' or 'after', got '{other}'"
                    )))
                }
            }
            if let Some(sort) = o.sort {
                action = action.sort(to_doc(sort, "sort")?);
            }
            if let Some(projection) = o.projection {
                action = action.projection(to_doc(projection, "projection")?);
            }
            if let Some(f) = array_filters(o.array_filters)? {
                action = action.array_filters(f);
            }
            if let Some(max) = millis(o.max_time_ms) {
                action = action.max_time(max);
            }
        }
        with_session!(self, guard);
        attach!(action, guard);
        let found = action
            .await
            .map_err(|e| mongo_error("MongoDB findOneAndUpdate failed", &e))?;
        Ok(self.value(found.map_or(Bson::Null, Bson::Document)))
    }

    pub async fn find_one_and_delete(
        &self,
        filter: ExtendedJson,
        options: Option<MongoFindOneOptions>,
    ) -> MongoResult<MongoValue> {
        let filter = to_doc(filter, "filter")?;
        let coll = self.collection();
        let mut action = coll.find_one_and_delete(filter);
        if let Some(o) = options {
            if let Some(sort) = o.sort {
                action = action.sort(to_doc(sort, "sort")?);
            }
            if let Some(projection) = o.projection {
                action = action.projection(to_doc(projection, "projection")?);
            }
            if let Some(max) = millis(o.max_time_ms) {
                action = action.max_time(max);
            }
        }
        with_session!(self, guard);
        attach!(action, guard);
        let found = action
            .await
            .map_err(|e| mongo_error("MongoDB findOneAndDelete failed", &e))?;
        Ok(self.value(found.map_or(Bson::Null, Bson::Document)))
    }

    pub async fn delete(&self, many: bool, filter: ExtendedJson) -> MongoResult<i64> {
        let filter = to_doc(filter, "filter")?;
        let coll = self.collection();
        with_session!(self, guard);
        let res = if many {
            let mut action = coll.delete_many(filter);
            attach!(action, guard);
            action
                .await
                .map_err(|e| mongo_error("MongoDB deleteMany failed", &e))?
        } else {
            let mut action = coll.delete_one(filter);
            attach!(action, guard);
            action
                .await
                .map_err(|e| mongo_error("MongoDB deleteOne failed", &e))?
        };
        Ok(res.deleted_count as i64)
    }

    pub async fn count_documents(&self, filter: Option<ExtendedJson>) -> MongoResult<i64> {
        let filter = opt_doc(filter, "filter")?;
        let coll = self.collection();
        let mut action = coll.count_documents(filter);
        with_session!(self, guard);
        attach!(action, guard);
        let count = action
            .await
            .map_err(|e| mongo_error("MongoDB countDocuments failed", &e))?;
        Ok(count as i64)
    }

    pub async fn aggregate(
        &self,
        pipeline: Vec<ExtendedJson>,
        options: Option<MongoAggregateOptions>,
    ) -> MongoResult<MongoValue> {
        let stages = pipeline_docs(pipeline)?;
        let coll = self.collection();
        with_session!(self, guard);

        macro_rules! configure {
            ($action:expr) => {{
                let mut action = $action;
                if let Some(o) = &options {
                    if let Some(b) = o.batch_size {
                        action = action.batch_size(b);
                    }
                    if let Some(max) = millis(o.max_time_ms) {
                        action = action.max_time(max);
                    }
                    if let Some(d) = o.allow_disk_use {
                        action = action.allow_disk_use(d);
                    }
                }
                action
            }};
        }

        let found: Vec<Document> = match guard.as_mut() {
            Some(g) => {
                let mut cursor = configure!(coll.aggregate(stages))
                    .session(&mut **g)
                    .await
                    .map_err(|e| mongo_error("MongoDB aggregate failed", &e))?;
                cursor
                    .stream(g)
                    .try_collect()
                    .await
                    .map_err(|e| mongo_error("MongoDB cursor error", &e))?
            }
            None => configure!(coll.aggregate(stages))
                .await
                .map_err(|e| mongo_error("MongoDB aggregate failed", &e))?
                .try_collect()
                .await
                .map_err(|e| mongo_error("MongoDB cursor error", &e))?,
        };
        Ok(MongoValue::docs(found, self.format))
    }

    pub async fn create_index(
        &self,
        keys: ExtendedJson,
        options: Option<MongoIndexOptions>,
    ) -> MongoResult<String> {
        let keys = to_doc(keys, "index keys")?;
        let mut index_options = IndexOptions::default();
        if let Some(o) = options {
            index_options.name = o.name;
            index_options.unique = o.unique;
            index_options.sparse = o.sparse;
            index_options.expire_after = o
                .expire_after_seconds
                .map(|s| Duration::from_secs(u64::from(s)));
            if let Some(p) = o.partial_filter_expression {
                index_options.partial_filter_expression =
                    Some(to_doc(p, "partialFilterExpression")?);
            }
        }
        let model = IndexModel::builder()
            .keys(keys)
            .options(index_options)
            .build();
        let coll = self.collection();
        let mut action = coll.create_index(model);
        with_session!(self, guard);
        attach!(action, guard);
        let res = action
            .await
            .map_err(|e| mongo_error("MongoDB createIndex failed", &e))?;
        Ok(res.index_name)
    }

    pub async fn list_indexes(&self) -> MongoResult<MongoValue> {
        let coll = self.collection();
        with_session!(self, guard);
        let models: Vec<IndexModel> = match guard.as_mut() {
            Some(g) => {
                let mut cursor = coll
                    .list_indexes()
                    .session(&mut **g)
                    .await
                    .map_err(|e| mongo_error("MongoDB listIndexes failed", &e))?;
                cursor
                    .stream(g)
                    .try_collect()
                    .await
                    .map_err(|e| mongo_error("MongoDB cursor error", &e))?
            }
            None => coll
                .list_indexes()
                .await
                .map_err(|e| mongo_error("MongoDB listIndexes failed", &e))?
                .try_collect()
                .await
                .map_err(|e| mongo_error("MongoDB cursor error", &e))?,
        };
        let docs = models
            .iter()
            .map(|m| {
                mongodb::bson::to_document(m)
                    .map_err(|e| client_error("MONGO_CLIENT", format!("Failed to read index: {e}")))
            })
            .collect::<MongoResult<Vec<_>>>()?;
        Ok(MongoValue::docs(docs, self.format))
    }

    /// `bulkWrite` through the `insert` / `update` / `delete` commands (works on every server
    /// version, unlike the driver's client-level bulk API which needs MongoDB 8). Consecutive
    /// operations of one kind share a command; ordering is preserved when `ordered`.
    pub async fn bulk_write(
        &self,
        ops: Vec<ExtendedJson>,
        options: Option<MongoBulkWriteOptions>,
    ) -> MongoResult<MongoBulkWriteResult> {
        let ordered = options.and_then(|o| o.ordered).unwrap_or(true);
        let mut parsed = Vec::with_capacity(ops.len());
        for (idx, op) in ops.into_iter().enumerate() {
            parsed.push(parse_bulk_op(idx, op)?);
        }
        let (mut inserted, mut matched, mut modified, mut deleted) = (0i64, 0i64, 0i64, 0i64);
        let mut upserted: Vec<(usize, Bson)> = Vec::new();

        let db = self.client.database(&self.db);
        with_session!(self, guard);

        let mut base = 0usize;
        let mut iter = parsed.into_iter().peekable();
        while let Some(first) = iter.next() {
            let kind = first.kind();
            let mut group = vec![first];
            while group.len() < BULK_CHUNK && iter.peek().is_some_and(|n| n.kind() == kind) {
                group.extend(iter.next());
            }
            let len = group.len();
            let command = match kind {
                0 => doc! {
                    "insert": &self.coll,
                    "documents": group.into_iter().filter_map(|o| match o { BulkOp::Insert(d) => Some(Bson::Document(d)), _ => None }).collect::<Vec<_>>(),
                    "ordered": ordered,
                },
                1 => doc! {
                    "update": &self.coll,
                    "updates": group.into_iter().filter_map(|o| match o {
                        BulkOp::Update { q, u, multi, upsert } => Some(Bson::Document(doc! { "q": q, "u": u, "multi": multi, "upsert": upsert })),
                        _ => None,
                    }).collect::<Vec<_>>(),
                    "ordered": ordered,
                },
                _ => doc! {
                    "delete": &self.coll,
                    "deletes": group.into_iter().filter_map(|o| match o {
                        BulkOp::Delete { q, limit } => Some(Bson::Document(doc! { "q": q, "limit": limit })),
                        _ => None,
                    }).collect::<Vec<_>>(),
                    "ordered": ordered,
                },
            };
            let mut action = db.run_command(command);
            attach!(action, guard);
            let reply = action
                .await
                .map_err(|e| mongo_error("MongoDB bulkWrite failed", &e))?;

            if let Ok(errors) = reply.get_array("writeErrors") {
                if let Some(Bson::Document(first)) = errors.first() {
                    let code = first.get_i32("code").unwrap_or(0);
                    let message = first.get_str("errmsg").unwrap_or("write error");
                    let index =
                        base + usize::try_from(first.get_i32("index").unwrap_or(0)).unwrap_or(0);
                    let mut err = CodedError::numeric(
                        i64::from(code),
                        format!("MongoDB bulkWrite failed: {message} (code {code})"),
                    )
                    .with_prop("index", index.to_string());
                    if let Ok(name) = first.get_str("codeName") {
                        err = err.with_prop("codeName", name);
                    } else if code == 11000 {
                        err = err.with_prop("codeName", "DuplicateKey");
                    }
                    return Err(err);
                }
            }
            let n = i64::from(reply.get_i32("n").unwrap_or(0));
            match kind {
                0 => inserted += n,
                1 => {
                    let ups = reply.get_array("upserted").map(|a| a.len()).unwrap_or(0) as i64;
                    matched += n - ups;
                    modified += i64::from(reply.get_i32("nModified").unwrap_or(0));
                    if let Ok(entries) = reply.get_array("upserted") {
                        for entry in entries {
                            if let Bson::Document(e) = entry {
                                let index = base
                                    + usize::try_from(e.get_i32("index").unwrap_or(0)).unwrap_or(0);
                                upserted.push((index, e.get("_id").cloned().unwrap_or(Bson::Null)));
                            }
                        }
                    }
                }
                _ => deleted += n,
            }
            base += len;
        }

        let upserted_count = upserted.len() as i64;
        let ids: Document = upserted
            .into_iter()
            .map(|(i, id)| (i.to_string(), id))
            .collect();
        Ok(MongoBulkWriteResult {
            inserted_count: inserted,
            matched_count: matched,
            modified_count: modified,
            deleted_count: deleted,
            upserted_count,
            upserted_ids: self.value(Bson::Document(ids)),
        })
    }
}
