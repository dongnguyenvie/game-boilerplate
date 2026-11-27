use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use crate::{MailError, Mailer, Message};

/// Values of a template: the keys of its props in `packages/email` (`code`, `locale`, ...).
pub type Data = BTreeMap<String, Value>;

/// A mail ready to hand to a mailer.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub subject: String,
    pub html: String,
    pub text: String,
}

#[derive(Debug, Clone, Deserialize)]
struct Entry {
    dir: String,
    dims: Vec<String>,
    keys: Vec<String>,
}

// `EMBEDDED`: the files of `templates/gen` when the crate was built (`build.rs`).
include!(concat!(env!("OUT_DIR"), "/templates.rs"));

/// Renders templates by name and data. The files are held in memory: embedded in the binary
/// ([`Renderer::embedded`], what the processes use) or read once from a folder ([`Renderer::new`]).
#[derive(Debug, Clone)]
pub struct Renderer {
    files: Arc<BTreeMap<String, String>>,
    manifest: Arc<BTreeMap<String, Entry>>,
}

impl Renderer {
    /// The templates embedded at build time: no path of the build machine is read at
    /// run time, so the binary renders the same mail wherever it runs.
    pub fn embedded() -> Self {
        Self::from_files(
            EMBEDDED
                .iter()
                .map(|(path, body)| ((*path).to_owned(), (*body).to_owned())),
        )
    }

    /// Reads every template under `root` once (tests, a fresh export); a missing manifest leaves
    /// the renderer empty (`NotGenerated` on use, refused by [`Renderer::ensure`]).
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let mut files = Vec::new();
        read_dir(&root, &root, &mut files);
        Self::from_files(files)
    }

    fn from_files(files: impl IntoIterator<Item = (String, String)>) -> Self {
        let files: BTreeMap<String, String> = files.into_iter().collect();
        let manifest = files
            .get("manifest.json")
            .and_then(|raw| serde_json::from_str::<BTreeMap<String, Entry>>(raw).ok())
            .unwrap_or_default();
        Self {
            files: Arc::new(files),
            manifest: Arc::new(manifest),
        }
    }

    /// Whether the template exists.
    pub fn has(&self, name: &str) -> bool {
        self.manifest.contains_key(name)
    }

    /// The boot check: every template in `names` is in the manifest with its files, or
    /// the error names the ones missing, so a build without the export never boots and fails each
    /// mail later.
    pub fn ensure(&self, names: &[&str]) -> Result<(), MailError> {
        let missing: Vec<String> = names
            .iter()
            .filter(|name| {
                self.manifest.get(**name).is_none_or(|e| {
                    let prefix = format!("{}/", e.dir);
                    !self.files.keys().any(|f| f.starts_with(&prefix))
                })
            })
            .map(|name| (*name).to_owned())
            .collect();
        if missing.is_empty() {
            Ok(())
        } else {
            Err(MailError::Missing(missing))
        }
    }

    /// Fills the template. Keys the caller leaves out render empty.
    pub fn render(&self, name: &str, data: &Data) -> Result<Rendered, MailError> {
        let Some(e) = self.manifest.get(name) else {
            return Err(if self.manifest.is_empty() {
                MailError::NotGenerated
            } else {
                MailError::UnknownTemplate(name.to_owned())
            });
        };
        let stem = format!("{}/{}", e.dir, variant(e, data));
        let html = self.exec(&format!("{stem}.html"), data, e)?;
        let text = self.exec(&format!("{stem}.txt"), data, e)?;
        let subject = self.exec(&format!("{stem}_subject.txt"), data, e)?;
        Ok(Rendered {
            subject: subject.trim().to_owned(),
            html,
            text,
        })
    }

    fn exec(&self, file: &str, data: &Data, e: &Entry) -> Result<String, MailError> {
        let raw = self
            .files
            .get(file)
            .ok_or_else(|| MailError::TemplateFile {
                file: file.to_owned(),
                source: std::io::Error::from(std::io::ErrorKind::NotFound),
            })?;
        let mut vals: BTreeMap<&str, String> =
            e.keys.iter().map(|k| (k.as_str(), String::new())).collect();
        for (k, v) in data {
            vals.insert(k.as_str(), display(v));
        }
        Ok(substitute(raw, &vals))
    }
}

/// The text files under `dir`, keyed by their path relative to `root` with '/'.
fn read_dir(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            read_dir(root, &path, out);
            continue;
        }
        let (Ok(rel), Ok(body)) = (path.strip_prefix(root), std::fs::read_to_string(&path)) else {
            continue;
        };
        let rel = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        out.push((rel, body));
    }
}

fn display(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The file stem of `data`: the values of the template's dims joined by `_`.
fn variant(e: &Entry, data: &Data) -> String {
    let get = |k: &str| data.get(k).map(display).unwrap_or_default();
    let parts: Vec<String> = e
        .dims
        .iter()
        .map(|d| match d.as_str() {
            "locale" => {
                if get("locale") == "vi" {
                    "vi".to_owned()
                } else {
                    "en".to_owned()
                }
            }
            other => get(other),
        })
        .collect();
    if parts.is_empty() {
        "default".to_owned()
    } else {
        parts.join("_")
    }
}

/// HTML-escapes a value; line breaks become `<br>`.
fn esc(v: &str) -> String {
    v.replace("\r\n", "\n")
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&#34;")
        .replace('\'', "&#39;")
        .replace('\n', "<br>")
}

/// Replaces `{{esc .key}}` (escaped) and `{{.key}}` (raw) placeholders; unknown keys render empty.
fn substitute(raw: &str, vals: &BTreeMap<&str, String>) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            out.push_str(&rest[start..]);
            return out;
        };
        let action = after[..end].trim();
        let (escape, key) = match action.strip_prefix("esc ") {
            Some(k) => (true, k.trim()),
            None => (false, action),
        };
        match key.strip_prefix('.') {
            Some(k) => {
                let v = vals.get(k).map(String::as_str).unwrap_or("");
                out.push_str(&if escape { esc(v) } else { v.to_owned() });
            }
            None => out.push_str(&rest[start..start + 2 + end + 2]),
        }
        rest = &after[end + 2..];
    }
    out.push_str(rest);
    out
}

/// Renders a template and sends it through a [`Mailer`].
#[derive(Clone)]
pub struct TemplatedMailer {
    renderer: Renderer,
    mailer: Arc<dyn Mailer>,
}

impl TemplatedMailer {
    pub fn new(renderer: Renderer, mailer: Arc<dyn Mailer>) -> Self {
        Self { renderer, mailer }
    }

    /// The renderer, for previews.
    pub fn renderer(&self) -> &Renderer {
        &self.renderer
    }

    /// Renders `template` with `data` and sends it to one address.
    pub async fn send(&self, template: &str, to: &str, data: &Data) -> Result<(), MailError> {
        let r = self.renderer.render(template, data)?;
        let message = Message {
            to: vec![to.to_owned()],
            subject: r.subject,
            html: r.html,
            text: r.text,
            ..Message::default()
        };
        self.mailer.send(&message).await
    }
}
