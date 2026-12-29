use serde::Serialize;
use serde_json::Value;

/// Bookkeeping that does not count as content. Clients that make the same edit
/// independently must get the same hash.
const NOT_CONTENT: [&str; 4] = ["revision", "created_at", "updated_at", "updated_by"];

/// BLAKE3 over the canonical JSON of an object: sorted keys, no whitespace.
pub fn content_hash<T: Serialize>(object: &T) -> serde_json::Result<String> {
    let mut value = serde_json::to_value(object)?;
    if let Value::Object(fields) = &mut value {
        fields.retain(|name, _| !NOT_CONTENT.contains(&name.as_str()));
    }
    let mut canonical = String::new();
    write_canonical(&value, &mut canonical);
    Ok(format!("blake3:{}", blake3::hash(canonical.as_bytes()).to_hex()))
}

/// Sorts explicitly: serde_json's map order depends on a feature that any
/// dependency can switch on.
fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.iter().collect();
            fields.sort_unstable_by_key(|(name, _)| *name);
            out.push('{');
            for (i, (name, value)) in fields.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::from(name.as_str()).to_string());
                out.push(':');
                write_canonical(value, out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::Project;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn ignores_bookkeeping_but_not_content() {
        let a = Project::new("Shop", Uuid::new_v4());
        let mut b = a.clone();
        b.meta.revision = 9;
        b.meta.updated_by = Uuid::new_v4();
        b.meta.updated_at += time::Duration::hours(1);
        assert_eq!(content_hash(&a).unwrap(), content_hash(&b).unwrap());
        b.name.push('!');
        assert_ne!(content_hash(&a).unwrap(), content_hash(&b).unwrap());
    }

    #[test]
    fn does_not_depend_on_key_order() {
        let mut out = String::new();
        write_canonical(&json!({ "b": [1, { "z": null, "a": "\"" }], "a": true }), &mut out);
        assert_eq!(out, r#"{"a":true,"b":[1,{"a":"\"","z":null}]}"#);
    }

    /// Changing the algorithm would make every synchronized object look modified.
    #[test]
    fn is_stable_across_releases() {
        assert_eq!(
            content_hash(&json!({ "name": "Shop", "revision": 3 })).unwrap(),
            format!("blake3:{}", blake3::hash(br#"{"name":"Shop"}"#).to_hex()),
        );
    }
}
