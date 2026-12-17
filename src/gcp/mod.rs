//! Lab GCP VM instances: the `gcloud` seam and credential preflight
//! ([`gcloud`]), parsing of `gcloud ... --format=json` listings
//! ([`listing`]), the saved-instance registry in `gcp.toml`
//! ([`registry`]), the per-instance gcloud commands and statuses
//! ([`remote`]), creating a new instance for `hpds gcp setup`
//! ([`create`]), the mark-first line layout those commands share
//! ([`layout`]), the phase lines and re-rendered remote output of `hpds
//! gcp setup` and `hpds gcp update` ([`output`]), the verdict after a
//! reboot ([`verdict`]), and the `hpds gcp list` rendering ([`table`]).
//!
//! Nothing here prints directly. Interactive choices go through
//! `ui::prompt`, and every prompt has a flag-driven alternative in the
//! `hpds gcp` commands.

pub(crate) mod create;
pub(crate) mod gcloud;
pub(crate) mod layout;
pub(crate) mod listing;
pub(crate) mod output;
pub(crate) mod registry;
pub(crate) mod remote;
pub(crate) mod table;
pub(crate) mod verdict;
