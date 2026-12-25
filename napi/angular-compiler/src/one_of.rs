//! String options that take one of a few values.

use napi::bindgen_prelude::{FromNapiValue, TypeName, ValidateNapiValue};
use napi::{Error, Status, ValueType, sys};
use oxc_angular_compiler::linker::UnknownDeclarationVersionHandling;
use oxc_angular_compiler::{ChangeDetectionStrategy, CompilationMode, ViewEncapsulation};

/// A value of `T` given by its name. Any other string is an error when the
/// function is called, like a value of another type; napi adds the name of the
/// option to it.
pub struct OneOf<T>(pub T);

/// What a string option can say.
pub trait NamedValue: Sized + Copy + 'static {
    /// The names, as the documentation of the option lists them.
    const NAMES: &'static [(&'static str, Self)];

    /// The value of `name`.
    fn named(name: &str) -> Option<Self> {
        Self::NAMES.iter().find(|(known, _)| *known == name).map(|(_, value)| *value)
    }
}

impl NamedValue for CompilationMode {
    const NAMES: &'static [(&'static str, Self)] =
        &[("full", Self::Full), ("partial", Self::Partial)];

    fn named(name: &str) -> Option<Self> {
        Self::NAMES
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| *value)
    }
}

impl NamedValue for ViewEncapsulation {
    const NAMES: &'static [(&'static str, Self)] = &[
        ("Emulated", Self::Emulated),
        ("None", Self::None),
        ("ShadowDom", Self::ShadowDom),
        ("ExperimentalIsolatedShadowDom", Self::ExperimentalIsolatedShadowDom),
    ];
}

/// "Default" is the name of "Eager" before v22. Both are kept: a partial
/// declaration has the one the author wrote.
impl NamedValue for ChangeDetectionStrategy {
    const NAMES: &'static [(&'static str, Self)] =
        &[("OnPush", Self::OnPush), ("Eager", Self::Eager), ("Default", Self::Default)];
}

impl NamedValue for UnknownDeclarationVersionHandling {
    const NAMES: &'static [(&'static str, Self)] =
        &[("ignore", Self::Ignore), ("warn", Self::Warn), ("error", Self::Error)];
}

impl<T> TypeName for OneOf<T> {
    fn type_name() -> &'static str {
        "String"
    }

    fn value_type() -> ValueType {
        ValueType::String
    }
}

impl<T> ValidateNapiValue for OneOf<T> {}

impl<T: NamedValue> FromNapiValue for OneOf<T> {
    unsafe fn from_napi_value(env: sys::napi_env, value: sys::napi_value) -> napi::Result<Self> {
        // SAFETY: the caller gives a valid environment and value.
        let name = unsafe { String::from_napi_value(env, value)? };
        T::named(&name).map(Self).ok_or_else(|| {
            let names: Vec<_> = T::NAMES.iter().map(|(name, _)| format!("'{name}'")).collect();
            let message = format!("Expected one of {}, not '{name}',", names.join(", "));
            Error::new(Status::InvalidArg, message)
        })
    }
}
