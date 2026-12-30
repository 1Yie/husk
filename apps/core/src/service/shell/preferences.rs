//! Only an authenticated desktop window reaches this module. The Core settings
//! lock covers reading the latest document, merging one key and publishing it.
use super::*;
use std::collections::BTreeMap;

const KEYS: &[&str] = &[
    "husk.layout.v1",
    "husk.dock.v1",
    "husk.terminal.v1",
    "husk.shortcuts.v1",
    "husk.recent-files.v1",
    "husk.ssh-projects.v1",
    "husk.update.ignored",
    "husk.whats_new.last_seen_version",
];
const LIMIT: u64 = 2 * 1024 * 1024;
type Values = BTreeMap<String, String>;

#[derive(Default, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Document {
    imported: bool,
    values: Values,
}

// Absence of a base is an intentional whole-row write. A missing row
// in a conditional edit is represented by an explicit null value.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Base {
    value: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase", deny_unknown_fields)]
enum Edit {
    Load {
        legacy: Option<Values>,
    },
    Set {
        key: String,
        value: Option<String>,
        base: Option<Base>,
    },
}

pub(super) fn apply(dir: &Path, payload: Value) -> Result<Value> {
    let edit: Edit = serde_json::from_value(payload)?;
    managed::private_dir(dir)?;
    let path = dir.join("preferences.json");
    let mut doc: Document = if path.try_exists()? || path.is_symlink() {
        crate::format::read_json(&path, LIMIT)?
    } else {
        Document::default()
    };
    let response = match edit {
        Edit::Load { legacy } => {
            if doc.imported || legacy.is_none() {
                return Ok(json!(doc.values));
            }
            for (key, value) in legacy.unwrap_or_default() {
                ensure!(KEYS.contains(&key.as_str()), "Unknown desktop preference");
                doc.values.entry(key).or_insert(value);
            }
            // An old WebView must not resurrect a preference after a reset.
            doc.imported = true;
            json!(doc.values)
        }
        Edit::Set { key, value, base } => {
            ensure!(KEYS.contains(&key.as_str()), "Unknown desktop preference");
            if let Some(base) = base {
                let current = doc.values.get(&key);
                if current != base.value.as_ref() {
                    return Ok(json!({ "conflict": current }));
                }
            }
            if let Some(value) = value {
                doc.values.insert(key, value);
            } else {
                doc.values.remove(&key);
            }
            Value::Null
        }
    };
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(file.as_file_mut(), &doc)?;
    ensure!(
        file.as_file().metadata()?.len() <= LIMIT,
        "Desktop preferences too large"
    );
    file.as_file().sync_all()?;
    file.persist(path)?;
    crate::format::sync(dir)?;
    Ok(response)
}
