#[cfg(unix)]
#[macro_use]
mod harness;
#[cfg(unix)]
mod cancellation;
#[cfg(unix)]
mod confined_fs;
#[cfg(unix)]
mod durable;
#[cfg(unix)]
mod mail;
#[cfg(unix)]
mod folder_grants;
#[cfg(unix)]
mod research_harness;
mod pdf_audit;

#[cfg(unix)]
pub use mail::cli as mail_cli;
#[cfg(unix)]
pub use research_harness::cli as research_cli;
pub use pdf_audit::cli as pdf_audit_cli;

mod attachments;
mod bridge;
mod desk;
mod github;
mod jobs;
mod model_roles;
pub mod service;
mod rate_limits;
pub mod remote_enrollment;
#[cfg(feature = "dev-relay")]
mod dev_handoff;
mod enrollment_transfer;
pub mod enrollment_receiver;
mod settings;
mod store;
mod running_work;

#[cfg(all(target_os = "linux", feature = "dev-history-import"))]
pub use store::history_import::import_history;

#[cfg(all(unix, feature = "dev-todo-complete"))]
pub use store::todos::complete::dev_todo_complete;
