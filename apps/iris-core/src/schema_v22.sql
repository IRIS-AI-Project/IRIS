CREATE TABLE background_jobs (
                id TEXT PRIMARY KEY, type TEXT NOT NULL, status TEXT NOT NULL, payload_json TEXT NOT NULL,
                attempts INTEGER NOT NULL DEFAULT 0, available_at TEXT NOT NULL, created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL, error_text TEXT
            , idempotency_key TEXT, lease_owner TEXT, lease_until TEXT, completed_at TEXT, result_json TEXT, diagnostics_json TEXT);

CREATE TABLE character_emotion_causes (
                id TEXT PRIMARY KEY, relationship_id TEXT NOT NULL, participant_key TEXT NOT NULL,
                emotion TEXT NOT NULL, event_kind TEXT NOT NULL, event_id TEXT, fingerprint TEXT NOT NULL,
                payload_json TEXT NOT NULL, status TEXT NOT NULL, created_at TEXT NOT NULL, updated_at TEXT NOT NULL
            );

CREATE TABLE character_participant_states (
                relationship_id TEXT NOT NULL,
                participant_key TEXT NOT NULL,
                role TEXT NOT NULL,
                facets_json TEXT NOT NULL,
                evidence_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (relationship_id, participant_key)
            );

CREATE TABLE character_reflections (
                id TEXT PRIMARY KEY, relationship_id TEXT NOT NULL, trigger_event_id TEXT NOT NULL,
                text TEXT NOT NULL, significance REAL NOT NULL, primary_emotion TEXT NOT NULL,
                idempotency_key TEXT NOT NULL UNIQUE, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                deleted_at TEXT
            , namespace TEXT NOT NULL DEFAULT 'subjective_reflection', trigger_kind TEXT NOT NULL DEFAULT 'event', trigger_event_ids_json TEXT NOT NULL DEFAULT '[]', source_message_ids_json TEXT NOT NULL DEFAULT '[]', source_episode_id TEXT, status TEXT NOT NULL DEFAULT 'active', generator_version TEXT NOT NULL DEFAULT 'reflection-v2', model TEXT, metadata_json TEXT NOT NULL DEFAULT '{}');

CREATE TABLE character_relationship_daily_budgets (
                relationship_id TEXT NOT NULL, participant_key TEXT NOT NULL, day TEXT NOT NULL,
                facet TEXT NOT NULL, delta_used REAL NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY(relationship_id, participant_key, day, facet)
            );

CREATE TABLE character_state_events (
                id TEXT PRIMARY KEY,
                relationship_id TEXT NOT NULL,
                participant_key TEXT,
                event_kind TEXT NOT NULL,
                confidence REAL NOT NULL,
                intensity REAL NOT NULL,
                cause_message_ids_json TEXT NOT NULL,
                delta_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            , idempotency_key TEXT);

CREATE TABLE character_state_snapshots (
                relationship_id TEXT PRIMARY KEY,
                schema_version INTEGER NOT NULL,
                state_json TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

CREATE TABLE coding_task_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL REFERENCES coding_tasks(id) ON DELETE CASCADE,
                type TEXT NOT NULL,
                level TEXT NOT NULL,
                message TEXT NOT NULL,
                payload_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL
            );

CREATE TABLE coding_task_instructions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                task_id TEXT NOT NULL REFERENCES coding_tasks(id) ON DELETE CASCADE,
                text TEXT NOT NULL,
                status TEXT NOT NULL CHECK(status IN ('pending', 'consumed')),
                created_at TEXT NOT NULL,
                consumed_at TEXT
            );

CREATE TABLE coding_tasks (
                id TEXT PRIMARY KEY,
                session_id TEXT,
                source_message_id TEXT,
                objective TEXT NOT NULL,
                model TEXT NOT NULL,
                project_root TEXT NOT NULL,
                workspace_name TEXT NOT NULL,
                workspace_path TEXT,
                context_files_json TEXT NOT NULL DEFAULT '[]',
                base_manifest_json TEXT NOT NULL DEFAULT '{}',
                result_json TEXT NOT NULL DEFAULT '{}',
                patch_text TEXT,
                status TEXT NOT NULL CHECK(status IN (
                    'pending', 'running', 'waiting_for_input', 'review_ready',
                    'failed', 'cancelled', 'applied', 'conflicted'
                )),
                cancellation_requested INTEGER NOT NULL DEFAULT 0,
                error_text TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                completed_at TEXT
            );

