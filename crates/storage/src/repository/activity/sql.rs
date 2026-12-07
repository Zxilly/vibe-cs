use super::ActivityKind;

pub(super) const ACTIVITY_FILTER_SQL: &str = "
    WHERE NOT EXISTS (
        SELECT 1 FROM dismissed_activities AS dismissed
        WHERE dismissed.kind = source_kind AND dismissed.id = source_id
    )
      AND (
        :state IS NULL
        OR (:state = 'active' AND status NOT IN ('completed', 'failed', 'cancelled'))
        OR (:state = 'failed' AND status = 'failed')
        OR (:state = 'completed' AND status = 'completed')
        OR (:state = 'cancelled' AND status = 'cancelled')
    )
      AND (:search IS NULL OR instr(lower(search_text), lower(:search)) > 0)
      AND (:project_id IS NULL
        OR (source_kind = 'export' AND EXISTS (
            SELECT 1 FROM export_jobs AS owner
            WHERE owner.id = source_id AND owner.project_id = :project_id
        ))
        OR (source_kind = 'recording' AND EXISTS (
            SELECT 1 FROM project_recording_runs AS owner
            WHERE owner.recording_job_id = source_id AND owner.project_id = :project_id
        )))";

pub(super) const RECORDING_ACTIVITY_SQL: &str = "
    SELECT
        'recording:' || id AS activity_id,
        'recording' AS source_kind,
        id AS source_id,
        status,
        updated_at,
        document_json,
        'recording:' || id || ' recording ' || id || ' ' || status || ' ' ||
            COALESCE(json_extract(document_json, '$.items[0].demo_id'), '') || ' ' ||
            COALESCE(json_extract(document_json, '$.items[0].title'), '') || ' ' ||
            COALESCE(json_extract(document_json, '$.message'), '') AS search_text
    FROM recording_jobs";

pub(super) const EXPORT_ACTIVITY_SQL: &str = "
    SELECT
        'export:' || export.id AS activity_id,
        'export' AS source_kind,
        export.id AS source_id,
        export.status,
        export.updated_at,
        json_object('record', json(export.document_json), 'project_name', project.name) AS document_json,
        'export:' || export.id || ' export ' || export.id || ' ' || export.status || ' ' || export.kind || ' ' ||
            export.project_id || ' ' || project.name || ' ' ||
            COALESCE(json_extract(export.document_json, '$.job.output_path'), '') || ' ' ||
            COALESCE(json_extract(export.document_json, '$.job.error'), '') AS search_text
    FROM export_jobs AS export
    INNER JOIN projects AS project ON project.id = export.project_id";

pub(super) const DOWNLOAD_ACTIVITY_SQL: &str = "
    SELECT
        'download:' || job.id AS activity_id,
        'download' AS source_kind,
        job.id AS source_id,
        job.status,
        job.updated_at,
        job.document_json,
        'download:' || job.id || ' download ' || job.id || ' ' || job.status || ' ' || job.match_record_id || ' ' ||
            COALESCE(json_extract(job.document_json, '$.error'), '') AS search_text
    FROM match_download_jobs AS job";

pub(super) const ANALYSIS_ACTIVITY_SQL: &str = "
    SELECT
        'analysis:' || run.id AS activity_id,
        'analysis' AS source_kind,
        run.id AS source_id,
        CASE WHEN run.status = 'interrupted' THEN 'failed' ELSE run.status END AS status,
        run.updated_at,
        json_object('run', json(run.document_json), 'demo', json(demo.document_json)) AS document_json,
        'analysis:' || run.id || ' analysis ' || run.id || ' ' || run.demo_id || ' ' ||
            run.status || ' ' || run.stage || ' ' || COALESCE(run.error, '') || ' ' ||
            demo.display_name AS search_text
    FROM analysis_runs AS run
    INNER JOIN demos AS demo ON demo.id = run.demo_id";

