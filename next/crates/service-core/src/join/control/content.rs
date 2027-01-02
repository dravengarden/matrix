//! The `content` of a message: the blocks of the old Matrix as the text and
//! the attachments which a prompt has here.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

/// What the session gets to read.
pub struct Message {
    pub text: String,
    files: Vec<File>,
}

struct File {
    kind: UploadKind,
    name: String,
    media: String,
    bytes: Vec<u8>,
}

impl Message {
    /// As before, blocks replace the text. A message without a text block
    /// keeps its text, because a prompt needs one here.
    pub fn new(text: &str, content: &[Value]) -> Result<Self, String> {
        let (mut texts, mut files) = (Vec::new(), Vec::new());
        for block in content {
            match block["type"].as_str() {
                Some("text") => {
                    texts.push(block["text"].as_str().ok_or("a text block needs text")?)
                }
                Some("image") => files.push(File {
                    kind: UploadKind::Image,
                    name: "image".into(),
                    media: block["mimeType"].as_str().unwrap_or_default().into(),
                    bytes: data(&block["data"])?,
                }),
                Some("resource") => files.push(resource(&block["resource"])?),
                _ => return Err("content takes blocks of type text, image and resource".into()),
            }
        }
        if files.len() > 8 {
            return Err("content takes at most 8 images and resources".into());
        }
        Ok(Self {
            text: if texts.is_empty() {
                text.to_owned()
            } else {
                texts.join("\n\n")
            },
            files,
        })
    }

    pub fn only_text(&self) -> bool {
        self.files.is_empty()
    }
}

fn data(value: &Value) -> Result<Vec<u8>, String> {
    value
        .as_str()
        .and_then(|data| STANDARD.decode(data).ok())
        .filter(|bytes| !bytes.is_empty())
        .ok_or_else(|| "a block needs base64 data".into())
}

fn resource(value: &Value) -> Result<File, String> {
    let name = value["uri"]
        .as_str()
        .and_then(|uri| uri.rsplit('/').next())
        .filter(|name| {
            !name.trim().is_empty()
                && name.len() <= 255
                && !name.contains('\\')
                && !name.chars().any(char::is_control)
        });
    let (bytes, media) = match value["text"].as_str() {
        Some(text) if !text.is_empty() => (text.as_bytes().to_vec(), "text/plain"),
        _ => (data(&value["blob"])?, "application/octet-stream"),
    };
    Ok(File {
        kind: UploadKind::File,
        name: name.unwrap_or("attachment").into(),
        media: value["mimeType"].as_str().unwrap_or(media).into(),
        bytes,
    })
}

/// What a message added before it was accepted.
#[derive(Default)]
pub(in crate::join) struct Added {
    /// Bytes that nobody had.
    stored: Vec<String>,
    /// Files that the session did not have, with its person.
    bound: Option<(String, Vec<String>)>,
}

impl Joined {
    /// Stores the files as the page does before it sends a prompt.
    pub(in crate::join) fn attach(
        &self,
        session: &str,
        message: &Message,
    ) -> Result<(Option<Attachments>, Added)> {
        if message.files.is_empty() {
            return Ok((None, Added::default()));
        }
        let person = match self.registration(session)?.owner {
            Principal::Person(subject) if self.link_owner.is_some() => Some(subject),
            _ => None,
        };
        let scope = person
            .as_deref()
            .map(|subject| self.transfer(subject, session))
            .transpose()?;
        ensure!(self.uploads, "not accepted: attachments are not available");
        let (parts, stored, bound) = self.db.write_with(|tx| {
            let (mut parts, mut stored, mut bound) = (Vec::new(), Vec::new(), Vec::new());
            for file in &message.files {
                let (id, fresh, new) = uploads::keep(tx, scope.as_ref(), &file.media, &file.bytes)?;
                parts.push(json!({"type":file.kind,"digest":id,"name":file.name}));
                if fresh {
                    stored.push(id.clone());
                }
                if new {
                    bound.push(id);
                }
            }
            Ok((parts, stored, bound))
        })?;
        Ok((
            Some(serde_json::from_value(json!(parts))?),
            Added {
                stored,
                bound: person.map(|person| (person, bound)),
            },
        ))
    }

    /// A message that was not stored leaves none of its files. What something
    /// else has or names by now stays.
    pub(in crate::join) fn detach(&self, session: &str, order: &Order, added: Added) -> Result<()> {
        let Added { stored, bound } = added;
        let (person, bound) = bound.unwrap_or_default();
        if stored.is_empty() && bound.is_empty() {
            return Ok(());
        }
        let mentions = self.mentions(stored.iter().cloned().collect())?;
        self.db.erase_with(&[], |tx, _| {
            let newer = mentions.newer()?;
            // The error may have come after the commit.
            if tx
                .prepare("SELECT 1 FROM agent_operations WHERE caller=? AND operation=?")?
                .exists((&order.caller, &order.operation))?
            {
                return Ok(());
            }
            for id in &bound {
                tx.execute(
                    "DELETE FROM service_link_uploads WHERE person=? AND session=? AND digest=?",
                    (&person, session, id),
                )?;
            }
            self.drop_uploads(tx, stored.into_iter().collect(), &[], &mentions, &newer)
        })
    }
}

#[test]
fn blocks_become_text_and_files() {
    let png = json!({"type":"image","mimeType":"image/png","data":"AAAA"});
    let text = json!({"type":"text","text":"one"});
    let file = json!({"type":"resource","resource":{"uri":"file:///a/notes.md","text":"x"}});
    let all = Message::new("title", &[text.clone(), png.clone(), text, file]).unwrap();
    assert_eq!(all.text, "one\n\none");
    let files: Vec<_> = all.files.iter().map(|f| (&*f.name, &*f.media)).collect();
    assert_eq!(files, [("image", "image/png"), ("notes.md", "text/plain")]);
    assert_eq!(Message::new("title", &[png]).unwrap().text, "title");
    for bad in [
        json!({"type":"audio","data":"AAAA"}),
        json!({"type":"image","data":"?"}),
        json!("text"),
    ] {
        assert!(Message::new("title", &[bad]).is_err());
    }
}