CREATE TABLE companion_relationships (
                id TEXT PRIMARY KEY, character_id TEXT NOT NULL, user_id TEXT NOT NULL,
                created_at TEXT NOT NULL, updated_at TEXT NOT NULL, first_interaction_at TEXT,
                last_interaction_at TEXT, total_interactions INTEGER NOT NULL DEFAULT 0,
                metadata_json TEXT NOT NULL DEFAULT '{}'
            );

CREATE TABLE consolidation_runs (
                idempotency_key TEXT PRIMARY KEY,
                relationship_id TEXT,
                episode_id TEXT,
                start_sequence INTEGER,
                through_sequence INTEGER,
                end_message_id TEXT NOT NULL,
                pipeline_version TEXT,
                source_message_ids_json TEXT,
                status TEXT NOT NULL,
                result_json TEXT,
                section_errors_json TEXT,
                created_at TEXT,
                applied_at TEXT NOT NULL
            );

CREATE TABLE conversation_episodes (
                id TEXT PRIMARY KEY, timeline_id TEXT NOT NULL, status TEXT NOT NULL,
                started_at TEXT NOT NULL, last_activity_at TEXT NOT NULL, ended_at TEXT,
                boundary_reason TEXT, title TEXT, message_count INTEGER NOT NULL DEFAULT 0,
                token_estimate INTEGER NOT NULL DEFAULT 0, summary_status TEXT NOT NULL DEFAULT 'none',
                summary_version INTEGER NOT NULL DEFAULT 0, metadata_json TEXT NOT NULL DEFAULT '{}'
            );

CREATE TABLE conversation_messages (
                id TEXT PRIMARY KEY, timeline_id TEXT NOT NULL, episode_id TEXT, role TEXT NOT NULL,
                content TEXT NOT NULL, client_message_id TEXT, utterance_id TEXT, generation INTEGER,
                status TEXT NOT NULL, input_mode TEXT NOT NULL, language TEXT, created_at TEXT NOT NULL,
                completed_at TEXT, cancelled_at TEXT, corrected_content TEXT,
                legacy_source_id INTEGER UNIQUE, metadata_json TEXT NOT NULL DEFAULT '{}', sequence_no INTEGER, turn_id TEXT, reply_to_message_id TEXT, session_id TEXT,
                UNIQUE(timeline_id, client_message_id)
            );

CREATE TABLE conversation_observations (
                message_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                turn_id TEXT NOT NULL,
                utterance_id TEXT NOT NULL,
                generation INTEGER NOT NULL,
                speaker_role TEXT NOT NULL,
                speaker_confidence REAL NOT NULL,
                addressedness REAL NOT NULL,
                addressed_confidence REAL NOT NULL,
                end_of_turn_confidence REAL NOT NULL,
                significance REAL NOT NULL,
                decision_action TEXT,
                decision_reason TEXT,
                metadata_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

CREATE TABLE conversation_timelines (
                id TEXT PRIMARY KEY, relationship_id TEXT NOT NULL, created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL, current_episode_id TEXT, latest_message_id TEXT,
                metadata_json TEXT NOT NULL DEFAULT '{}'
            , active_session_id TEXT);

CREATE TABLE conversation_turn_state (
                timeline_id TEXT NOT NULL,
                session_key TEXT NOT NULL,
                generation INTEGER NOT NULL DEFAULT 0,
                active_turn_id TEXT,
                active_user_message_id TEXT,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (timeline_id, session_key)
            );

CREATE TABLE conversation_usage (id INTEGER PRIMARY KEY CHECK (id = 1), active_seconds REAL NOT NULL DEFAULT 0 CHECK (active_seconds >= 0), tracking_started_at TEXT NOT NULL);

CREATE TABLE episode_checkpoints (
                id TEXT PRIMARY KEY,
                episode_id TEXT NOT NULL,
                version INTEGER NOT NULL DEFAULT 1,
                through_sequence INTEGER NOT NULL,
                topic_text TEXT NOT NULL DEFAULT '',
                summary_text TEXT NOT NULL,
                decisions_json TEXT NOT NULL DEFAULT '[]',
                open_questions_json TEXT NOT NULL DEFAULT '[]',
                source_message_ids_json TEXT NOT NULL,
                input_message_ids_json TEXT NOT NULL DEFAULT '[]',
                prompt_version TEXT,
                model_id TEXT,
                created_at TEXT NOT NULL,
                superseded_at TEXT,
                UNIQUE(episode_id, through_sequence)
            );

CREATE TABLE episode_summaries (
                id TEXT PRIMARY KEY, episode_id TEXT NOT NULL, version INTEGER NOT NULL,
                summary_text TEXT NOT NULL, topics_json TEXT NOT NULL DEFAULT '[]',
                decisions_json TEXT NOT NULL DEFAULT '[]', open_loops_json TEXT NOT NULL DEFAULT '[]',
                emotional_context_json TEXT NOT NULL DEFAULT '{}', referenced_entities_json TEXT NOT NULL DEFAULT '[]',
                source_message_ids_json TEXT NOT NULL DEFAULT '[]', model_id TEXT,
                prompt_version TEXT NOT NULL, created_at TEXT NOT NULL, superseded_at TEXT
            );

CREATE VIRTUAL TABLE episode_summary_fts USING fts5(summary_id UNINDEXED, text, tokenize='unicode61');

CREATE TABLE 'episode_summary_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'episode_summary_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'episode_summary_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'episode_summary_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'episode_summary_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE memory_audit (
                id TEXT PRIMARY KEY, memory_id TEXT, action TEXT NOT NULL, actor TEXT NOT NULL,
                before_json TEXT, after_json TEXT, reason TEXT, source_message_ids_json TEXT NOT NULL DEFAULT '[]',
                created_at TEXT NOT NULL
            );

