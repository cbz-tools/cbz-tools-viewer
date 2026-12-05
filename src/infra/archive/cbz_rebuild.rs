use std::path::Path;

use crate::domain::archive::{CbzRebuildPlan, CbzRebuildPlanError};

use super::{
    CbzRebuildArchiveSelection,
    cbz_rebuild_transaction::{
        CbzRebuildCommitted, CbzRebuildTransactionFailure, CbzRebuildTransactionPaths,
        finalize_cbz_rebuild_transaction,
    },
    collect_cbz_rebuild_archive_selection, write_cbz_rebuild_tmp_archive,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CbzRebuildPreparedTmp {
    pub plan: CbzRebuildPlan,
    pub selection: CbzRebuildArchiveSelection,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CbzRebuildCompleted {
    pub plan: CbzRebuildPlan,
    pub selection: CbzRebuildArchiveSelection,
}

pub(crate) fn prepare_cbz_rebuild_tmp(
    plan: CbzRebuildPlan,
) -> anyhow::Result<CbzRebuildPreparedTmp> {
    validate_cbz_rebuild_plan_paths(&plan).map_err(anyhow::Error::from)?;

    #[cfg(feature = "rar")]
    if super::book_source_kind(&plan.input_path) == super::BookSourceKind::Rar {
        let selection = super::rar::prepare_cbz_rebuild_tmp_archive(
            &plan.input_path,
            &plan.tmp_path,
            &plan.delete_entries,
        )?;
        return Ok(CbzRebuildPreparedTmp { plan, selection });
    }

    let selection = collect_cbz_rebuild_archive_selection(&plan.input_path, &plan.delete_entries)?;
    write_cbz_rebuild_tmp_archive(&plan.input_path, &plan.tmp_path, &selection)?;
    Ok(CbzRebuildPreparedTmp { plan, selection })
}

pub(crate) fn finalize_cbz_rebuild_prepared_tmp(
    prepared: CbzRebuildPreparedTmp,
) -> Result<CbzRebuildCommitted<CbzRebuildCompleted>, CbzRebuildTransactionFailure> {
    let paths = CbzRebuildTransactionPaths {
        input: prepared.plan.input_path.clone(),
        output: prepared.plan.output_path.clone(),
        temp: prepared.plan.tmp_path.clone(),
        backup: prepared.plan.backup_path.clone(),
    };
    let completed = CbzRebuildCompleted {
        plan: prepared.plan,
        selection: prepared.selection,
    };
    finalize_cbz_rebuild_transaction(paths, completed)
}

pub(crate) fn log_cbz_rebuild_transaction_failure(failure: &CbzRebuildTransactionFailure) {
    match failure {
        CbzRebuildTransactionFailure::NotCommitted {
            stage,
            primary_error,
            context,
        } => tracing::warn!(
            transaction_outcome = "not_committed",
            transaction_stage = ?stage,
            primary_stage = ?primary_error.stage,
            primary_error = %primary_error,
            input_path = %context.paths.input.display(),
            output_path = %context.paths.output.display(),
            temp_path = %context.paths.temp.display(),
            backup_path = %context.paths.backup.display(),
            input_presence = ?context.artifacts.input,
            output_presence = ?context.artifacts.output,
            temp_presence = ?context.artifacts.temp,
            backup_presence = ?context.artifacts.backup,
            "library.cbz_rebuild.transaction_failed"
        ),
        CbzRebuildTransactionFailure::RolledBack {
            primary_error,
            context,
        } => tracing::warn!(
            transaction_outcome = "rolled_back",
            transaction_stage = ?primary_error.stage,
            primary_error = %primary_error,
            original_restored = true,
            temp_may_remain = true,
            input_path = %context.paths.input.display(),
            output_path = %context.paths.output.display(),
            temp_path = %context.paths.temp.display(),
            backup_path = %context.paths.backup.display(),
            input_presence = ?context.artifacts.input,
            output_presence = ?context.artifacts.output,
            temp_presence = ?context.artifacts.temp,
            backup_presence = ?context.artifacts.backup,
            "library.cbz_rebuild.transaction_failed"
        ),
        CbzRebuildTransactionFailure::RecoveryRequired {
            commit_state,
            primary_error,
            recovery_error,
            context,
        } => tracing::warn!(
            transaction_outcome = "recovery_required",
            commit_state = ?commit_state,
            transaction_stage = ?primary_error.stage,
            primary_error = %primary_error,
            recovery_error = ?recovery_error,
            manual_confirmation_required = true,
            input_path = %context.paths.input.display(),
            output_path = %context.paths.output.display(),
            temp_path = %context.paths.temp.display(),
            backup_path = %context.paths.backup.display(),
            input_presence = ?context.artifacts.input,
            output_presence = ?context.artifacts.output,
            temp_presence = ?context.artifacts.temp,
            backup_presence = ?context.artifacts.backup,
            "library.cbz_rebuild.transaction_failed"
        ),
    }
}

pub(crate) fn committed_cbz_rebuild_sync_error(
    output_path: &Path,
    error: anyhow::Error,
) -> anyhow::Error {
    tracing::warn!(
        output_path = %output_path.display(),
        error = %error,
        "library.cbz_rebuild.committed_library_sync_failed"
    );
    error.context(format!(
        "cbz rebuild filesystem committed; Library reconciliation required for {}",
        output_path.display()
    ))
}

fn validate_cbz_rebuild_plan_paths(plan: &CbzRebuildPlan) -> Result<(), CbzRebuildPlanError> {
    if plan.output_path != plan.input_path && plan.output_path.exists() {
        return Err(CbzRebuildPlanError::OutputPathAlreadyExists(
            plan.output_path.clone(),
        ));
    }
    if plan.tmp_path.exists() {
        return Err(CbzRebuildPlanError::TmpPathAlreadyExists(
            plan.tmp_path.clone(),
        ));
    }
    if plan.backup_path.exists() {
        return Err(CbzRebuildPlanError::BackupPathAlreadyExists(
            plan.backup_path.clone(),
        ));
    }
    Ok(())
}
