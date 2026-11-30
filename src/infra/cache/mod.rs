pub mod artifact_failure;
pub mod disk;
pub mod memory;
pub mod page_map;
pub(crate) mod viewer_bgra;

use std::time::SystemTime;

use crate::domain::{archive::BookId, page_map::SourceRevision};

pub(crate) fn open_thumb_cache() -> Option<disk::DiskCache> {
    disk::DiskCache::open(disk::DiskCache::default_root())
        .or_else(|_| disk::DiskCache::open(std::env::temp_dir().join("cbz-thumbs")))
        .map_err(|error| {
            tracing::warn!("library thumbnail cache unavailable: {error}");
            error
        })
        .ok()
}

pub(crate) fn rename_disk_thumb_artifact(
    old_id: &BookId,
    new_id: &BookId,
    file_size: u64,
    modified: Option<SystemTime>,
) {
    tracing::debug!(
        old_id = %old_id.0.to_hex(),
        new_id = %new_id.0.to_hex(),
        file_size,
        modified = ?modified,
        "app: request disk thumb rename"
    );
    let cache = disk::DiskCache::open(disk::DiskCache::default_root()).or_else(|_| {
        disk::DiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("thumbs"),
        )
    });
    let Ok(cache) = cache else {
        tracing::debug!("app: disk thumb rename skipped because cache open failed");
        return;
    };
    match cache.rename_thumb_artifact(old_id, new_id, file_size, modified) {
        Ok(true) => tracing::debug!("app: disk thumb rename done"),
        Ok(false) => tracing::debug!("app: disk thumb rename miss"),
        Err(error) => tracing::debug!(error = %error, "app: disk thumb rename failed"),
    };
}

pub(crate) fn rename_disk_page_map_artifact(
    old_id: &BookId,
    new_id: &BookId,
    file_size: u64,
    modified: Option<SystemTime>,
) {
    tracing::debug!(
        old_id = %old_id.0.to_hex(),
        new_id = %new_id.0.to_hex(),
        file_size,
        modified = ?modified,
        "app: request page map rename"
    );
    let cache = page_map::PageMapDiskCache::open(page_map::PageMapDiskCache::default_root())
        .or_else(|_| {
            page_map::PageMapDiskCache::open(
                std::env::temp_dir()
                    .join(crate::app_identity::app_data_dir())
                    .join("page_maps"),
            )
        });
    let Ok(cache) = cache else {
        tracing::debug!("app: page map rename skipped because cache open failed");
        return;
    };
    match cache.rename_page_map_artifact(old_id, new_id, file_size, modified) {
        Ok(true) => tracing::debug!("app: page map rename done"),
        Ok(false) => tracing::debug!("app: page map rename miss"),
        Err(error) => tracing::debug!(error = %error, "app: page map rename failed"),
    };
}

pub(crate) fn rename_artifact_failure(
    old_id: &BookId,
    new_id: &BookId,
    file_size: u64,
    modified: Option<SystemTime>,
) {
    let cache = artifact_failure::ArtifactFailureDiskCache::open(
        artifact_failure::ArtifactFailureDiskCache::default_root(),
    )
    .or_else(|_| {
        artifact_failure::ArtifactFailureDiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("artifact_failures"),
        )
    });
    let Ok(cache) = cache else {
        return;
    };
    let revision = SourceRevision::from_file_state(file_size, modified);
    if let Err(error) = cache.rename_artifact_for_revision(old_id, new_id, &revision) {
        tracing::debug!(error = %error, "artifact failure cache rename failed");
    }
}

pub(crate) fn disk_usage_mb() -> f32 {
    let roots = [
        disk::DiskCache::default_root(),
        page_map::PageMapDiskCache::default_root(),
        artifact_failure::ArtifactFailureDiskCache::default_root(),
    ];
    let total: u64 = roots
        .iter()
        .filter(|root| root.exists())
        .map(|root| walkdir_size(root))
        .sum();
    total as f32 / (1024.0 * 1024.0)
}

fn walkdir_size(dir: &std::path::Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    rd.filter_map(|entry| entry.ok())
        .map(|entry| {
            let meta = entry.metadata();
            if let Ok(meta) = meta {
                if meta.is_dir() {
                    walkdir_size(&entry.path())
                } else {
                    meta.len()
                }
            } else {
                0
            }
        })
        .sum()
}

pub(crate) fn remove_disk_thumb_by_key(key: &(BookId, u64, Option<SystemTime>)) {
    tracing::debug!(
        id = %key.0 .0.to_hex(),
        file_size = key.1,
        modified = ?key.2,
        "app: request disk thumb removal"
    );
    let cache = disk::DiskCache::open(disk::DiskCache::default_root()).or_else(|_| {
        disk::DiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("thumbs"),
        )
    });
    let Ok(cache) = cache else {
        tracing::debug!("app: disk thumb removal skipped because cache open failed");
        return;
    };
    match cache.remove_thumb(&key.0, key.1, key.2) {
        Err(error) => tracing::debug!(error = %error, "app: disk thumb removal failed"),
        Ok(_) => tracing::debug!("app: disk thumb removal done"),
    };
}

pub(crate) fn remove_disk_page_map_by_key(key: &(BookId, u64, Option<SystemTime>)) {
    tracing::debug!(
        id = %key.0 .0.to_hex(),
        file_size = key.1,
        modified = ?key.2,
        "app: request page map removal"
    );
    let cache = page_map::PageMapDiskCache::open(page_map::PageMapDiskCache::default_root())
        .or_else(|_| {
            page_map::PageMapDiskCache::open(
                std::env::temp_dir()
                    .join(crate::app_identity::app_data_dir())
                    .join("page_maps"),
            )
        });
    let Ok(cache) = cache else {
        tracing::debug!("app: page map removal skipped because cache open failed");
        return;
    };
    match cache.remove_page_map(&key.0, key.1, key.2) {
        Err(error) => tracing::debug!(error = %error, "app: page map removal failed"),
        Ok(()) => tracing::debug!("app: page map removal done"),
    };
}