CREATE TABLE memory_clarifications (
                id TEXT PRIMARY KEY,
                relationship_id TEXT NOT NULL,
                slot_key TEXT NOT NULL,
                object_key TEXT,
                reason TEXT NOT NULL,
                question TEXT NOT NULL,
                candidate_json TEXT NOT NULL,
                source_message_ids_json TEXT NOT NULL DEFAULT '[]',
                status TEXT NOT NULL
                    CHECK(status IN ('pending', 'asked', 'accepted', 'rejected', 'expired')),
                asked_on_message_id TEXT,
                resolution_message_id TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );

CREATE VIRTUAL TABLE memory_commitment_fts USING fts5(commitment_id UNINDEXED, text, tokenize='unicode61');

CREATE TABLE 'memory_commitment_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'memory_commitment_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'memory_commitment_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'memory_commitment_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'memory_commitment_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE memory_commitments (
                id TEXT PRIMARY KEY,
                relationship_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                details TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'open',
                importance REAL NOT NULL DEFAULT 0.6,
                confidence REAL NOT NULL DEFAULT 0.7,
                user_locked INTEGER NOT NULL DEFAULT 0,
                due_at TEXT,
                source_episode_id TEXT,
                extractor_version TEXT NOT NULL DEFAULT 'memory-v11',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                completed_at TEXT
            , target_slot TEXT);

CREATE TABLE memory_conflicts (
                id TEXT PRIMARY KEY,
                relationship_id TEXT NOT NULL,
                existing_entity_type TEXT,
                existing_entity_id TEXT,
                proposed_entity_type TEXT,
                proposed_entity_id TEXT,
                reason TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'open',
                resolution TEXT,
                created_at TEXT NOT NULL,
                resolved_at TEXT
            );

CREATE TABLE memory_evidence (
                id TEXT PRIMARY KEY,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                message_id TEXT,
                episode_id TEXT,
                source_role TEXT NOT NULL DEFAULT 'user',
                source_quality REAL NOT NULL DEFAULT 1.0,
                evidence_kind TEXT NOT NULL DEFAULT 'assertion',
                stt_confidence REAL,
                created_at TEXT NOT NULL,
                UNIQUE(entity_type, entity_id, message_id, episode_id, evidence_kind)
            );

CREATE VIRTUAL TABLE memory_fts USING fts5(memory_id UNINDEXED, text, tokenize='unicode61');

CREATE TABLE 'memory_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'memory_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'memory_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'memory_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'memory_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE memory_items (
                id TEXT PRIMARY KEY, relationship_id TEXT NOT NULL, scope TEXT NOT NULL, kind TEXT NOT NULL,
                subject TEXT NOT NULL, predicate TEXT NOT NULL, value_text TEXT NOT NULL, canonical_text TEXT NOT NULL,
                importance REAL NOT NULL DEFAULT 0.5, confidence REAL NOT NULL DEFAULT 0.5,
                sensitivity TEXT NOT NULL DEFAULT 'normal', status TEXT NOT NULL DEFAULT 'active',
                user_locked INTEGER NOT NULL DEFAULT 0, valid_from TEXT, valid_to TEXT, expires_at TEXT,
                source_episode_id TEXT, source_message_ids_json TEXT NOT NULL DEFAULT '[]', extractor_version TEXT NOT NULL,
                supersedes_id TEXT, superseded_by_id TEXT, created_at TEXT NOT NULL, updated_at TEXT NOT NULL,
                last_accessed_at TEXT, access_count INTEGER NOT NULL DEFAULT 0, metadata_json TEXT NOT NULL DEFAULT '{}'
            , extraction_model TEXT, cardinality TEXT NOT NULL DEFAULT 'multi', temporal_semantics TEXT NOT NULL DEFAULT 'atemporal', source_quality REAL NOT NULL DEFAULT 1.0, claim_fingerprint TEXT, slot_key TEXT, object_key TEXT, normalization_version INTEGER NOT NULL DEFAULT 1, search_text TEXT);

