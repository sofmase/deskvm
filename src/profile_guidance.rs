use serde::{Deserialize, Serialize};

/// Owner-written job context, never an access decision or executable configuration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Guidance {
    pub purpose: String,
    pub use_when: String,
    pub stop_when: String,
}

impl Guidance {
    pub(crate) fn validate(&self) -> Result<(), String> {
        for (label, text) in [
            ("Purpose", &self.purpose),
            ("Use when", &self.use_when),
            ("Stop when", &self.stop_when),
        ] {
            if text.is_empty()
                || text.trim() != text
                || text.chars().count() > 160
                || text.chars().any(|c| {
                    c.is_control()
                        || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                            | '\u{2060}'..='\u{206f}' | '\u{feff}')
                })
            {
                return Err(format!(
                    "{label} needs 1–160 visible characters on one line without surrounding spaces."
                ));
            }
        }
        Ok(())
    }
}

impl Guidance {
    pub fn new(purpose: &str, use_when: &str, stop_when: &str) -> Result<Self, String> {
        let g = Self {
            purpose: purpose.into(),
            use_when: use_when.into(),
            stop_when: stop_when.into(),
        };
        g.validate()?;
        Ok(g)
    }
    pub(crate) fn summary(&self) -> String {
        format!(
            "\n\nProfile guidance · descriptive only\nPurpose    {}\nUse when    {}\nStop when    {}",
            self.purpose, self.use_when, self.stop_when
        )
    }
}
