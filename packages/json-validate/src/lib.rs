use jsonschema::Validator;
use napi::bindgen_prelude::*;
use napi_derive::napi;

#[napi(object)]
pub struct ValidationIssue {
    pub path: String,
    pub message: String,
}

#[napi(object)]
pub struct ValidationResult {
    pub valid: bool,
    pub errors: Vec<ValidationIssue>,
}

/// A compiled JSON Schema validator held in native Rust memory for fast repeated validation.
#[napi]
pub struct CompiledSchema {
    validator: Validator,
}

#[napi]
impl CompiledSchema {
    #[napi(constructor)]
    pub fn new(schema: serde_json::Value) -> Result<Self> {
        let validator = jsonschema::validator_for(&schema)
            .map_err(|e| Error::from_reason(format!("Invalid JSON Schema: {e}")))?;
        Ok(Self { validator })
    }

    /// Validate a raw JSON string in Rust without first allocating a JS object tree in V8.
    #[napi]
    pub fn validate_json_str(&self, json_str: String) -> Result<ValidationResult> {
        let instance: serde_json::Value = serde_json::from_str(&json_str)
            .map_err(|e| Error::from_reason(format!("Invalid JSON: {e}")))?;
        Ok(self.validate_value(&instance))
    }

    /// Validate an already-parsed JS value against the compiled schema.
    #[napi]
    pub fn validate(&self, value: serde_json::Value) -> ValidationResult {
        self.validate_value(&value)
    }

    fn validate_value(&self, instance: &serde_json::Value) -> ValidationResult {
        let errors: Vec<ValidationIssue> = self
            .validator
            .iter_errors(instance)
            .map(|err| ValidationIssue {
                path: err.instance_path.to_string(),
                message: err.to_string(),
            })
            .collect();

        ValidationResult {
            valid: errors.is_empty(),
            errors,
        }
    }
}