CREATE TABLE memory_repair_runs (
                repair_key TEXT PRIMARY KEY,
                status TEXT NOT NULL,
                result_json TEXT NOT NULL DEFAULT '{}',
                created_at TEXT NOT NULL,
                completed_at TEXT
            );

CREATE TABLE memory_suppressions (
            source_message_id TEXT NOT NULL, slot_key TEXT NOT NULL, value_digest TEXT NOT NULL,
            fingerprint_json TEXT NOT NULL, created_at TEXT NOT NULL,
            PRIMARY KEY (source_message_id, slot_key, value_digest));

CREATE VIRTUAL TABLE memory_topic_fts USING fts5(topic_id UNINDEXED, text, tokenize='unicode61');

CREATE TABLE 'memory_topic_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'memory_topic_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'memory_topic_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'memory_topic_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'memory_topic_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE TABLE memory_topic_links (
                topic_id TEXT NOT NULL REFERENCES memory_topics(id) ON DELETE CASCADE,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                created_at TEXT NOT NULL,
                PRIMARY KEY(topic_id, entity_type, entity_id)
            );

CREATE TABLE memory_topic_versions (
                id TEXT PRIMARY KEY,
                topic_id TEXT NOT NULL REFERENCES memory_topics(id) ON DELETE CASCADE,
                version INTEGER NOT NULL,
                title TEXT NOT NULL,
                summary_text TEXT NOT NULL,
                reason TEXT,
                created_at TEXT NOT NULL,
                UNIQUE(topic_id, version)
            );

CREATE TABLE memory_topics (
                id TEXT PRIMARY KEY,
                relationship_id TEXT NOT NULL,
                title TEXT NOT NULL,
                summary_text TEXT NOT NULL,
                status TEXT NOT NULL DEFAULT 'active',
                user_locked INTEGER NOT NULL DEFAULT 0,
                merged_into_id TEXT,
                superseded_by_id TEXT,
                extractor_version TEXT NOT NULL DEFAULT 'memory-v11',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            , topic_key TEXT);

CREATE TABLE schema_migrations (version INTEGER PRIMARY KEY, applied_at TEXT NOT NULL);

CREATE TABLE semantic_index_state (
                namespace TEXT PRIMARY KEY, model_id TEXT NOT NULL, dimension INTEGER NOT NULL,
                backend TEXT NOT NULL, updated_at TEXT NOT NULL
            );

CREATE TABLE semantic_vectors (
                namespace TEXT NOT NULL, item_id TEXT NOT NULL, model_id TEXT NOT NULL,
                dimension INTEGER NOT NULL, vector_json TEXT NOT NULL, updated_at TEXT NOT NULL,
                PRIMARY KEY (namespace, item_id)
            );

CREATE VIRTUAL TABLE timeline_message_fts USING fts5(message_id UNINDEXED, text, tokenize='unicode61');

CREATE TABLE 'timeline_message_fts_config'(k PRIMARY KEY, v) WITHOUT ROWID;

CREATE TABLE 'timeline_message_fts_content'(id INTEGER PRIMARY KEY, c0, c1);

CREATE TABLE 'timeline_message_fts_data'(id INTEGER PRIMARY KEY, block BLOB);

CREATE TABLE 'timeline_message_fts_docsize'(id INTEGER PRIMARY KEY, sz BLOB);

CREATE TABLE 'timeline_message_fts_idx'(segid, term, pgno, PRIMARY KEY(segid, term)) WITHOUT ROWID;

CREATE INDEX idx_background_jobs_available ON background_jobs (status, available_at);

CREATE INDEX idx_background_jobs_lease
                ON background_jobs(status, lease_until);

CREATE UNIQUE INDEX idx_background_jobs_type_idempotency
                ON background_jobs(type, idempotency_key) WHERE idempotency_key IS NOT NULL;

