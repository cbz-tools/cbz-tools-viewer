use std::{
    collections::HashMap,
    hash::{Hash, Hasher},
    io::Write as _,
    path::{Path, PathBuf},
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use crate::domain::app_settings::AppSettings;
use crate::domain::performance::PerformanceResources;

#[path = "app_settings_resolution.rs"]
pub(crate) mod app_settings_resolution;

impl AppSettings {
    pub fn settings_file_revision() -> Option<(SystemTime, u64)> {
        let metadata = std::fs::metadata(Self::settings_path()).ok()?;
        Some((metadata.modified().ok()?, metadata.len()))
    }

    pub fn load_with_resources(resources: &PerformanceResources) -> Self {
        let path = Self::settings_path();
        let mut settings = match std::fs::read_to_string(&path) {
            Ok(text) => {
                let defaults =
                    app_settings_resolution::default_app_settings_for_resources(resources);
                match crate::domain::app_settings_codec::decode_settings_json(
                    &text,
                    defaults.clone(),
                ) {
                    Ok(decoded) => match decoded.settings {
                        Some(settings) => {
                            if decoded.diagnostics.has_issues()
                                && should_log_settings_warning(&path, ("content", text.as_str()))
                            {
                                tracing::warn!(
                                    setting = "app_settings",
                                    unknown_fields = decoded.diagnostics.unknown_fields,
                                    invalid_fields = ?decoded.diagnostics.invalid_fields,
                                    unknown_external_tool_fields = decoded
                                        .diagnostics
                                        .unknown_external_tool_fields,
                                    invalid_external_tool_entries = decoded
                                        .diagnostics
                                        .invalid_external_tool_entries,
                                    discarded_external_tool_entries = decoded
                                        .diagnostics
                                        .discarded_external_tool_entries,
                                    unknown_web_search_fields =
                                        decoded.diagnostics.unknown_web_search_fields,
                                    invalid_web_search_entries =
                                        decoded.diagnostics.invalid_web_search_entries,
                                    discarded_web_search_entries =
                                        decoded.diagnostics.discarded_web_search_entries,
                                    "ignored unknown, invalid, duplicate, or excess app settings data while loading"
                                );
                            }
                            settings
                        }
                        None => {
                            if should_log_settings_warning(&path, ("content", text.as_str())) {
                                tracing::warn!(
                                    setting = "app_settings",
                                    "invalid app settings schema or root shape; using default"
                                );
                            }
                            defaults
                        }
                    },
                    Err(err) => {
                        if should_log_settings_warning(&path, ("content", text.as_str())) {
                            tracing::warn!(
                                ?err,
                                setting = "app_settings",
                                "failed to parse json settings; using default"
                            );
                        }
                        defaults
                    }
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let settings = app_settings_resolution::first_run_app_settings_for_resources(
                    resources,
                    crate::infra::display_language::preferred_ui_language().as_deref(),
                );
                return initialize_missing_settings(&path, settings, resources);
            }
            Err(err) => {
                if should_log_settings_warning(&path, ("read_error", err.kind())) {
                    tracing::warn!(
                        error_kind = ?err.kind(),
                        setting = "app_settings",
                        "failed to read json settings; using default"
                    );
                }
                app_settings_resolution::default_app_settings_for_resources(resources)
            }
        };
        app_settings_resolution::resolve_app_settings_for_resources(&mut settings, resources);
        settings.normalize_persisted_values();
        settings.sanitize_external_tools();
        settings
    }

    pub fn save_with_resources(&self, resources: &PerformanceResources) -> Result<(), String> {
        let mut normalized = self.clone();
        app_settings_resolution::resolve_app_settings_for_resources(&mut normalized, resources);
        normalized.normalize_persisted_values();
        normalized.sanitize_external_tools();
        let path = Self::settings_path();
        // A close without a settings change must preserve the original bytes of a partial file.
        if app_settings_file_matches(&path, &normalized, resources) {
            return Ok(());
        }
        let backup_path = validate_settings_file_before_save(&path)?;
        let json = crate::domain::app_settings_codec::encode_settings_json(normalized)
            .map_err(|error| error.to_string())?;
        if let Err(error) = crate::infra::config_io::atomic_write(&path, json.as_bytes()) {
            tracing::warn!(path = %path.display(), %error, "failed to save app settings");
            return Err(match backup_path {
                Some(backup_path) => format!(
                    "{error}; original settings were preserved in {}",
                    backup_path.display()
                ),
                None => error.to_string(),
            });
        }
        Ok(())
    }

    /// Returns whether the file needs explicit recovery because its JSON or schema is invalid.
    pub fn settings_file_requires_recovery() -> bool {
        let path = Self::settings_path();
        std::fs::read(&path)
            .map(|bytes| settings_bytes_require_explicit_recovery(&bytes))
            .unwrap_or(false)
    }

    /// Preserve the malformed or unsupported file byte-for-byte, then replace it with the
    /// current settings. This is only called from the explicit recovery action in the UI.
    pub fn recover_invalid_settings_with_resources(
        &self,
        resources: &PerformanceResources,
    ) -> Result<PathBuf, String> {
        let path = Self::settings_path();
        let original = std::fs::read(&path)
            .map_err(|error| format!("cannot read settings file {}: {error}", path.display()))?;
        if !settings_bytes_require_explicit_recovery(&original) {
            return Err(format!(
                "settings file no longer requires explicit recovery: {}",
                path.display()
            ));
        }

        let backup_path = backup_settings_original(&path, &original)?;

        let mut normalized = self.clone();
        app_settings_resolution::resolve_app_settings_for_resources(&mut normalized, resources);
        normalized.normalize_persisted_values();
        normalized.sanitize_external_tools();
        let json = crate::domain::app_settings_codec::encode_settings_json(normalized).map_err(
            |error| {
                format!(
                    "cannot encode recovered settings; original was preserved in {}: {error}",
                    backup_path.display()
                )
            },
        )?;
        crate::infra::config_io::atomic_write(&path, json.as_bytes()).map_err(|error| {
            format!(
                "cannot save recovered settings; original was preserved in {}: {error}",
                backup_path.display()
            )
        })?;
        Ok(backup_path)
    }

    pub fn settings_path() -> PathBuf {
        let local = std::env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| std::env::temp_dir());
        local
            .join(crate::app_identity::app_data_dir())
            .join("settings.json")
    }
}

fn app_settings_file_matches(
    path: &Path,
    expected: &AppSettings,
    resources: &PerformanceResources,
) -> bool {
    let Ok(text) = std::fs::read_to_string(path) else {
        return false;
    };
    let defaults = app_settings_resolution::default_app_settings_for_resources(resources);
    let Ok(decoded) = crate::domain::app_settings_codec::decode_settings_json(&text, defaults)
    else {
        return false;
    };
    let Some(mut existing) = decoded.settings else {
        return false;
    };

    app_settings_resolution::resolve_app_settings_for_resources(&mut existing, resources);
    existing.normalize_persisted_values();
    existing.sanitize_external_tools();
    &existing == expected
}

fn initialize_missing_settings(
    path: &Path,
    settings: AppSettings,
    resources: &PerformanceResources,
) -> AppSettings {
    let mut normalized = settings;
    app_settings_resolution::resolve_app_settings_for_resources(&mut normalized, resources);
    normalized.normalize_persisted_values();
    normalized.sanitize_external_tools();
    let json = match crate::domain::app_settings_codec::encode_settings_json(normalized.clone()) {
        Ok(json) => json,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to encode initial app settings");
            return normalized;
        }
    };

    match crate::infra::config_io::atomic_write_if_missing(path, json.as_bytes()) {
        Ok(()) => normalized,
        Err(_error) if path.exists() => {
            // Another launch may have created settings after the initial missing-file check.
            AppSettings::load_with_resources(resources)
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "failed to initialize app settings");
            normalized
        }
    }
}

