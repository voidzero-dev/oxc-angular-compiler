//! A string argument that is read as UTF-16.

use std::ops::Deref;

use napi::bindgen_prelude::{self, FromNapiValue, TypeName, ValidateNapiValue};
use napi::{ValueType, sys};

/// napi's type of the same name, whose error for a value of another type does
/// not say what it got. Here it is the error of a `String`, which does.
pub struct Utf16String(pub bindgen_prelude::Utf16String);

impl Deref for Utf16String {
    type Target = [u16];

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl TypeName for Utf16String {
    fn type_name() -> &'static str {
        "String"
    }

    fn value_type() -> ValueType {
        ValueType::String
    }
}

impl ValidateNapiValue for Utf16String {}

impl FromNapiValue for Utf16String {
    unsafe fn from_napi_value(env: sys::napi_env, value: sys::napi_value) -> napi::Result<Self> {
        // SAFETY: the caller gives a valid environment and value.
        let text = unsafe { bindgen_prelude::Utf16String::from_napi_value(env, value) };
        text.map(Self).map_err(|error| {
            // SAFETY: as above.
            unsafe { String::from_napi_value(env, value) }.err().unwrap_or(error)
        })
    }
}
