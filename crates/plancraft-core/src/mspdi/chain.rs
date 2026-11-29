//! Critical Chain data in Project XML. Microsoft Project has no Critical Chain mode, so the
//! data travels in task custom fields named for it: Project keeps and shows them, and reading
//! the file back turns the mode on again ([`crate::model::Project::adopt_critical_chain`]).
//! Buffers are ordinary task rows marked with their kind.

use crate::ccpm::{BufferKind, CcpmSettings};
use crate::custom::CustomFieldKind;

/// A custom field that carries Critical Chain data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ChainField {
    /// A task's focused estimate.
    Focused,
    /// A task's safe estimate.
    Safe,
    /// A buffer row's kind ([`BufferKind::label`]).
    Buffer,
    /// Yes on the tasks of the critical chain.
    OnChain,
    /// Where a buffer was planned to start, and its size then (what tracking measures from).
    PlannedStart,
    PlannedSize,
    /// The mode's settings (as JSON), on one row.
    Settings,
}

impl ChainField {
    pub const ALL: [ChainField; 7] = [
        ChainField::Focused,
        ChainField::Safe,
        ChainField::Buffer,
        ChainField::OnChain,
        ChainField::PlannedStart,
        ChainField::PlannedSize,
        ChainField::Settings,
    ];

    /// The field's name (its alias in the file).
    pub fn name(self) -> &'static str {
        match self {
            ChainField::Focused => "Focused Duration",
            ChainField::Safe => "Safe Duration",
            ChainField::Buffer => "Buffer Type",
            ChainField::OnChain => "Critical Chain",
            ChainField::PlannedStart => "Buffer Planned Start",
            ChainField::PlannedSize => "Buffer Planned Size",
            ChainField::Settings => "Critical Chain Settings",
        }
    }

    pub fn kind(self) -> CustomFieldKind {
        match self {
            ChainField::Focused | ChainField::Safe | ChainField::PlannedSize => CustomFieldKind::Duration,
            ChainField::Buffer | ChainField::Settings => CustomFieldKind::Text,
            ChainField::OnChain => CustomFieldKind::Flag,
            ChainField::PlannedStart => CustomFieldKind::Date,
        }
    }

    /// The field a file's custom field of this name and kind is (names compare without case
    /// and surrounding spaces).
    pub fn of(name: &str, kind: CustomFieldKind) -> Option<ChainField> {
        let name = name.trim();
        ChainField::ALL.into_iter().find(|f| f.kind() == kind && f.name().eq_ignore_ascii_case(name))
    }
}

/// A buffer kind from its text in the file ("Feeding buffer", or just "Feeding").
pub fn buffer_kind_of(text: &str) -> Option<BufferKind> {
    let t = text.trim().to_ascii_lowercase();
    [BufferKind::Project, BufferKind::Feeding, BufferKind::Milestone].into_iter().find(|k| {
        let label = k.label().to_ascii_lowercase();
        t == label || label.split(' ').next().is_some_and(|first| t == first)
    })
}

/// The settings as the file holds them.
pub fn settings_text(s: &CcpmSettings) -> String {
    serde_json::to_string(s).unwrap_or_default()
}

/// Settings from the file's text (values left out take their defaults; out-of-range ones are
/// brought into range).
pub fn settings_of(text: &str) -> Option<CcpmSettings> {
    let mut s: CcpmSettings = serde_json::from_str(text.trim()).ok()?;
    s.sanitize();
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_and_kinds_read_back() {
        for f in ChainField::ALL {
            assert_eq!(ChainField::of(&format!("  {}  ", f.name().to_uppercase()), f.kind()), Some(f));
            let other = if f.kind() == CustomFieldKind::Text { CustomFieldKind::Number } else { CustomFieldKind::Text };
            assert_eq!(ChainField::of(f.name(), other), None);
        }
        for k in [BufferKind::Project, BufferKind::Feeding, BufferKind::Milestone] {
            assert_eq!(buffer_kind_of(k.label()), Some(k));
        }
        assert_eq!(buffer_kind_of(" feeding "), Some(BufferKind::Feeding));
        assert_eq!(buffer_kind_of("buffer"), None);
        let s = CcpmSettings { percent: 30, milestone_buffers: true, ..CcpmSettings::default() };
        assert_eq!(settings_of(&settings_text(&s)), Some(s));
        assert_eq!(settings_of("{\"percent\": 5000}").map(|s| s.percent), Some(crate::ccpm::MAX_PERCENT));
        assert_eq!(settings_of("{\"percent\": 99999}"), None, "not a number it holds");
        assert_eq!(settings_of("not json"), None);
    }
}
