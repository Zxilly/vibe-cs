//! Current `SQLite` DDL for the unreleased storage contract.

pub(super) const CURRENT_SCHEMA: &str = r"
    CREATE TABLE IF NOT EXISTS app_config (
        key TEXT PRIMARY KEY NOT NULL,
        document_json TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS projects (
        id TEXT PRIMARY KEY NOT NULL,
        name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 200),
        revision INTEGER NOT NULL CHECK(revision >= 1),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS project_change_groups (
        id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT NOT NULL,
        from_revision INTEGER NOT NULL CHECK(from_revision >= 1),
        to_revision INTEGER NOT NULL CHECK(to_revision > from_revision),
        status TEXT NOT NULL CHECK(status IN ('completed', 'interrupted')),
        reverts_change_group_id TEXT UNIQUE,
        created_at TEXT NOT NULL,
        completed_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE,
        FOREIGN KEY (reverts_change_group_id) REFERENCES project_change_groups(id) ON DELETE RESTRICT,
        UNIQUE(project_id, to_revision)
    );

    CREATE INDEX IF NOT EXISTS projects_updated_idx ON projects(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS project_change_groups_project_idx
        ON project_change_groups(project_id, to_revision DESC);

    CREATE TABLE IF NOT EXISTS demos (
        id TEXT PRIMARY KEY NOT NULL,
        path TEXT NOT NULL UNIQUE,
        file_name TEXT NOT NULL,
        display_name TEXT NOT NULL,
        source TEXT NOT NULL,
        status TEXT NOT NULL,
        map_name TEXT,
        match_date TEXT,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        content_sha256 TEXT
    );

    CREATE TABLE IF NOT EXISTS demo_metadata (
        demo_id TEXT PRIMARY KEY NOT NULL,
        match_source TEXT CHECK(match_source IS NULL OR match_source IN (
            'challengermode', 'ebot', 'esl', 'esplay', 'esportal', 'esportligaen', 'faceit',
            'fastcup', 'five_eplay', 'matchzy', 'perfect_world', 'pracc', 'renown', 'valve'
        )),
        updated_at TEXT NOT NULL,
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE
    );

    CREATE INDEX IF NOT EXISTS demo_metadata_match_source_demo_idx
        ON demo_metadata(match_source, demo_id);

    CREATE TABLE IF NOT EXISTS review_tags (
        id TEXT PRIMARY KEY NOT NULL,
        name TEXT NOT NULL,
        name_key TEXT NOT NULL UNIQUE,
        color TEXT NOT NULL CHECK(length(color) = 7 AND substr(color, 1, 1) = '#'),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS demo_tag_assignments (
        demo_id TEXT NOT NULL,
        tag_id TEXT NOT NULL,
        position INTEGER NOT NULL CHECK(position >= 0 AND position < 32),
        PRIMARY KEY(demo_id, tag_id),
        UNIQUE(demo_id, position),
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE,
        FOREIGN KEY (tag_id) REFERENCES review_tags(id) ON DELETE CASCADE
    );

    CREATE INDEX IF NOT EXISTS demo_tag_assignments_tag_demo_idx
        ON demo_tag_assignments(tag_id, demo_id);

    CREATE TABLE IF NOT EXISTS player_review_metadata (
        steam_id TEXT PRIMARY KEY NOT NULL,
        comment TEXT NOT NULL CHECK(length(comment) <= 4000 AND instr(comment, char(0)) = 0),
        updated_at TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS player_review_tag_assignments (
        steam_id TEXT NOT NULL,
        tag_id TEXT NOT NULL,
        position INTEGER NOT NULL CHECK(position >= 0 AND position < 32),
        PRIMARY KEY(steam_id, tag_id),
        UNIQUE(steam_id, position),
        FOREIGN KEY (steam_id) REFERENCES player_review_metadata(steam_id) ON DELETE CASCADE,
        FOREIGN KEY (tag_id) REFERENCES review_tags(id) ON DELETE CASCADE
    );

    CREATE INDEX IF NOT EXISTS player_review_tag_assignments_tag_player_idx
        ON player_review_tag_assignments(tag_id, steam_id);

    CREATE TABLE IF NOT EXISTS round_review_metadata (
        demo_id TEXT NOT NULL,
        source_sha256 TEXT NOT NULL CHECK(length(source_sha256) = 64),
        round INTEGER NOT NULL CHECK(round >= 1),
        comment TEXT NOT NULL CHECK(length(comment) <= 4000 AND instr(comment, char(0)) = 0),
        updated_at TEXT NOT NULL,
        PRIMARY KEY(demo_id, source_sha256, round),
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS round_review_tag_assignments (
        demo_id TEXT NOT NULL,
        source_sha256 TEXT NOT NULL,
        round INTEGER NOT NULL,
        tag_id TEXT NOT NULL,
        position INTEGER NOT NULL CHECK(position >= 0 AND position < 32),
        PRIMARY KEY(demo_id, source_sha256, round, tag_id),
        UNIQUE(demo_id, source_sha256, round, position),
        FOREIGN KEY (demo_id, source_sha256, round)
            REFERENCES round_review_metadata(demo_id, source_sha256, round) ON DELETE CASCADE,
        FOREIGN KEY (tag_id) REFERENCES review_tags(id) ON DELETE CASCADE
    );

    CREATE INDEX IF NOT EXISTS round_review_tag_assignments_tag_round_idx
        ON round_review_tag_assignments(tag_id, demo_id, source_sha256, round);

    CREATE TABLE IF NOT EXISTS analyses (
        demo_id TEXT PRIMARY KEY NOT NULL,
        producer_run_id TEXT NOT NULL UNIQUE,
        producer_status TEXT NOT NULL CHECK(producer_status = 'completed'),
        document_json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE,
        FOREIGN KEY (producer_run_id, demo_id, producer_status)
            REFERENCES analysis_runs(id, demo_id, status)
            ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS analysis_runs (
        id TEXT PRIMARY KEY NOT NULL,
        demo_id TEXT NOT NULL,
        input_sha256 TEXT,
        input_size INTEGER CHECK(input_size IS NULL OR input_size >= 0),
        status TEXT NOT NULL CHECK(status IN ('queued', 'running', 'completed', 'failed', 'interrupted', 'cancelled')),
        stage TEXT NOT NULL CHECK(stage IN (
            'validating_input', 'parser_queued', 'parser_running', 'projecting',
            'completed', 'failed', 'interrupted', 'cancelled'
        )),
        error TEXT CHECK(error IS NULL OR length(error) <= 2000),
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE,
        UNIQUE(id, demo_id, status),
        CHECK((input_sha256 IS NULL) = (input_size IS NULL)),
        CHECK(stage IN ('validating_input', 'failed', 'interrupted', 'cancelled') OR input_sha256 IS NOT NULL),
        CHECK(input_sha256 IS NULL OR (
            length(input_sha256) = 64
            AND input_sha256 = lower(input_sha256)
            AND input_sha256 NOT GLOB '*[^0-9a-f]*'
        )),
        CHECK(
            (status = 'queued' AND stage IN ('validating_input', 'parser_queued'))
            OR (status = 'running' AND stage IN ('parser_running', 'projecting'))
            OR (status = 'completed' AND stage = 'completed')
            OR (status = 'failed' AND stage = 'failed')
            OR (status = 'interrupted' AND stage = 'interrupted')
            OR (status = 'cancelled' AND stage = 'cancelled')
        ),
        CHECK(
            (status IN ('failed', 'interrupted') AND error IS NOT NULL)
            OR (status NOT IN ('failed', 'interrupted') AND error IS NULL)
        )
    );

    CREATE TABLE IF NOT EXISTS analysis_run_events (
        run_id TEXT NOT NULL,
        sequence INTEGER NOT NULL CHECK(sequence >= 0 AND sequence < 32),
        stage TEXT NOT NULL CHECK(stage IN (
            'validating_input', 'parser_queued', 'parser_running', 'projecting',
            'completed', 'failed', 'interrupted', 'cancelled'
        )),
        message_code TEXT NOT NULL CHECK(message_code IN (
            'input_validation_started', 'input_verified', 'parser_started',
            'projection_started', 'completed', 'failed', 'interrupted', 'cancelled'
        )),
        detail TEXT CHECK(detail IS NULL OR length(detail) <= 2000),
        created_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        PRIMARY KEY(run_id, sequence),
        FOREIGN KEY (run_id) REFERENCES analysis_runs(id) ON DELETE CASCADE,
        CHECK(
            (stage = 'validating_input' AND message_code = 'input_validation_started')
            OR (stage = 'parser_queued' AND message_code = 'input_verified')
            OR (stage = 'parser_running' AND message_code = 'parser_started')
            OR (stage = 'projecting' AND message_code = 'projection_started')
            OR (stage = 'completed' AND message_code = 'completed')
            OR (stage = 'failed' AND message_code = 'failed')
            OR (stage = 'interrupted' AND message_code = 'interrupted')
            OR (stage = 'cancelled' AND message_code = 'cancelled')
        )
    );

    CREATE TABLE IF NOT EXISTS recorded_clips (
        id TEXT PRIMARY KEY NOT NULL,
        demo_id TEXT,
        title TEXT NOT NULL,
        category TEXT NOT NULL,
        path TEXT NOT NULL UNIQUE,
        spec_fingerprint TEXT,
        created_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE SET NULL
    );

    CREATE TABLE IF NOT EXISTS media_assets (
        id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT,
        kind TEXT NOT NULL,
        name TEXT NOT NULL,
        path TEXT NOT NULL,
        created_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS export_jobs (
        id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        status TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS recording_jobs (
        id TEXT PRIMARY KEY NOT NULL,
        status TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS steam_matches (
        id TEXT PRIMARY KEY NOT NULL,
        steam_id TEXT NOT NULL,
        match_id TEXT NOT NULL,
        synced_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        UNIQUE(steam_id, match_id)
    );

    CREATE TABLE IF NOT EXISTS match_download_jobs (
        id TEXT PRIMARY KEY NOT NULL,
        match_record_id TEXT NOT NULL,
        status TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (match_record_id) REFERENCES steam_matches(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS cosmetic_plans (
        id TEXT PRIMARY KEY NOT NULL,
        demo_id TEXT NOT NULL,
        name TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (demo_id) REFERENCES demos(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS player_match_items (
        demo_id TEXT NOT NULL,
        steam_id TEXT NOT NULL,
        player_name TEXT NOT NULL,
        player_name_key TEXT NOT NULL CHECK(length(player_name_key) > 0),
        team TEXT,
        team_key TEXT,
        kills INTEGER NOT NULL CHECK(kills >= 0),
        deaths INTEGER NOT NULL CHECK(deaths >= 0),
        assists INTEGER NOT NULL CHECK(assists >= 0),
        headshots INTEGER NOT NULL CHECK(headshots >= 0),
        damage INTEGER NOT NULL CHECK(damage >= 0),
        adr REAL CHECK(adr IS NULL OR adr >= 0),
        kill_death_ratio REAL CHECK(kill_death_ratio IS NULL OR kill_death_ratio >= 0),
        PRIMARY KEY(demo_id, steam_id),
        FOREIGN KEY (demo_id) REFERENCES analyses(demo_id) ON DELETE CASCADE,
        CHECK((team IS NULL) = (team_key IS NULL))
    );

    CREATE TABLE IF NOT EXISTS lineup_map_items (
        demo_id TEXT NOT NULL,
        lineup_id TEXT NOT NULL CHECK(length(lineup_id) = 64),
        opponent_lineup_id TEXT NOT NULL CHECK(length(opponent_lineup_id) = 64),
        team_slot TEXT NOT NULL CHECK(team_slot IN ('A', 'B')),
        rounds_for INTEGER NOT NULL CHECK(rounds_for >= 0),
        rounds_against INTEGER NOT NULL CHECK(rounds_against >= 0),
        PRIMARY KEY(demo_id, lineup_id),
        UNIQUE(demo_id, team_slot),
        FOREIGN KEY (demo_id) REFERENCES analyses(demo_id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS lineup_map_members (
        demo_id TEXT NOT NULL,
        lineup_id TEXT NOT NULL,
        position INTEGER NOT NULL CHECK(position BETWEEN 0 AND 4),
        steam_id TEXT NOT NULL,
        PRIMARY KEY(demo_id, lineup_id, steam_id),
        UNIQUE(demo_id, lineup_id, position),
        FOREIGN KEY (demo_id, lineup_id) REFERENCES lineup_map_items(demo_id, lineup_id)
            ON DELETE CASCADE,
        FOREIGN KEY (demo_id, steam_id) REFERENCES player_match_items(demo_id, steam_id)
            ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS agent_sessions (
        id TEXT PRIMARY KEY NOT NULL,
        title TEXT NOT NULL CHECK(length(title) <= 200 AND instr(title, char(0)) = 0),
        title_key TEXT NOT NULL,
        created_at TEXT NOT NULL,
        updated_at TEXT NOT NULL
    );

    CREATE TABLE IF NOT EXISTS agent_session_entries (
        session_id TEXT NOT NULL,
        sequence INTEGER NOT NULL CHECK(sequence >= 0),
        kind TEXT NOT NULL CHECK(kind IN ('user', 'tool_decision', 'assistant')),
        created_at TEXT NOT NULL,
        search_text TEXT NOT NULL,
        document_json TEXT NOT NULL,
        PRIMARY KEY(session_id, sequence),
        FOREIGN KEY (session_id) REFERENCES agent_sessions(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS project_recording_runs (
        recording_job_id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT NOT NULL,
        created_at TEXT NOT NULL,
        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS pending_project_exports (
        recording_job_id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT NOT NULL,
        status TEXT NOT NULL CHECK(status IN ('waiting_for_recording', 'export_started', 'cancelled', 'failed')),
        updated_at TEXT NOT NULL,
        document_json TEXT NOT NULL,
        FOREIGN KEY (project_id) REFERENCES projects(id) ON DELETE CASCADE
    );

    CREATE TABLE IF NOT EXISTS dismissed_activities (
        kind TEXT NOT NULL,
        id TEXT NOT NULL,
        dismissed_at TEXT NOT NULL,
        PRIMARY KEY (kind, id)
    );

    CREATE INDEX IF NOT EXISTS demos_status_idx ON demos(status);
    CREATE INDEX IF NOT EXISTS demos_activity_status_idx ON demos(status, updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS demos_map_idx ON demos(map_name);
    CREATE INDEX IF NOT EXISTS demos_updated_idx ON demos(updated_at DESC);
    CREATE INDEX IF NOT EXISTS analysis_runs_demo_idx ON analysis_runs(demo_id, created_at DESC, id);
    CREATE INDEX IF NOT EXISTS analysis_runs_activity_idx ON analysis_runs(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS analysis_runs_activity_status_idx ON analysis_runs(status, updated_at DESC, id);
    CREATE UNIQUE INDEX IF NOT EXISTS analysis_runs_one_active_demo_idx ON analysis_runs(demo_id)
        WHERE status IN ('queued', 'running');
    CREATE INDEX IF NOT EXISTS recorded_clips_created_idx ON recorded_clips(created_at DESC);
    CREATE INDEX IF NOT EXISTS recorded_clips_spec_fingerprint_idx
        ON recorded_clips(spec_fingerprint, created_at DESC);
    CREATE INDEX IF NOT EXISTS pending_project_exports_project_idx
        ON pending_project_exports(project_id, updated_at DESC);
    CREATE INDEX IF NOT EXISTS pending_project_exports_status_idx
        ON pending_project_exports(status, updated_at DESC);
    CREATE INDEX IF NOT EXISTS media_assets_project_idx ON media_assets(project_id);
    CREATE INDEX IF NOT EXISTS export_jobs_project_idx ON export_jobs(project_id, updated_at DESC);
    CREATE INDEX IF NOT EXISTS export_jobs_activity_idx ON export_jobs(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS export_jobs_activity_status_idx ON export_jobs(status, updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS recording_jobs_activity_idx ON recording_jobs(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS recording_jobs_activity_status_idx ON recording_jobs(status, updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS steam_matches_account_idx ON steam_matches(steam_id, match_id DESC);
    CREATE INDEX IF NOT EXISTS match_download_jobs_match_idx
        ON match_download_jobs(match_record_id, updated_at DESC);
    CREATE UNIQUE INDEX IF NOT EXISTS match_download_jobs_one_active_per_match
        ON match_download_jobs(match_record_id)
        WHERE status NOT IN ('completed', 'cancelled', 'failed');
    CREATE INDEX IF NOT EXISTS match_download_jobs_activity_idx
        ON match_download_jobs(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS match_download_jobs_activity_status_idx
        ON match_download_jobs(status, updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS cosmetic_plans_demo_idx ON cosmetic_plans(demo_id, updated_at DESC);
    CREATE UNIQUE INDEX IF NOT EXISTS demos_content_sha256_unique
        ON demos(content_sha256) WHERE content_sha256 IS NOT NULL;
    CREATE INDEX IF NOT EXISTS player_match_player_idx
        ON player_match_items(steam_id, demo_id);
    CREATE INDEX IF NOT EXISTS player_match_name_idx
        ON player_match_items(player_name_key, steam_id);
    CREATE INDEX IF NOT EXISTS player_match_team_idx
        ON player_match_items(team_key, steam_id);
    CREATE INDEX IF NOT EXISTS lineup_map_lineup_idx
        ON lineup_map_items(lineup_id, demo_id);
    CREATE INDEX IF NOT EXISTS lineup_member_player_idx
        ON lineup_map_members(steam_id, lineup_id);
    CREATE INDEX IF NOT EXISTS agent_sessions_updated_idx ON agent_sessions(updated_at DESC, id);
    CREATE INDEX IF NOT EXISTS agent_session_entries_kind_idx ON agent_session_entries(session_id, kind);
";
