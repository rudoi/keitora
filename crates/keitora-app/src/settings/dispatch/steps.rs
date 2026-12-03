//! The dispatch-step editor's row list (`src/components/DispatchStepsEditor.tsx`): ordered
//! single-line steps with stable row ids, edited, added, removed and reordered, re-seeded only
//! when the steps from outside differ from what the editor last emitted.

/// The placeholders a step may use, interpolated at dispatch time.
pub const PLACEHOLDERS: &str =
    "{task_number} {task_id} {task_title} {task_description} {branch} {worktree}";

/// A row input's placeholder.
pub const STEP_PLACEHOLDER: &str = "/clear, /workflow #{task_number}, …";

/// What an empty list means.
pub const BUILT_IN_PROMPT: &str = "Using Keitora's built-in dispatch prompt.";

/// The read-only summary of a provider's steps, shown when the editor is not.
pub fn steps_summary(count: usize) -> String {
    if count == 0 {
        BUILT_IN_PROMPT.to_string()
    } else {
        format!("{count} step(s) configured.")
    }
}

/// The editor's rows: each a stable id and its text.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct StepRows {
    pub rows: Vec<(u64, String)>,
    next_id: u64,
    /// The steps last seeded or emitted; an outside value equal to it is the editor's own.
    last_emitted: Vec<String>,
}

impl StepRows {
    /// Rows for `steps`, with fresh ids.
    pub fn seed(steps: &[String]) -> Self {
        let mut r = StepRows::default();
        r.rebuild(steps);
        r
    }

    fn rebuild(&mut self, steps: &[String]) {
        self.rows = steps
            .iter()
            .map(|t| {
                let id = self.next_id;
                self.next_id += 1;
                (id, t.clone())
            })
            .collect();
        self.last_emitted = steps.to_vec();
    }

    /// Rebuild the rows (with new ids) when `steps` differs from what the editor last emitted;
    /// returns whether it did. Equal steps are the editor's own edit coming back: no change.
    pub fn reseed_if_changed(&mut self, steps: &[String]) -> bool {
        if steps == self.last_emitted.as_slice() {
            return false;
        }
        self.rebuild(steps);
        true
    }

    /// The rows' texts, in order.
    pub fn texts(&self) -> Vec<String> {
        self.rows.iter().map(|(_, t)| t.clone()).collect()
    }

    /// Record the current texts as emitted and return them.
    fn emit(&mut self) -> Vec<String> {
        self.last_emitted = self.texts();
        self.last_emitted.clone()
    }

    /// Set row `i`'s text; returns the steps to emit.
    pub fn edit(&mut self, i: usize, text: &str) -> Vec<String> {
        if let Some(row) = self.rows.get_mut(i) {
            row.1 = text.to_string();
        }
        self.emit()
    }

    /// Append an empty row; returns the steps to emit.
    pub fn add(&mut self) -> Vec<String> {
        let id = self.next_id;
        self.next_id += 1;
        self.rows.push((id, String::new()));
        self.emit()
    }

    /// Remove row `i`; returns the steps to emit.
    pub fn remove(&mut self, i: usize) -> Vec<String> {
        if i < self.rows.len() {
            self.rows.remove(i);
        }
        self.emit()
    }

    /// Move row `from` to index `to` (`arrayMove`); returns the steps to emit.
    pub fn move_row(&mut self, from: usize, to: usize) -> Vec<String> {
        if from < self.rows.len() && to < self.rows.len() && from != to {
            let row = self.rows.remove(from);
            self.rows.insert(to, row);
        }
        self.emit()
    }

    /// The row index holding `id`.
    pub fn index_of(&self, id: u64) -> Option<usize> {
        self.rows.iter().position(|(r, _)| *r == id)
    }
}

/// `steps` trimmed, blank ones dropped: what a save stores.
#[cfg(test)]
pub fn trimmed(steps: &[String]) -> Vec<String> {
    steps
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn ids(r: &StepRows) -> Vec<u64> {
        r.rows.iter().map(|(id, _)| *id).collect()
    }

    #[test]
    fn seed_gives_each_step_a_distinct_id() {
        let r = StepRows::seed(&v(&["/clear", "/go"]));
        assert_eq!(r.texts(), v(&["/clear", "/go"]));
        assert_eq!(ids(&r), [0, 1]);
    }

    #[test]
    fn the_editors_own_emission_coming_back_does_not_reseed() {
        let mut r = StepRows::seed(&v(&["/clear"]));
        let out = r.edit(0, "/clear ");
        let before = ids(&r);
        assert!(!r.reseed_if_changed(&out));
        assert_eq!(ids(&r), before);
        assert_eq!(r.texts(), v(&["/clear "]));
    }

    #[test]
    fn an_outside_change_reseeds_with_new_ids() {
        let mut r = StepRows::seed(&v(&["/clear"]));
        assert!(r.reseed_if_changed(&v(&["/a", "/b"])));
        assert_eq!(r.texts(), v(&["/a", "/b"]));
        assert_eq!(ids(&r), [1, 2]);
        assert!(!r.reseed_if_changed(&v(&["/a", "/b"])));
    }

    #[test]
    fn an_unchanged_seed_value_does_not_reseed() {
        let mut r = StepRows::seed(&v(&["/a"]));
        assert!(!r.reseed_if_changed(&v(&["/a"])));
        assert_eq!(ids(&r), [0]);
    }

    #[test]
    fn add_appends_an_empty_row_with_a_new_id() {
        let mut r = StepRows::seed(&v(&["/a"]));
        assert_eq!(r.add(), v(&["/a", ""]));
        assert_eq!(ids(&r), [0, 1]);
    }

    #[test]
    fn remove_drops_the_row_and_keeps_the_other_ids() {
        let mut r = StepRows::seed(&v(&["/a", "/b", "/c"]));
        assert_eq!(r.remove(1), v(&["/a", "/c"]));
        assert_eq!(ids(&r), [0, 2]);
        assert_eq!(r.remove(9), v(&["/a", "/c"]));
    }

    #[test]
    fn move_row_moves_like_array_move_and_carries_the_id() {
        let mut r = StepRows::seed(&v(&["/a", "/b", "/c"]));
        assert_eq!(r.move_row(0, 2), v(&["/b", "/c", "/a"]));
        assert_eq!(ids(&r), [1, 2, 0]);
        assert_eq!(r.move_row(2, 0), v(&["/a", "/b", "/c"]));
        assert_eq!(r.index_of(2), Some(2));
        assert_eq!(r.move_row(0, 7), v(&["/a", "/b", "/c"]));
    }

    #[test]
    fn edits_are_emitted_untrimmed_and_the_save_trims() {
        let mut r = StepRows::seed(&[]);
        r.add();
        r.add();
        let out = r.edit(1, "  /go  ");
        assert_eq!(out, v(&["", "  /go  "]));
        assert_eq!(trimmed(&out), v(&["/go"]));
    }

    #[test]
    fn the_summary_and_strings_keep_reacts_wording() {
        assert_eq!(
            steps_summary(0),
            "Using Keitora's built-in dispatch prompt."
        );
        assert_eq!(steps_summary(2), "2 step(s) configured.");
        assert_eq!(
            PLACEHOLDERS,
            "{task_number} {task_id} {task_title} {task_description} {branch} {worktree}"
        );
        assert_eq!(STEP_PLACEHOLDER, "/clear, /workflow #{task_number}, …");
    }
}
