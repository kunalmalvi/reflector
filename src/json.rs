//! Typed records stored as JSON.
//!
//! Decoding is lenient so files written by older or newer versions keep working: a missing or
//! mistyped field takes its default, and fields this version does not know are written back.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

pub trait Field: Sized {
    fn decode(value: &Value) -> Option<Self>;
    fn encode(&self) -> Value;
}

impl Field for String {
    fn decode(value: &Value) -> Option<Self> {
        value.as_str().map(str::to_owned)
    }
    fn encode(&self) -> Value {
        Value::String(self.clone())
    }
}

impl Field for i64 {
    fn decode(value: &Value) -> Option<Self> {
        value.as_i64().or_else(|| value.as_f64().map(|f| f as i64))
    }
    fn encode(&self) -> Value {
        Value::from(*self)
    }
}

impl Field for bool {
    fn decode(value: &Value) -> Option<Self> {
        value.as_bool()
    }
    fn encode(&self) -> Value {
        Value::Bool(*self)
    }
}

impl<T: Field> Field for Option<T> {
    fn decode(value: &Value) -> Option<Self> {
        if value.is_null() {
            Some(None)
        } else {
            T::decode(value).map(Some)
        }
    }
    fn encode(&self) -> Value {
        self.as_ref().map_or(Value::Null, Field::encode)
    }
}

impl<T: Field> Field for Vec<T> {
    fn decode(value: &Value) -> Option<Self> {
        value.as_array().map(|a| a.iter().filter_map(T::decode).collect())
    }
    fn encode(&self) -> Value {
        Value::Array(self.iter().map(Field::encode).collect())
    }
}

impl<T: Field> Field for BTreeMap<String, T> {
    fn decode(value: &Value) -> Option<Self> {
        value.as_object().map(|o| {
            o.iter()
                .filter_map(|(k, v)| T::decode(v).map(|v| (k.clone(), v)))
                .collect()
        })
    }
    fn encode(&self) -> Value {
        Value::Object(self.iter().map(|(k, v)| (k.clone(), v.encode())).collect::<Map<_, _>>())
    }
}

/// Declares a struct with a `Default` and a lenient [`Field`] implementation.
/// `name as "key": Type = default` stores a field under another JSON key.
macro_rules! record {
    ($(#[$meta:meta])* pub struct $name:ident {
        $($field:ident $(as $key:literal)? : $ty:ty $(= $default:expr)?),* $(,)?
    }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            $(pub $field: $ty,)*
            pub extra: serde_json::Map<String, serde_json::Value>,
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: record!(@default $($default)?),)* extra: serde_json::Map::new() }
            }
        }

        impl $crate::json::Field for $name {
            fn decode(value: &serde_json::Value) -> Option<Self> {
                let map = value.as_object()?;
                let mut out = Self::default();
                $(
                    if let Some(found) = map.get(record!(@key $field $($key)?)) {
                        if let Some(decoded) = <$ty as $crate::json::Field>::decode(found) {
                            out.$field = decoded;
                        }
                    }
                )*
                // Only unknown fields are copied: copying the whole object at every level of a long
                // session costs more than reading it.
                let known = [$(record!(@key $field $($key)?)),*];
                out.extra = map
                    .iter()
                    .filter(|(key, _)| !known.contains(&key.as_str()))
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect();
                Some(out)
            }

            fn encode(&self) -> serde_json::Value {
                let mut map = self.extra.clone();
                $(
                    map.insert(record!(@key $field $($key)?).to_owned(), $crate::json::Field::encode(&self.$field));
                )*
                serde_json::Value::Object(map)
            }
        }
    };
    (@default) => { Default::default() };
    (@default $default:expr) => { $default };
    (@key $field:ident) => { stringify!($field) };
    (@key $field:ident $key:literal) => { $key };
}

/// Declares an enum stored as a string. The first variant is the default.
macro_rules! str_enum {
    ($(#[$meta:meta])* pub enum $name:ident { $first:ident = $first_text:literal $(, $variant:ident = $text:literal)* $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
        pub enum $name {
            #[default]
            $first,
            $($variant,)*
        }

        impl $name {
            pub const ALL: &'static [$name] = &[$name::$first $(, $name::$variant)*];

            pub fn as_str(self) -> &'static str {
                match self {
                    $name::$first => $first_text,
                    $($name::$variant => $text,)*
                }
            }

            pub fn parse(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|v| v.as_str() == text)
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.pad(self.as_str())
            }
        }

        impl $crate::json::Field for $name {
            fn decode(value: &serde_json::Value) -> Option<Self> {
                value.as_str().and_then(Self::parse)
            }
            fn encode(&self) -> serde_json::Value {
                serde_json::Value::String(self.as_str().to_owned())
            }
        }
    };
}
