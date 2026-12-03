# 001 — backend sources

Goal: read what the Tauri app left, read only.
- `ResumeStore::import(key, row) -> Result<bool, String>`: absent keys only; live id via `resume_observe`,
  cleared id via observe-then-`resume_clear`. `first_run::resume::import_resume(source, herdr_home, scratch)`
  copies `resume.db` (+`-wal`) to scratch, opens the copy, `resume_list`, imports.
- `first_run::{snappy, leveldb, local_storage, webkit}`: LevelDB log + table reader, Snappy decoder,
  Chromium key decoding for the Tauri origins; WebKit `ItemTable` reader over a scratch copy.
- `first_run::herdr`: `StockHerdrProbe`, `SocketProbe` (passive), `decide` (always leave).
Validation: unit tests with in-test encoders (log, table, Snappy) and temp DBs.
Commit: `feat(gpui-backend): read the desktop app's resume rows, webview prefs and herdr state`.
