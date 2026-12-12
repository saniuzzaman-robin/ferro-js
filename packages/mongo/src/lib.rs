use futures::TryStreamExt;
use mongodb::bson::{doc, Document};
use mongodb::options::ClientOptions;
use mongodb::Client;
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct MongoConnectOptions {
    pub app_name: Option<String>,
    pub max_pool_size: Option<u32>,
}

#[napi(object)]
pub struct MongoFindOptions {
    pub limit: Option<i64>,
    pub skip: Option<i64>,
    pub sort: Option<serde_json::Value>,
    pub projection: Option<serde_json::Value>,
}

#[napi(object)]
pub struct MongoUpdateResult {
    pub matched_count: i64,
    pub modified_count: i64,
}

/// Deserialize a JS/JSON value into a BSON `Document`, properly honoring MongoDB Extended JSON
/// (`{"$oid": "..."}`, `{"$date": ...}`, etc.) so queries by `_id` work as expected.
fn json_to_doc(value: Option<serde_json::Value>, label: &str) -> Result<Document> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(Document::new()),
        Some(v) => serde_json::from_value::<Document>(v)
            .map_err(|e| Error::from_reason(format!("Invalid MongoDB {label} document: {e}"))),
    }
}

fn doc_to_json(doc: Document) -> Result<serde_json::Value> {
    serde_json::to_value(doc)
        .map_err(|e| Error::from_reason(format!("Failed to convert BSON document to JSON: {e}")))
}

/// Multi-threaded native MongoDB client backed by the official Rust `mongodb` driver + `tokio`.
#[napi]
pub struct MongoClient {
    client: Client,
}

#[napi]
impl MongoClient {
    /// Connect to a MongoDB cluster using a `mongodb://` or `mongodb+srv://` URI.
    #[napi(factory, catch_unwind)]
    pub async fn connect(uri: String, options: Option<MongoConnectOptions>) -> Result<Self> {
        let mut client_options = ClientOptions::parse(&uri)
            .await
            .map_err(|e| Error::from_reason(format!("Invalid MongoDB URI: {e}")))?;

        if let Some(opts) = options {
            if let Some(app_name) = opts.app_name {
                client_options.app_name = Some(app_name);
            }
            if let Some(max_pool) = opts.max_pool_size {
                client_options.max_pool_size = Some(max_pool);
            }
        }

        let client = Client::with_options(client_options)
            .map_err(|e| Error::from_reason(format!("Failed to initialize MongoDB client: {e}")))?;

        Ok(Self { client })
    }

    #[napi(catch_unwind)]
    pub async fn ping(&self, db_name: Option<String>) -> Result<bool> {
        let db = self.client.database(db_name.as_deref().unwrap_or("admin"));
        db.run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB ping failed: {e}")))?;
        Ok(true)
    }

