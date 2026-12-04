//! One trait per Surface: the calls a view makes, grouped by what they act on. A view takes
//! only the Surfaces it uses; [`Keitora`](crate::Keitora) bundles all of them with the one
//! event stream. The app updater's Surface is [`Updates`](crate::Updates).

mod agent_updates;
mod diff;
mod perf;
mod projects;
mod sessions;
mod settings;
mod tasks;

pub use agent_updates::AgentUpdates;
pub use diff::Diff;
pub use perf::Perf;
pub use projects::Projects;
pub use sessions::Sessions;
pub use settings::Settings;
pub use tasks::Tasks;
