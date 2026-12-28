//! Facts the assistant keeps between chats, edited through its `memory` tool.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use serde::{Deserialize, Serialize};

const MAX_TEXT: usize = 300;
/// Everything together, to fit the settings flash comfortably.
const MAX_TOTAL: usize = 3000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Memory {
    pub id: u32,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Memories(pub Vec<Memory>);

impl Memories {
    /// Run one tool call. Both results are messages for the model.
    pub fn apply(&mut self, action: &str, id: Option<u32>, text: &str) -> Result<String, String> {
        let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let at = id.and_then(|id| self.0.iter().position(|m| m.id == id));
        match action {
            "add" | "update" => {
                if text.is_empty() {
                    return Err("text is missing".to_string());
                }
                if text.len() > MAX_TEXT {
                    return Err(format!("text is too long, keep it under {MAX_TEXT} characters"));
                }
                let old = if action == "update" { at.map_or(0, |i| self.0[i].text.len()) } else { 0 };
                if self.0.iter().map(|m| m.text.len()).sum::<usize>() - old + text.len() > MAX_TOTAL {
                    return Err("memory is full, remove or shorten something first".to_string());
                }
            }
            "remove" => {}
            _ => return Err("action must be add, update or remove".to_string()),
        }
        if action == "add" {
            if let Some(m) = self.0.iter().find(|m| m.text == text) {
                return Ok(format!("already saved as {}", m.id));
            }
            let id = self.0.iter().map(|m| m.id).max().unwrap_or(0) + 1;
            self.0.push(Memory { id, text });
            return Ok(format!("saved as {id}"));
        }
        let i = at.ok_or("no memory has that id")?;
        if action == "update" {
            self.0[i].text = text;
            Ok("updated".to_string())
        } else {
            self.0.remove(i);
            Ok("removed".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_update_remove() {
        let mut m = Memories::default();
        assert_eq!(m.apply("add", None, " Name is  Sam\n"), Ok("saved as 1".into()));
        assert_eq!(m.apply("add", None, "Likes tea"), Ok("saved as 2".into()));
        assert_eq!(m.apply("add", None, "Likes tea"), Ok("already saved as 2".into()));
        assert!(m.apply("update", Some(2), "Likes coffee").is_ok());
        assert!(m.apply("remove", Some(1), "").is_ok());
        assert_eq!(m.0, [Memory { id: 2, text: "Likes coffee".into() }]);
        let json = serde_json::to_string(&m).unwrap();
        assert_eq!(serde_json::from_str::<Memories>(&json).unwrap(), m);
    }

    #[test]
    fn bad_calls_change_nothing() {
        let mut m = Memories::default();
        m.apply("add", None, "x").unwrap();
        let before = m.clone();
        for (a, id, t) in [("update", Some(9), "y"), ("update", None, "y"), ("remove", None, ""), ("add", None, " "), ("wipe", None, "y")] {
            assert!(m.apply(a, id, t).is_err());
        }
        assert!(m.apply("add", None, &"y".repeat(MAX_TEXT + 1)).is_err());
        assert_eq!(m, before);
        while m.apply("add", None, &format!("{}{}", "z".repeat(250), m.0.len())).is_ok() {}
        assert!(m.0.iter().map(|m| m.text.len()).sum::<usize>() <= MAX_TOTAL);
    }
}
