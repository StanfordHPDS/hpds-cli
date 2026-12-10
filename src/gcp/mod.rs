//! Lab GCP VM instances: the `gcloud` seam and credential preflight
//! ([`gcloud`]), parsing of `gcloud ... --format=json` listings
//! ([`listing`]), and the saved-instance registry in `gcp.toml`
//! ([`registry`]).
//!
//! Nothing here prints directly. Interactive choices go through
//! `ui::prompt`, and every prompt has a flag-driven alternative in the
//! `hpds gcp` commands.

pub(crate) mod gcloud;
pub(crate) mod listing;
pub(crate) mod registry;
pub(crate) mod remote;
pub(crate) mod table;