pub(super) const ACTIVITY_SUMMARY_SQL: &str = "
    SELECT
        COALESCE(SUM(total), 0),
        COALESCE(SUM(active), 0),
        COALESCE(SUM(failed), 0),
        COALESCE(SUM(completed), 0),
        COALESCE(SUM(cancelled), 0)
    FROM (
        SELECT
            COUNT(*) AS total,
            COALESCE(SUM(status NOT IN ('completed', 'failed', 'cancelled')), 0) AS active,
            COALESCE(SUM(status = 'failed'), 0) AS failed,
            COALESCE(SUM(status = 'completed'), 0) AS completed,
            COALESCE(SUM(status = 'cancelled'), 0) AS cancelled
        FROM recording_jobs
        WHERE NOT EXISTS (
            SELECT 1 FROM dismissed_activities AS dismissed
            WHERE dismissed.kind = 'recording' AND dismissed.id = recording_jobs.id
        )
        UNION ALL
        SELECT
            COUNT(*),
            COALESCE(SUM(status NOT IN ('completed', 'failed', 'cancelled')), 0),
            COALESCE(SUM(status = 'failed'), 0),
            COALESCE(SUM(status = 'completed'), 0),
            COALESCE(SUM(status = 'cancelled'), 0)
        FROM export_jobs
        WHERE NOT EXISTS (
            SELECT 1 FROM dismissed_activities AS dismissed
            WHERE dismissed.kind = 'export' AND dismissed.id = export_jobs.id
        )
        UNION ALL
        SELECT
            COUNT(*),
            COALESCE(SUM(status NOT IN ('completed', 'failed', 'cancelled')), 0),
            COALESCE(SUM(status = 'failed'), 0),
            COALESCE(SUM(status = 'completed'), 0),
            COALESCE(SUM(status = 'cancelled'), 0)
        FROM match_download_jobs
        WHERE NOT EXISTS (
            SELECT 1 FROM dismissed_activities AS dismissed
            WHERE dismissed.kind = 'download' AND dismissed.id = match_download_jobs.id
        )
        UNION ALL
        SELECT
            COUNT(*),
            COALESCE(SUM(status IN ('queued', 'running')), 0),
            COALESCE(SUM(status IN ('failed', 'interrupted')), 0),
            COALESCE(SUM(status = 'completed'), 0),
            COALESCE(SUM(status = 'cancelled'), 0)
        FROM analysis_runs
        WHERE NOT EXISTS (
            SELECT 1 FROM dismissed_activities AS dismissed
            WHERE dismissed.kind = 'analysis' AND dismissed.id = analysis_runs.id
        )
    )";

pub(super) const DOWNLOAD_RETRYABILITY_SQL: &str = "
    SELECT job.id, match_record.steam_id,
           CASE WHEN
                job.status IN ('failed', 'cancelled')
                AND NOT EXISTS (
                    SELECT 1 FROM match_download_jobs AS active
                    WHERE active.match_record_id = job.match_record_id
                      AND active.status NOT IN ('completed', 'cancelled', 'failed')
                )
                AND NOT EXISTS (
                    SELECT 1 FROM match_download_jobs AS newer
                    WHERE newer.match_record_id = job.match_record_id
                      AND (
                        newer.updated_at > job.updated_at
                        OR (newer.updated_at = job.updated_at AND newer.id < job.id)
                      )
                )
                AND match_record.id IS NOT NULL
                AND json_extract(match_record.document_json, '$.demo_id') IS NULL
                AND json_extract(match_record.document_json, '$.demo_status') <> 'downloaded'
           THEN 1 ELSE 0 END
    FROM match_download_jobs AS job
    LEFT JOIN steam_matches AS match_record ON match_record.id = job.match_record_id";

/// Retryability and the owning Project of each recording row, read in the
/// same snapshot as the page so the two cannot disagree.
pub(super) const RECORDING_RETRYABILITY_SQL: &str = "
    SELECT job.id,
           CASE WHEN
               job.status IN ('failed', 'cancelled')
               AND NOT EXISTS (
                   SELECT 1 FROM recording_jobs AS child WHERE child.retry_of = job.id
               )
               AND NOT EXISTS (
                   SELECT 1 FROM recording_jobs AS active
                    WHERE active.status NOT IN ('completed', 'failed', 'cancelled')
               )
           THEN 1 ELSE 0 END,
           (
               SELECT owner.project_id FROM project_recording_runs AS owner
                WHERE owner.recording_job_id = job.id
           )
      FROM recording_jobs AS job";

