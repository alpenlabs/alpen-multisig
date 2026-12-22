//! Authenticated GET returns every BundleFile of the session role.
//! POST takes one BundleFile and returns the merged BundleFile.
pub use crate::bundle::BundleFile;

pub const BUNDLES: &str = "/api/v1/asm-admin/bundles";

pub type ListResponse = Vec<BundleFile>;
pub type UploadRequest = BundleFile;
pub type UploadResponse = BundleFile;