    #[napi(catch_unwind)]
    pub async fn find(
        &self,
        db_name: String,
        collection_name: String,
        filter: Option<serde_json::Value>,
        options: Option<MongoFindOptions>,
    ) -> Result<Vec<serde_json::Value>> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);

        let filter_doc = json_to_doc(filter, "filter")?;
        let mut action = coll.find(filter_doc);

        if let Some(opts) = options {
            if let Some(limit) = opts.limit {
                action = action.limit(limit);
            }
            if let Some(skip) = opts.skip {
                if skip < 0 {
                    return Err(Error::from_reason("skip must be >= 0"));
                }
                action = action.skip(skip as u64);
            }
            if let Some(sort) = opts.sort {
                action = action.sort(json_to_doc(Some(sort), "sort")?);
            }
            if let Some(proj) = opts.projection {
                action = action.projection(json_to_doc(Some(proj), "projection")?);
            }
        }

        let cursor = action
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB find failed: {e}")))?;

        let docs: Vec<Document> = cursor
            .try_collect()
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB cursor error: {e}")))?;

        docs.into_iter().map(doc_to_json).collect()
    }

    #[napi(catch_unwind)]
    pub async fn find_one(
        &self,
        db_name: String,
        collection_name: String,
        filter: Option<serde_json::Value>,
    ) -> Result<Option<serde_json::Value>> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);

        let filter_doc = json_to_doc(filter, "filter")?;
        let found = coll
            .find_one(filter_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB findOne failed: {e}")))?;

        match found {
            Some(d) => Ok(Some(doc_to_json(d)?)),
            None => Ok(None),
        }
    }

    #[napi(catch_unwind)]
    pub async fn insert_one(
        &self,
        db_name: String,
        collection_name: String,
        document: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let doc = json_to_doc(Some(document), "insert")?;
        let res = coll
            .insert_one(doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB insertOne failed: {e}")))?;
        serde_json::to_value(res.inserted_id)
            .map_err(|e| Error::from_reason(format!("Failed to serialize insertedId: {e}")))
    }

    #[napi(catch_unwind)]
    pub async fn insert_many(
        &self,
        db_name: String,
        collection_name: String,
        documents: Vec<serde_json::Value>,
    ) -> Result<u32> {
        if documents.is_empty() {
            return Ok(0);
        }
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let mut docs = Vec::with_capacity(documents.len());
        for d in documents {
            docs.push(json_to_doc(Some(d), "insertMany")?);
        }
        let res = coll
            .insert_many(docs)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB insertMany failed: {e}")))?;
        Ok(res.inserted_ids.len() as u32)
    }

    #[napi(catch_unwind)]
    pub async fn update_one(
        &self,
        db_name: String,
        collection_name: String,
        filter: serde_json::Value,
        update: serde_json::Value,
    ) -> Result<MongoUpdateResult> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let filter_doc = json_to_doc(Some(filter), "filter")?;
        let update_doc = json_to_doc(Some(update), "update")?;
        let res = coll
            .update_one(filter_doc, update_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB updateOne failed: {e}")))?;
        Ok(MongoUpdateResult {
            matched_count: res.matched_count as i64,
            modified_count: res.modified_count as i64,
        })
    }

    #[napi(catch_unwind)]
    pub async fn update_many(
        &self,
        db_name: String,
        collection_name: String,
        filter: serde_json::Value,
        update: serde_json::Value,
    ) -> Result<MongoUpdateResult> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let filter_doc = json_to_doc(Some(filter), "filter")?;
        let update_doc = json_to_doc(Some(update), "update")?;
        let res = coll
            .update_many(filter_doc, update_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB updateMany failed: {e}")))?;
        Ok(MongoUpdateResult {
            matched_count: res.matched_count as i64,
            modified_count: res.modified_count as i64,
        })
    }

    #[napi(catch_unwind)]
    pub async fn delete_one(
        &self,
        db_name: String,
        collection_name: String,
        filter: serde_json::Value,
    ) -> Result<i64> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let filter_doc = json_to_doc(Some(filter), "filter")?;
        let res = coll
            .delete_one(filter_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB deleteOne failed: {e}")))?;
        Ok(res.deleted_count as i64)
    }

    #[napi(catch_unwind)]
    pub async fn delete_many(
        &self,
        db_name: String,
        collection_name: String,
        filter: serde_json::Value,
    ) -> Result<i64> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let filter_doc = json_to_doc(Some(filter), "filter")?;
        let res = coll
            .delete_many(filter_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB deleteMany failed: {e}")))?;
        Ok(res.deleted_count as i64)
    }

    #[napi(catch_unwind)]
    pub async fn count_documents(
        &self,
        db_name: String,
        collection_name: String,
        filter: Option<serde_json::Value>,
    ) -> Result<i64> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let filter_doc = json_to_doc(filter, "filter")?;
        let count = coll
            .count_documents(filter_doc)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB countDocuments failed: {e}")))?;
        Ok(count as i64)
    }

    #[napi(catch_unwind)]
    pub async fn aggregate(
        &self,
        db_name: String,
        collection_name: String,
        pipeline: Vec<serde_json::Value>,
    ) -> Result<Vec<serde_json::Value>> {
        let coll = self
            .client
            .database(&db_name)
            .collection::<Document>(&collection_name);
        let mut stages = Vec::with_capacity(pipeline.len());
        for stage in pipeline {
            stages.push(json_to_doc(Some(stage), "pipeline stage")?);
        }
        let cursor = coll
            .aggregate(stages)
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB aggregate failed: {e}")))?;
        let docs: Vec<Document> = cursor
            .try_collect()
            .await
            .map_err(|e| Error::from_reason(format!("MongoDB cursor error: {e}")))?;
        docs.into_iter().map(doc_to_json).collect()
    }
}