CREATE INDEX idx_character_emotion_causes_relationship_active
                ON character_emotion_causes(relationship_id, participant_key, status, updated_at);

CREATE INDEX idx_character_reflections_relationship_created
                ON character_reflections(relationship_id, created_at);

CREATE UNIQUE INDEX idx_character_state_events_idempotency
                ON character_state_events(idempotency_key) WHERE idempotency_key IS NOT NULL;

CREATE INDEX idx_character_state_events_relationship_created
                ON character_state_events (relationship_id, created_at);

CREATE INDEX idx_coding_task_events_task_id
                ON coding_task_events(task_id, id);

CREATE INDEX idx_coding_task_instructions_pending
                ON coding_task_instructions(task_id, status, id);

CREATE INDEX idx_coding_tasks_status_created
                ON coding_tasks(status, created_at DESC);

CREATE INDEX idx_consolidation_runs_status_applied
               ON consolidation_runs(status, applied_at DESC);

CREATE UNIQUE INDEX idx_conversation_assistant_reply_lease
                   ON conversation_messages(reply_to_message_id)
                   WHERE role = 'assistant' AND reply_to_message_id IS NOT NULL;

CREATE INDEX idx_conversation_episodes_timeline_activity
                ON conversation_episodes (timeline_id, last_activity_at, id);

CREATE INDEX idx_conversation_messages_episode_created
                ON conversation_messages (episode_id, created_at, id);

CREATE INDEX idx_conversation_messages_generation_sequence
                ON conversation_messages(timeline_id, generation, sequence_no);

CREATE INDEX idx_conversation_messages_reply_target
                ON conversation_messages(reply_to_message_id);

CREATE INDEX idx_conversation_messages_session_sequence ON conversation_messages(session_id, sequence_no);

CREATE INDEX idx_conversation_messages_timeline_created
                ON conversation_messages (timeline_id, created_at, id);

CREATE UNIQUE INDEX idx_conversation_messages_timeline_sequence
                ON conversation_messages(timeline_id, sequence_no);

CREATE INDEX idx_conversation_messages_turn
                ON conversation_messages(turn_id, sequence_no);

CREATE INDEX idx_conversation_observations_session_created
                ON conversation_observations (session_id, created_at);

CREATE INDEX idx_conversation_observations_turn
                ON conversation_observations (turn_id);

CREATE INDEX idx_episode_checkpoints_current
                ON episode_checkpoints(episode_id, through_sequence DESC);

CREATE UNIQUE INDEX idx_episode_summaries_version ON episode_summaries (episode_id, version);

CREATE INDEX idx_memory_audit_memory_created ON memory_audit (memory_id, created_at);

CREATE INDEX idx_memory_clarifications_status
                ON memory_clarifications(status, created_at);

CREATE INDEX idx_memory_commitments_relationship_status ON memory_commitments(relationship_id, status, updated_at);

CREATE INDEX idx_memory_conflicts_relationship_status ON memory_conflicts(relationship_id, status, created_at);

CREATE INDEX idx_memory_evidence_entity ON memory_evidence(entity_type, entity_id);

CREATE INDEX idx_memory_evidence_entity_message
                ON memory_evidence(entity_type, entity_id, message_id);

CREATE INDEX idx_memory_items_active_logical_key
                ON memory_items(relationship_id, slot_key, object_key, cardinality)
                WHERE status = 'active' AND slot_key IS NOT NULL;

CREATE INDEX idx_memory_items_object_status
                ON memory_items(relationship_id, object_key, status, updated_at);

CREATE INDEX idx_memory_items_relationship_status ON memory_items (relationship_id, status, updated_at);

CREATE INDEX idx_memory_items_slot_status
                ON memory_items(relationship_id, slot_key, status, updated_at);

CREATE INDEX idx_memory_items_subject_predicate ON memory_items (relationship_id, subject, predicate);

CREATE INDEX idx_memory_topics_key_status
                ON memory_topics(relationship_id, topic_key, status, updated_at);

CREATE INDEX idx_memory_topics_relationship_status ON memory_topics(relationship_id, status, updated_at);

CREATE INDEX idx_semantic_vectors_namespace_model
                ON semantic_vectors (namespace, model_id, dimension);

CREATE UNIQUE INDEX uq_memory_open_clarification
                ON memory_clarifications(
                    relationship_id, slot_key, COALESCE(object_key, '')
                )
                WHERE status IN ('pending', 'asked');

INSERT OR IGNORE INTO schema_migrations (version, applied_at) VALUES (22, '2026-01-01T00:00:00.000Z');
