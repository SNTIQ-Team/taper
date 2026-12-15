use rusqlite::{
    Connection, OpenFlags, params_from_iter,
    types::{Value as SqlValue, ValueRef},
};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path};
use unicode_normalization::UnicodeNormalization;

pub type Result<T> = std::result::Result<T, Error>;
#[derive(Debug)]
pub struct Error {
    pub status: &'static str,
    pub message: String,
    pub details: Value,
}
impl Error {
    pub fn new(status: &'static str, message: impl Into<String>, details: Value) -> Self {
        Self {
            status,
            message: message.into(),
            details,
        }
    }
    pub fn invalid(message: impl Into<String>, args: &[&str]) -> Self {
        Self::new(
            "invalid_argument",
            message,
            json!({"invalid_arguments":args}),
        )
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::new(
            "unavailable",
            "database unavailable",
            json!({"failed_components":["database"]}),
        )
    }
}
pub fn normalize(s: &str) -> String {
    let s = s
        .trim()
        .split(',')
        .next()
        .unwrap_or("")
        .to_lowercase()
        .replace('ä', "ae")
        .replace('ö', "oe")
        .replace('ü', "ue")
        .replace('ß', "ss");
    s.nfkd()
        .filter(char::is_ascii)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
/// Street key for the address → Bezirk table: normalized, "straße"/"strasse"/"str." folded, without
/// dots, hyphens and spaces ("Karl-Marx-Straße" == "karl marx str").
pub fn norm_street(street: &str) -> String {
    let s = street.to_lowercase().replace("straße", "str").replace("strasse", "str");
    normalize(&s).replace("str.", "str").replace(['.', '-', ' ', '\'', ','], "")
}
/// House number with suffix, lower case without spaces ("12 a" == "12a").
pub fn norm_hnr(hnr: &str) -> String {
    hnr.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_lowercase()
}
/// Escape a user-entered place or court name for a SQLite LIKE literal.
pub fn like_literal(text: &str) -> String {
    text.replace('!', "!!")
        .replace('%', "!%")
        .replace('_', "!_")
}
pub fn merged(mut obj: Value, extra: Value) -> Value {
    if let (Some(map), Value::Object(other)) = (obj.as_object_mut(), extra) {
        map.extend(other);
    }
    obj
}

pub struct Store {
    pub db: Connection,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        Ok(Self { db })
    }
    pub fn rows(&self, sql: &str, args: &[Value]) -> Result<Vec<Value>> {
        let values = args.iter().map(|v| match v {
            Value::String(s) => SqlValue::Text(s.clone()),
            Value::Number(n) => n.as_i64().map_or_else(
                || SqlValue::Real(n.as_f64().unwrap_or(0.0)),
                SqlValue::Integer,
            ),
            Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
            _ => SqlValue::Null,
        });
        let mut statement = self.db.prepare(sql)?;
        let names = statement
            .column_names()
            .into_iter()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut cursor = statement.query(params_from_iter(values))?;
        let mut result = Vec::new();
        while let Some(row) = cursor.next()? {
            let mut object = Map::new();
            for (i, name) in names.iter().enumerate() {
                let value = match row.get_ref(i)? {
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(x) => json!(x),
                    ValueRef::Text(b) => json!(std::str::from_utf8(b).map_err(|_| Error::new(
                        "integrity_check_failed",
                        "invalid text in register",
                        json!({})
                    ))?),
                    ValueRef::Null => Value::Null,
                    ValueRef::Blob(_) => {
                        return Err(Error::new(
                            "integrity_check_failed",
                            "unexpected binary column",
                            json!({}),
                        ));
                    }
                };
                object.insert(name.clone(), value);
            }
            result.push(Value::Object(object));
        }
        Ok(result)
    }
    pub fn count(&self, sql: &str, args: &[Value]) -> Result<i64> {
        self.rows(sql, args)?
            .first()
            .and_then(Value::as_object)
            .and_then(|m| m.values().next())
            .and_then(Value::as_i64)
            .ok_or_else(|| {
                Error::new(
                    "integrity_check_failed",
                    "expected integer count",
                    json!({}),
                )
            })
    }
    pub fn snapshot(&self) -> Value {
        let Ok(rows) = self.rows("SELECT key,value FROM build_info", &[]) else {
            return json!({"snapshot_id":null,"built_at":null,"source_snapshots":{},"schema_version":null});
        };
        let info: BTreeMap<_, _> = rows
            .iter()
            .filter_map(|r| Some((r["key"].as_str()?, r["value"].as_str()?)))
            .collect();
        let quote = |s: &str| {
            let mut result = String::new();
            for c in serde_json::to_string(s).unwrap().chars() {
                if c < '\u{7f}' {
                    result.push(c)
                } else {
                    for u in c.encode_utf16(&mut [0; 2]) {
                        result.push_str(&format!("\\u{u:04x}"))
                    }
                }
            }
            result
        };
        let repr = format!(
            "{{{}}}",
            info.iter()
                .map(|(k, v)| format!("{}: {}", quote(k), quote(v)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let digest = format!("{:x}", Sha256::digest(repr));
        let built = info.get("built_at").copied();
        let ts = built
            .unwrap_or("")
            .chars()
            .filter(|c| c.is_ascii_digit() || *c == 'T')
            .take(15)
            .collect::<String>();
        let id = format!(
            "taper-{}Z-{}",
            if ts.is_empty() { "unknown" } else { &ts },
            &digest[..12]
        );
        let sources = info
            .get("snapshots")
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
            .unwrap_or(json!({}));
        json!({"snapshot_id":id,"built_at":built,"source_snapshots":sources,"schema_version":info.get("schema_version")})
    }
}

pub fn envelope(
    operation: &str,
    status: &str,
    scope: &Value,
    snapshot: Value,
    extras: Value,
) -> Value {
    merged(
        json!({"schema_version":2,"operation":operation,"status":status,"request_scope":scope,
        "applied_constraints":{},"ignored_arguments":[],"snapshot_id":snapshot,"temporal":"current_only",
        "temporal_scope":{"mode":"current_only","historical_supported":false,"basis":"latest register observations of this build; no dated assignment intervals are stored, so no historical competence is inferred"},
        "searched":[],"evidence":[],"warnings":[],"failed_components":[],"total":null}),
        extras,
    )
}
