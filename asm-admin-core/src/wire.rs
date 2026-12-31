//! Authenticated GET returns every BundleFile of the session role.
//! POST takes one BundleFile and returns the merged BundleFile.
use std::collections::BTreeMap;

pub use crate::bundle::BundleFile;
use crate::status::Outcome;

pub const BUNDLES: &str = "/api/v1/asm-admin/bundles";

/// Authenticated GET returns the outcomes that the coordinator found for the session role, by
/// bundle ID. An older coordinator answers 404.
pub const OUTCOMES: &str = "/api/v1/asm-admin/outcomes";

pub type OutcomesResponse = BTreeMap<String, Outcome>;

/// Coordinator only. The app parses each element separately so it can report
/// an invalid file and still accept the other bundles.
pub type ListResponse = Vec<BundleFile>;
pub type UploadRequest = BundleFile;
pub type UploadResponse = BundleFile;
