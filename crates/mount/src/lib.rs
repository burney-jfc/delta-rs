use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;

use deltalake_core::logstore::DeltaIOStorageBackend;
use deltalake_core::logstore::{
    config::str_is_truthy, default_logstore, logstore_factories, object_store_factories, LogStore,
    LogStoreFactory, ObjectStoreFactory, ObjectStoreRef, StorageConfig,
};
use deltalake_core::{DeltaResult, DeltaTableError, Path};
use object_store::local::LocalFileSystem;
use object_store::DynObjectStore;
use url::Url;

mod config;
pub mod error;
mod file;

trait MountOptions {
    fn as_mount_options(&self) -> HashMap<config::MountConfigKey, String>;
}

impl MountOptions for HashMap<String, String> {
    fn as_mount_options(&self) -> HashMap<config::MountConfigKey, String> {
        self.iter()
            .filter_map(|(key, value)| {
                Some((
                    config::MountConfigKey::from_str(&key.to_ascii_lowercase()).ok()?,
                    value.clone(),
                ))
            })
            .collect()
    }
}

#[derive(Clone, Default, Debug)]
pub struct MountFactory {}

impl ObjectStoreFactory for MountFactory {
    fn parse_url_opts(
        &self,
        url: &Url,
        config: &StorageConfig,
    ) -> DeltaResult<(ObjectStoreRef, Path)> {
        let mount_config =
            config::MountConfigHelper::try_new(config.raw.as_mount_options())?.build()?;

        let allow_unsafe_rename = str_is_truthy(
            mount_config
                .get(&crate::config::MountConfigKey::AllowUnsafeRename)
                .unwrap_or(&String::new()),
        );

        let (mut store, prefix) = match url.scheme() {
            "dbfs" => {
                if !allow_unsafe_rename {
                    // Just let the user know that they need to set the allow_unsafe_rename option
                    return Err(error::Error::AllowUnsafeRenameNotSpecified.into());
                }
                // We need to convert the dbfs url to a file url
                Url::parse(&format!("file:///dbfs{}", url.path())).unwrap();
                let store = Arc::new(file::MountFileStorageBackend::try_new(None)?) as ObjectStoreRef;
                Ok((store, Path::from("/")))
            }
            "file" => {
                let (ob_store, prefix) = object_store::parse_url_opts(url, mount_config)?;
                if allow_unsafe_rename {
                    #[cfg(target_os = "windows")]
                    let store = {
                        if url.has_host() {
                            Arc::new(file::MountFileStorageBackend::try_new(Some(LocalFileSystem::new_for_windows_unc(url.clone())?))?) as ObjectStoreRef
                        } else {
                            Arc::new(file::MountFileStorageBackend::try_new(None)?) as ObjectStoreRef
                        }
                    };
                    #[cfg(not(target_os = "windows"))]
                    let store = Arc::new(file::MountFileStorageBackend::try_new(None)?) as ObjectStoreRef;
                    Ok((store, prefix))
                } else {
                    let store = Arc::from(ob_store) as ObjectStoreRef;
                    Ok((store, prefix))
                }
            }
            _ => Err(DeltaTableError::InvalidTableLocation(url.clone().into())),
        }?;

        if let Some(runtime) = &config.runtime {
            store =
                Arc::new(DeltaIOStorageBackend::new(store, runtime.clone())) as Arc<DynObjectStore>;
        }
        Ok((store, prefix))
    }
}

impl LogStoreFactory for MountFactory {
    fn with_options(
        &self,
        prefixed_store: ObjectStoreRef,
        root_store: ObjectStoreRef,
        location: &Url,
        options: &StorageConfig,
    ) -> DeltaResult<Arc<dyn LogStore>> {
        Ok(default_logstore(
            prefixed_store,
            root_store,
            location,
            options,
        ))
    }
}

/// Register an [ObjectStoreFactory] for common Mount [Url] schemes
pub fn register_handlers(_additional_prefixes: Option<Url>) {
    let factory = Arc::new(MountFactory {});
    for scheme in ["dbfs", "file"].iter() {
        let url = Url::parse(&format!("{scheme}://")).unwrap();
        object_store_factories().insert(url.clone(), factory.clone());
        logstore_factories().insert(url.clone(), factory.clone());
    }
}
