//! What a project's task DB holds pending, as an app's presence reports it and its
//! pipeline serves it.

use std::path::Path;

use keitora_tasks::DriveRequest;

use crate::projects::stores::ReadStores;

/// A project's pending drive requests as one read found them.
#[derive(Debug, Default)]
pub enum DrivePending {
    #[default]
    None,
    Rows(Vec<DriveRequest>),
    /// Pending, in a table too old to list.
    Unlisted,
}

/// What a project's DB at `path` holds pending, read through one of `stores`' shared
/// read-only handles: the drive rows, and how many dispatch rows. A DB of any age
/// works; a missing one has nothing pending.
pub fn pending_in(stores: &ReadStores, path: &Path) -> (DrivePending, i64) {
    stores
        .with(path, |rs| {
            let s = &rs.store;
            let drive = match s.drive_requests_pending() {
                Ok(rows) if rows.is_empty() => DrivePending::None,
                Ok(rows) => DrivePending::Rows(rows),
                // Listing needs the current columns; the status probe doesn't.
                Err(_) if s.drive_requests_has_pending()? => DrivePending::Unlisted,
                Err(_) => DrivePending::None,
            };
            Ok((drive, s.dispatch_requests_pending_count()?))
        })
        .unwrap_or_default()
}

impl DrivePending {
    /// How many pending drive requests it counts (one for a table too old to list).
    pub fn count(&self) -> i64 {
        match self {
            DrivePending::None => 0,
            DrivePending::Rows(rows) => i64::try_from(rows.len()).unwrap_or(i64::MAX),
            DrivePending::Unlisted => 1,
        }
    }

    /// When the oldest listed request was filed (unix ms).
    pub fn oldest_ms(&self) -> Option<i64> {
        match self {
            DrivePending::Rows(rows) => rows
                .first()
                .and_then(|r| keitora_tasks::sqlite_utc_to_ms(&r.created_at)),
            _ => None,
        }
    }
}
