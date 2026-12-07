use std::collections::BTreeMap;

use crate::{Result, SourceAssetError};

use super::invalid;

#[derive(Debug, Clone, PartialEq)]
pub enum Kv3Value {
    Null,
    Bool(bool),
    Integer(i64),
    Unsigned(u64),
    Float(f64),
    String(String),
    Blob(Vec<u8>),
    Array(Vec<Self>),
    Object(BTreeMap<String, Self>),
}

/// Typed access to decoded data. Compiled resources store one field with
/// whichever numeric width fits its value, so the numeric accessors convert
/// between widths and fail only when a value does not fit.
impl Kv3Value {
    /// The named member, or `None` when this is not an object or lacks the key.
    pub fn get(&self, name: &str) -> Option<&Self> {
        match self {
            Self::Object(object) => object.get(name),
            _ => None,
        }
    }

    /// A member the caller requires.
    pub fn field(&self, name: &str) -> Result<&Self> {
        self.object()?
            .get(name)
            .ok_or_else(|| invalid(format!("missing field {name}")))
    }

    pub fn object(&self) -> Result<&BTreeMap<String, Self>> {
        match self {
            Self::Object(object) => Ok(object),
            other => Err(other.mismatch("object")),
        }
    }

    pub fn array(&self) -> Result<&[Self]> {
        match self {
            Self::Array(array) => Ok(array),
            other => Err(other.mismatch("array")),
        }
    }

    pub fn string(&self) -> Result<&str> {
        match self {
            Self::String(value) => Ok(value),
            other => Err(other.mismatch("string")),
        }
    }

    pub fn blob(&self) -> Result<&[u8]> {
        match self {
            Self::Blob(value) => Ok(value),
            other => Err(other.mismatch("binary blob")),
        }
    }

    pub fn boolean(&self) -> Result<bool> {
        match self {
            Self::Bool(value) => Ok(*value),
            other => Err(other.mismatch("boolean")),
        }
    }

    pub fn integer(&self) -> Result<i64> {
        match self {
            Self::Integer(value) => Ok(*value),
            Self::Unsigned(value) => {
                i64::try_from(*value).map_err(|_| invalid("integer exceeds the signed range"))
            }
            other => Err(other.mismatch("integer")),
        }
    }

    pub fn unsigned(&self) -> Result<u64> {
        match self {
            Self::Unsigned(value) => Ok(*value),
            Self::Integer(value) => {
                u64::try_from(*value).map_err(|_| invalid("unexpected negative integer"))
            }
            other => Err(other.mismatch("integer")),
        }
    }

    /// A non-negative integer used to address a table or block.
    pub fn index(&self) -> Result<usize> {
        usize::try_from(self.unsigned()?).map_err(|_| invalid("index is not representable"))
    }

    #[allow(
        clippy::cast_precision_loss,
        reason = "integers stored in float fields are small authored constants"
    )]
    pub fn float(&self) -> Result<f64> {
        match self {
            Self::Float(value) => Ok(*value),
            Self::Integer(value) => Ok(*value as f64),
            Self::Unsigned(value) => Ok(*value as f64),
            other => Err(other.mismatch("number")),
        }
    }

    /// A fixed-length numeric array such as a position, colour or matrix row.
    /// Range and finiteness rules belong to the caller.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "compiled vectors are authored in single precision"
    )]
    pub fn vector<const N: usize>(&self) -> Result<[f32; N]> {
        let values = self.array()?;
        if values.len() != N {
            return Err(invalid(format!(
                "expected {N} components, got {}",
                values.len()
            )));
        }
        let mut vector = [0.0; N];
        for (component, value) in vector.iter_mut().zip(values) {
            *component = value.float()? as f32;
        }
        Ok(vector)
    }

    fn mismatch(&self, expected: &str) -> SourceAssetError {
        let actual = match self {
            Self::Null => "null",
            Self::Bool(_) => "boolean",
            Self::Integer(_) | Self::Unsigned(_) => "integer",
            Self::Float(_) => "float",
            Self::String(_) => "string",
            Self::Blob(_) => "binary blob",
            Self::Array(_) => "array",
            Self::Object(_) => "object",
        };
        invalid(format!("expected {expected}, got {actual}"))
    }
}