fn settings_bytes_require_explicit_recovery(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return true;
    };
    matches!(
        crate::domain::app_settings_codec::classify_settings_json(text),
        Ok(crate::domain::app_settings_codec::SettingsJsonClassification::RequiresExplicitRecovery)
            | Err(_)
    )
}

fn should_log_settings_warning(path: &Path, signature: impl Hash) -> bool {
    static WARNED_FILES: OnceLock<Mutex<HashMap<PathBuf, u64>>> = OnceLock::new();

    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    signature.hash(&mut hasher);
    let signature = hasher.finish();
    let mut warned_files = WARNED_FILES
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    warned_files.insert(path.to_path_buf(), signature) != Some(signature)
}

fn unique_settings_backup_path(path: &Path) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let suffix = format!(
        "preserved-{}-{timestamp}-{}-{counter}.bak",
        std::process::id(),
        path.extension()
            .and_then(|extension| extension.to_str())
            .unwrap_or("settings")
    );
    let mut backup = path.to_path_buf();
    let file_name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings".to_owned());
    backup.set_file_name(format!("{file_name}.{suffix}"));
    backup
}

fn backup_settings_original(path: &Path, original: &[u8]) -> Result<PathBuf, String> {
    let backup_path = unique_settings_backup_path(path);
    let mut backup = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&backup_path)
        .map_err(|error| {
            format!(
                "cannot create settings backup {}: {error}",
                backup_path.display()
            )
        })?;
    let backup_result = backup
        .write_all(original)
        .and_then(|()| backup.flush())
        .and_then(|()| backup.sync_all());
    drop(backup);
    if let Err(error) = backup_result {
        let _ = std::fs::remove_file(&backup_path);
        return Err(format!(
            "cannot create settings backup {}: {error}",
            backup_path.display()
        ));
    }

    let current = std::fs::read(path).map_err(|error| {
        format!(
            "settings file changed or became unreadable after backup {}; original was preserved: {error}",
            backup_path.display()
        )
    })?;
    if current != original {
        return Err(format!(
            "settings file changed after backup {}; review the backup before retrying",
            backup_path.display()
        ));
    }

    Ok(backup_path)
}

fn validate_settings_file_before_save(path: &Path) -> Result<Option<PathBuf>, String> {
    let original = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(format!(
                "refusing to overwrite unreadable settings file {}: {error}",
                path.display()
            ));
        }
    };
    let text = std::str::from_utf8(&original).map_err(|error| {
        format!(
            "refusing to overwrite malformed settings file {}: {error}",
            path.display()
        )
    })?;

    match crate::domain::app_settings_codec::classify_settings_json(text) {
        Ok(crate::domain::app_settings_codec::SettingsJsonClassification::Supported) => Ok(None),
        Ok(
            crate::domain::app_settings_codec::SettingsJsonClassification::
                SupportedWithDiscardedData,
        ) => backup_settings_original(path, &original).map(Some),
        Ok(
            crate::domain::app_settings_codec::SettingsJsonClassification::
                RequiresExplicitRecovery,
        ) => Err(format!(
            "refusing to overwrite unsupported settings schema or root: {}",
            path.display()
        )),
        Err(error) => Err(format!(
            "refusing to overwrite malformed settings file {}: {error}",
            path.display()
        )),
    }
}
