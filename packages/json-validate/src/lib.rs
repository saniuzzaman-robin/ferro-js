use ferro_core::Json;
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
    #[napi(constructor, catch_unwind)]
    pub fn new(#[napi(ts_arg_type = "any")] schema: Json) -> Result<Self> {
        let validator = jsonschema::validator_for(&schema.0)
            .map_err(|e| Error::from_reason(format!("Invalid JSON Schema: {e}")))?;
        Ok(Self { validator })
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
            .map(|err| ValidationIssue {
                path: err.instance_path.to_string(),
                message: err.to_string(),
            })
            .collect();

        ValidationResult {
            valid: false,
            errors,
        }
    }
}
