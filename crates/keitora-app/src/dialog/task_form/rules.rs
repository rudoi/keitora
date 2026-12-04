//! The task form's rules (`TaskFormDialog.tsx` and `tagEntry.ts`): its copy per mode, the
//! title check, and the comma-separated tag field with its suggestions.

use crate::board::tag_filter::filter_tags;

/// New task or edit task.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormMode {
    New,
    Edit,
}

impl FormMode {
    pub fn title(self) -> &'static str {
        match self {
            FormMode::New => "New task",
            FormMode::Edit => "Edit task",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            FormMode::New => "Create a task in the shared board.",
            FormMode::Edit => "Update this task. (Tags are set at creation.)",
        }
    }

    pub fn submit_label(self) -> &'static str {
        match self {
            FormMode::New => "Create",
            FormMode::Edit => "Save",
        }
    }
}

/// The form's only check: a title, trimmed.
pub fn validate_title(title: &str) -> Result<String, &'static str> {
    let t = title.trim();
    if t.is_empty() {
        Err("Title is required.")
    } else {
        Ok(t.to_string())
    }
}

/// The tags in a comma-separated field: trimmed, blanks dropped (`parseTags`).
pub fn parse_tags(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// The tag being typed: the trimmed text after the last comma (`currentToken`).
pub fn current_token(value: &str) -> &str {
    value.rsplit(',').next().unwrap_or("").trim()
}

/// The text before the last comma (the tags already entered), or nothing.
fn entered(value: &str) -> &str {
    value.rfind(',').map_or("", |i| &value[..i])
}

/// The project's tags to offer (`tagSuggestions`): those matching the tag being typed,
/// minus the ones already entered (case-insensitively), in `tags`' order.
pub fn tag_suggestions(tags: &[String], value: &str) -> Vec<String> {
    let taken: Vec<String> = parse_tags(entered(value))
        .iter()
        .map(|t| t.to_lowercase())
        .collect();
    filter_tags(tags, current_token(value))
        .iter()
        .filter(|t| !taken.contains(&t.to_lowercase()))
        .cloned()
        .collect()
}

/// The field after picking `tag` (`applyTag`): it replaces the tag being typed, the earlier
/// ones are normalised, and a trailing `, ` leaves room for the next.
pub fn apply_tag(value: &str, tag: &str) -> String {
    let mut tags = parse_tags(entered(value));
    tags.push(tag.to_string());
    format!("{}, ", tags.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags() -> Vec<String> {
        ["backend", "Bug", "docs", "ui"]
            .iter()
            .map(|s| s.to_string())
            .collect()
    }

    #[test]
    fn parse_tags_splits_on_commas_trims_and_drops_blanks() {
        assert_eq!(parse_tags(" ui ,backend,, "), ["ui", "backend"]);
        assert!(parse_tags("").is_empty());
    }

    #[test]
    fn current_token_is_the_trimmed_text_after_the_last_comma() {
        assert_eq!(current_token("ui, ba"), "ba");
        assert_eq!(current_token("ui, "), "");
        assert_eq!(current_token("do"), "do");
        assert_eq!(current_token(""), "");
    }

    #[test]
    fn suggestions_list_every_project_tag_for_an_empty_field() {
        assert_eq!(tag_suggestions(&tags(), ""), tags());
    }

    #[test]
    fn suggestions_narrow_by_the_tag_being_typed_case_insensitively() {
        assert_eq!(tag_suggestions(&tags(), "B"), ["backend", "Bug"]);
        assert_eq!(tag_suggestions(&tags(), "ui, do"), ["docs"]);
    }

    #[test]
    fn suggestions_hide_tags_already_entered_whatever_their_case() {
        assert_eq!(tag_suggestions(&tags(), "UI, bug, "), ["backend", "docs"]);
    }

    #[test]
    fn suggestions_still_offer_the_tag_being_typed_even_when_it_matches_exactly() {
        assert_eq!(tag_suggestions(&tags(), "docs"), ["docs"]);
    }

    #[test]
    fn suggestions_are_empty_when_nothing_matches() {
        assert!(tag_suggestions(&tags(), "zzz").is_empty());
    }

    #[test]
    fn apply_tag_replaces_the_tag_being_typed_and_leaves_room_for_the_next() {
        assert_eq!(apply_tag("ui, ba", "backend"), "ui, backend, ");
        assert_eq!(apply_tag("", "docs"), "docs, ");
        assert_eq!(apply_tag("ui,", "docs"), "ui, docs, ");
    }

    #[test]
    fn apply_tag_normalizes_earlier_entries() {
        assert_eq!(apply_tag(" ui ,, bug,d", "docs"), "ui, bug, docs, ");
    }

    #[test]
    fn the_title_is_required_and_trimmed() {
        assert_eq!(validate_title("  Fix it "), Ok("Fix it".to_string()));
        assert_eq!(validate_title("   "), Err("Title is required."));
    }

    #[test]
    fn each_mode_says_what_it_does() {
        assert_eq!(
            (FormMode::New.title(), FormMode::New.submit_label()),
            ("New task", "Create")
        );
        assert_eq!(
            (FormMode::Edit.title(), FormMode::Edit.submit_label()),
            ("Edit task", "Save")
        );
        assert_eq!(
            FormMode::Edit.description(),
            "Update this task. (Tags are set at creation.)"
        );
        assert_eq!(
            FormMode::New.description(),
            "Create a task in the shared board."
        );
    }
}