pub(crate) fn remove_artifact_failure_by_key(key: &(BookId, u64, Option<SystemTime>)) {
    let cache = artifact_failure::ArtifactFailureDiskCache::open(
        artifact_failure::ArtifactFailureDiskCache::default_root(),
    )
    .or_else(|_| {
        artifact_failure::ArtifactFailureDiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("artifact_failures"),
        )
    });
    let Ok(cache) = cache else {
        return;
    };
    let revision = SourceRevision::from_file_state(key.1, key.2);
    if let Err(error) = cache.remove_for_revision(&key.0, &revision) {
        tracing::debug!(error = %error, "artifact failure cache removal failed");
    }
}

pub(crate) fn clear_all_disk_caches() -> std::result::Result<bool, ()> {
    let thumb_cache = disk::DiskCache::open(disk::DiskCache::default_root()).or_else(|_| {
        disk::DiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("thumbs"),
        )
    });
    let page_map_cache = page_map::PageMapDiskCache::open(
        page_map::PageMapDiskCache::default_root(),
    )
    .or_else(|_| {
        page_map::PageMapDiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("page_maps"),
        )
    });
    let artifact_failure_cache = artifact_failure::ArtifactFailureDiskCache::open(
        artifact_failure::ArtifactFailureDiskCache::default_root(),
    )
    .or_else(|_| {
        artifact_failure::ArtifactFailureDiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("artifact_failures"),
        )
    });

    let (thumb_cache, page_map_cache, artifact_failure_cache) =
        match (thumb_cache, page_map_cache, artifact_failure_cache) {
            (Ok(thumb_cache), Ok(page_map_cache), Ok(artifact_failure_cache)) => {
                (thumb_cache, page_map_cache, artifact_failure_cache)
            }
            (thumb_result, page_map_result, artifact_failure_result) => {
                if let Err(error) = thumb_result {
                    tracing::error!("thumb cache open failed: {error}");
                }
                if let Err(error) = page_map_result {
                    tracing::error!("page map cache open failed: {error}");
                }
                if let Err(error) = artifact_failure_result {
                    tracing::error!("artifact failure cache open failed: {error}");
                }
                return Err(());
            }
        };

    let thumb_clear = thumb_cache.clear_all();
    let page_map_clear = page_map_cache.clear_all();
    let artifact_failure_clear = artifact_failure_cache.clear_all();
    match (thumb_clear, page_map_clear, artifact_failure_clear) {
        (Ok(_), Ok(_), Ok(_)) => {
            tracing::info!("cache cleared");
            Ok(true)
        }
        (thumb_result, page_map_result, artifact_failure_result) => {
            if let Err(error) = thumb_result {
                tracing::error!("thumb cache clear: {error}");
            }
            if let Err(error) = page_map_result {
                tracing::error!("page map cache clear: {error}");
            }
            if let Err(error) = artifact_failure_result {
                tracing::error!("artifact failure cache clear: {error}");
            }
            Ok(false)
        }
    }
}

pub(crate) fn remove_disk_thumbs_by_id(id: &crate::domain::archive::BookId) {
    tracing::debug!(id = %id.0.to_hex(), "app: request disk thumb removal by id");
    let cache = disk::DiskCache::open(disk::DiskCache::default_root()).or_else(|_| {
        disk::DiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("thumbs"),
        )
    });
    let Ok(cache) = cache else {
        tracing::debug!("app: disk thumb removal skipped because cache open failed");
        return;
    };
    match cache.remove_thumbs_by_id(id) {
        Err(error) => {
            tracing::debug!(error = %error, "app: disk thumb removal by id failed");
        }
        Ok(_) => {
            tracing::debug!("app: disk thumb removal by id done");
        }
    };
}

pub(crate) fn remove_disk_page_maps_by_id(id: &crate::domain::archive::BookId) {
    tracing::debug!(id = %id.0.to_hex(), "app: request page map removal by id");
    let cache = page_map::PageMapDiskCache::open(page_map::PageMapDiskCache::default_root())
        .or_else(|_| {
            page_map::PageMapDiskCache::open(
                std::env::temp_dir()
                    .join(crate::app_identity::app_data_dir())
                    .join("page_maps"),
            )
        });
    let Ok(cache) = cache else {
        tracing::debug!("app: page map removal skipped because cache open failed");
        return;
    };
    match cache.remove_page_maps_by_id(id) {
        Err(error) => {
            tracing::debug!(error = %error, "app: page map removal by id failed");
        }
        Ok(_) => {
            tracing::debug!("app: page map removal by id done");
        }
    };
}

pub(crate) fn remove_artifact_failures_by_id(id: &crate::domain::archive::BookId) {
    let cache = artifact_failure::ArtifactFailureDiskCache::open(
        artifact_failure::ArtifactFailureDiskCache::default_root(),
    )
    .or_else(|_| {
        artifact_failure::ArtifactFailureDiskCache::open(
            std::env::temp_dir()
                .join(crate::app_identity::app_data_dir())
                .join("artifact_failures"),
        )
    });
    let Ok(cache) = cache else {
        return;
    };
    if let Err(error) = cache.remove_by_id(id) {
        tracing::debug!(error = %error, "artifact failure cache removal by id failed");
    }
}
