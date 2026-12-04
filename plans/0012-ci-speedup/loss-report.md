# Loss check — 0012 CI speedup

Compared the original proposal (`717db3a`) + refinement feedback against the current doc (`HEAD`).
Fracture was skipped, so this compares the single proposal document across its three commits.

**Preserved** (all intact): the six levers A–F; Goal; Scope in/out; Architecture; every Technical
Design subsection; Dependencies; Risks; the measured findings table.

**Modified (justified):**
- Finding #2 / findings table: `#[cfg(windows)]` blanket claim → per-test vs whole-module distinction;
  `--features perf,screenshot` → full `keitora-harness/...` flag. (Code audit.)
- Design B lock list: "must be audited and mapped to test groups" → "audited, all in-process only, no
  groups needed". (Audit found no fixed-path shared-resource coupling.)
- Design B doctests: "blocks exist in keitora-stream + keitora-tasks" → "only keitora-stream has a
  runnable doctest". (rustdoc doesn't compile toml/json blocks.)
- Design E: added "source tree must be checked out per shard" + the two tool bins needed in the archive.
- Risks: the process-per-test risk annotated "audited during Refine: none found".

**Intentionally added (not loss):** "Concrete decisions (singletonized)" section; resolved open
questions 2/3/4; new open question 5 (rust-cache, for review gate).

**Unintentionally dropped:** none.

**Open question still live:** #1 (Defender on the runner image) — answerable only by a CI run, by design.
