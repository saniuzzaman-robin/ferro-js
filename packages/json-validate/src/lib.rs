use ferro_core::Json;
use jsonschema::{Resource, Validator};
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct ValidationIssue {
    /// JSON Pointer to the failing value in the instance.
    pub path: String,
    pub message: String,
    /// The schema keyword that failed (e.g. `"type"`, `"required"`).
    pub keyword: String,
    /// JSON Pointer to the failing keyword in the schema.
    pub schema_path: String,
}

#[napi(object)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<ValidationIssue>,
}

#[napi(object)]
pub struct CompiledSchemaOptions {
    /// Enforce `format` keywords such as `email`, `uri` and `date-time` (default: false, i.e.
    /// formats are annotations only, as the specification's default for newer drafts).
    pub validate_formats: Option<bool>,
    /// Maximum number of errors collected by `validate*` (default: 100).
    pub max_errors: Option<u32>,
    /// Additional schemas that `$ref` can point to, keyed by absolute URI.
    #[napi(ts_type = "Record<string, any>")]
    pub schemas: Option<Json>,
}

const DEFAULT_MAX_ERRORS: usize = 100;

/// A compiled JSON Schema validator held in native Rust memory for fast repeated validation.
#[napi]
pub struct CompiledSchema {
    validator: Validator,
    max_errors: usize,
}

#[napi]
impl CompiledSchema {
    #[napi(constructor, catch_unwind)]
    pub fn new(
        #[napi(ts_arg_type = "any")] schema: Json,
        options: Option<CompiledSchemaOptions>,
    ) -> Result<Self> {
        let mut builder = jsonschema::options();
        let mut max_errors = DEFAULT_MAX_ERRORS;
        if let Some(opts) = options {
            builder = builder.should_validate_formats(opts.validate_formats.unwrap_or(false));
            if let Some(n) = opts.max_errors {
                max_errors = n as usize;
            }
            if let Some(Json(schemas)) = opts.schemas {
                let serde_json::Value::Object(map) = schemas else {
                    return Err(Error::from_reason(
                        "'schemas' must be an object mapping URIs to schemas",
                    ));
                };
                for (uri, doc) in map {
                    let resource = Resource::from_contents(doc).map_err(|e| {
                        Error::from_reason(format!("Invalid schema registered for '{uri}': {e}"))
                    })?;
                    builder = builder.with_resource(uri, resource);
                }
            }
        }
        let validator = builder
            .build(&schema.0)
            .map_err(|e| Error::from_reason(format!("Invalid JSON Schema: {e}")))?;
        Ok(Self {
            validator,
            max_errors,
        })
    }

    /// Fast boolean check on a raw JSON string (short-circuits on first error, zero error formatting).
    #[napi(catch_unwind)]
    pub fn is_valid_json_str(&self, json_str: String) -> Result<bool> {
        let instance: serde_json::Value = serde_json::from_str(&json_str)
            .map_err(|e| Error::from_reason(format!("Invalid JSON: {e}")))?;
        Ok(self.validator.is_valid(&instance))
    }

    /// Fast boolean check on an already-parsed JS value (short-circuits on first error).
    #[napi(catch_unwind)]
    pub fn is_valid(&self, #[napi(ts_arg_type = "any")] value: Json) -> bool {
        self.validator.is_valid(&value.0)
    }

    /// Validate a raw JSON string in Rust without first allocating a JS object tree in V8.
    #[napi(catch_unwind)]
    pub fn validate_json_str(&self, json_str: String) -> Result<ValidationResult> {
        let instance: serde_json::Value = serde_json::from_str(&json_str)
            .map_err(|e| Error::from_reason(format!("Invalid JSON: {e}")))?;
        Ok(self.validate_value(&instance))
    }

    /// Validate an already-parsed JS value against the compiled schema.
    #[napi(catch_unwind)]
    pub fn validate(&self, #[napi(ts_arg_type = "any")] value: Json) -> ValidationResult {
        self.validate_value(&value.0)
    }

    fn validate_value(&self, instance: &serde_json::Value) -> ValidationResult {
        if self.validator.is_valid(instance) {
            return ValidationResult {
                valid: true,
                errors: Vec::new(),
            };
        }

        let errors: Vec<ValidationIssue> = self
            .validator
            .iter_errors(instance)
            .take(self.max_errors)
            .map(|err| {
                let schema_path = err.schema_path.to_string();
                let keyword = schema_path
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned();
                ValidationIssue {
                    path: err.instance_path.to_string(),
                    message: err.to_string(),
                    keyword,
                    schema_path,
                }
            })
            .collect();

        ValidationResult {
            valid: false,
            errors,
        }
    }
}
