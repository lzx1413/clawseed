//! Platform adapters for local embedding model provisioning and runtime loading.

pub(crate) mod local_model;

/// Active local embedding provisioner for this build target.
pub(crate) fn local_embedding_provisioner()
-> &'static dyn crate::model_cache::LocalEmbeddingProvisioner {
    #[cfg(any(target_os = "android", feature = "android"))]
    {
        &local_model::AndroidProvisioner
    }
    #[cfg(not(any(target_os = "android", feature = "android")))]
    {
        &local_model::DesktopProvisioner
    }
}