pub(super) const ANALYSIS_RETRYABILITY_SQL: &str = "
    SELECT run.id,
           CASE WHEN
               run.status IN ('failed', 'interrupted', 'cancelled')
               AND NOT EXISTS (
                   SELECT 1 FROM analysis_runs AS active
                   WHERE active.demo_id = run.demo_id
                     AND active.status IN ('queued', 'running')
               )
               AND NOT EXISTS (
                   SELECT 1 FROM analysis_runs AS newer
                   WHERE newer.demo_id = run.demo_id
                     AND (
                       newer.created_at > run.created_at
                       OR (newer.created_at = run.created_at AND newer.id < run.id)
                     )
               )
               AND NOT EXISTS (
                   SELECT 1 FROM analyses WHERE analyses.demo_id = run.demo_id
               )
               AND EXISTS (
                   SELECT 1 FROM demos
                   WHERE demos.id = run.demo_id
                     AND demos.status NOT IN ('missing', 'indexing', 'analyzing')
               )
           THEN 1 ELSE 0 END
      FROM analysis_runs AS run";

#[derive(Debug, Clone, Copy)]
pub(super) struct ActivityBranch {
    pub(super) source_sql: &'static str,
}

impl ActivityBranch {
    pub(super) const fn for_kind(kind: ActivityKind) -> Self {
        Self {
            source_sql: match kind {
                ActivityKind::Recording => RECORDING_ACTIVITY_SQL,
                ActivityKind::Export => EXPORT_ACTIVITY_SQL,
                ActivityKind::Download => DOWNLOAD_ACTIVITY_SQL,
                ActivityKind::Analysis => ANALYSIS_ACTIVITY_SQL,
            },
        }
    }
}

pub(super) const ALL_ACTIVITY_KINDS: [ActivityKind; 4] = [
    ActivityKind::Recording,
    ActivityKind::Export,
    ActivityKind::Download,
    ActivityKind::Analysis,
];

fn selected_activity_branches(kind: Option<ActivityKind>) -> Vec<ActivityBranch> {
    kind.map_or_else(
        || {
            ALL_ACTIVITY_KINDS
                .into_iter()
                .map(ActivityBranch::for_kind)
                .collect()
        },
        |kind| vec![ActivityBranch::for_kind(kind)],
    )
}

pub(super) fn activity_page_sql(kind: Option<ActivityKind>) -> String {
    let branches = selected_activity_branches(kind);
    if let [branch] = branches.as_slice() {
        return format!(
            "SELECT source_kind, source_id, document_json
               FROM ({}) AS activity{ACTIVITY_FILTER_SQL}
              ORDER BY updated_at DESC, activity_id ASC
              LIMIT :limit OFFSET :offset",
            branch.source_sql
        );
    }

    let candidates = branches
        .iter()
        .map(|branch| {
            format!(
                "SELECT * FROM (
                    SELECT activity_id, source_kind, source_id, updated_at, document_json
                      FROM ({}) AS activity{ACTIVITY_FILTER_SQL}
                     ORDER BY updated_at DESC, activity_id ASC
                     LIMIT :window
                )",
                branch.source_sql
            )
        })
        .collect::<Vec<_>>()
        .join(" UNION ALL ");
    format!(
        "SELECT source_kind, source_id, document_json
           FROM ({candidates}) AS page_candidates
          ORDER BY updated_at DESC, activity_id ASC
          LIMIT :limit OFFSET :offset"
    )
}

pub(super) fn activity_count_sql(kind: Option<ActivityKind>) -> String {
    let counts = selected_activity_branches(kind)
        .iter()
        .map(|branch| {
            format!(
                "SELECT COUNT(*) AS count
                   FROM ({}) AS activity{ACTIVITY_FILTER_SQL}",
                branch.source_sql
            )
        })
        .collect::<Vec<_>>();
    if let [count] = counts.as_slice() {
        count.clone()
    } else {
        format!(
            "SELECT COALESCE(SUM(count), 0) FROM ({})",
            counts.join(" UNION ALL ")
        )
    }
}

pub(super) fn download_retryability_sql(downloads: usize) -> String {
    let parameters = (1..=downloads)
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{DOWNLOAD_RETRYABILITY_SQL} WHERE job.id IN ({parameters})")
}

pub(super) fn recording_retryability_sql(recordings: usize) -> String {
    let parameters = (1..=recordings)
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{RECORDING_RETRYABILITY_SQL} WHERE job.id IN ({parameters})")
}

pub(super) fn analysis_retryability_sql(analyses: usize) -> String {
    let parameters = (1..=analyses)
        .map(|index| format!("?{index}"))
        .collect::<Vec<_>>()
        .join(", ");
    format!("{ANALYSIS_RETRYABILITY_SQL} WHERE run.id IN ({parameters})")
}
