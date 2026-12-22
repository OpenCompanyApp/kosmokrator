CREATE TABLE schema_version (version INTEGER NOT NULL, UNIQUE(version));
INSERT INTO schema_version VALUES (14);
CREATE TABLE settings (
                scope       TEXT NOT NULL,
                key         TEXT NOT NULL,
                value       TEXT NOT NULL,
                updated_at  TEXT,
                PRIMARY KEY (scope, key)
            );
INSERT INTO settings VALUES ('global', 'agent.default_provider', 'openai', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'agent.default_model', 'gpt-5', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.z.api_key', 'key-of-z', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.openai.api_key', '', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('ea0135bca5e3bd815f5b7b8f8c83d86f584697bc29e0cc3b30937153abef2844', 'provider.x.api_key', 'of a project', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'mcp.github.env.TOKEN', 'enc:v1:+kJgTTGuT/xNKvRryUG+TYxeg7MGWMRcGjpezA1xcYSynn9CknLqsEf0qHv3lTzm1/8=', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.access_token', 'access', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.refresh_token', 'refresh', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.expires_at', '2026-03-04T05:06:07+00:00', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.account_id', 'account', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.email', 'someone@example.com', '2026-12-22T21:55:07+00:00');
INSERT INTO settings VALUES ('global', 'provider.codex.updated_at', '2026-12-22T21:55:07+00:00', '2026-12-22T21:55:07+00:00');
CREATE TABLE sessions (
                id          TEXT PRIMARY KEY,
                project     TEXT,
                title       TEXT,
                model       TEXT,
                created_at  TEXT,
                updated_at  TEXT
            );
INSERT INTO sessions VALUES ('21f1255f-3809-4404-a3ea-b3e70b9145ae', '/project', 'Parser', 'GLM-5.1', '1797976507.543148', '1797976507.544217');
INSERT INTO sessions VALUES ('3f72aa51-939b-42c9-a85a-3475a3deaa37', '/project', NULL, 'anthropic/claude-sonnet-4', '1797976507.544256', '1797976507.544256');
INSERT INTO sessions VALUES ('f2be5b3f-3d5b-443a-94cc-b65c5afa9017', '/project', NULL, 'never-used', '1797976507.545172', '1797976507.545172');
CREATE TABLE messages (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                session_id  TEXT NOT NULL REFERENCES sessions(id),
                role        TEXT NOT NULL,
                content     TEXT,
                tool_calls  TEXT,
                tool_results TEXT,
                tokens_in   INTEGER DEFAULT 0,
                tokens_out  INTEGER DEFAULT 0,
                compacted   INTEGER DEFAULT 0,
                created_at  TEXT
            );
INSERT INTO messages VALUES (1, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'user', 'Fix the parser
please', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (2, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'assistant', 'Let me look.', '[{"id":"call_1","name":"file_read","arguments":{"path":"src\/parser.php"}},{"id":"call_2","name":"task_list","arguments":[]}]', NULL, 100, 20, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (3, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'tool_result', NULL, NULL, '[{"toolCallId":"call_1","toolName":"file_read","args":{"path":"src\/parser.php"},"result":"<?php \/\/ Gr\u00f6\u00dfe\n"},{"toolCallId":"call_2","toolName":"task_list","args":[],"result":{"open":2}}]', 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (4, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'assistant', 'The parser is fixed.', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (5, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'user', 'And the tests?', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (6, '21f1255f-3809-4404-a3ea-b3e70b9145ae', 'assistant', '', '[{"id":"call_3","name":"bash","arguments":{"command":"make test"}}]', NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (9, '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'user', 'two', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (10, '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'assistant', 'Did two.', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (11, '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'system', 'The user asked for one.', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
INSERT INTO messages VALUES (12, '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'user', 'three', NULL, NULL, 0, 0, 0, '2026-12-22T21:55:07+00:00');
CREATE TABLE memories (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                project     TEXT,
                session_id  TEXT REFERENCES sessions(id) ON DELETE CASCADE,
                type        TEXT NOT NULL,
                memory_class TEXT NOT NULL DEFAULT 'durable',
                title       TEXT NOT NULL,
                content     TEXT NOT NULL,
                pinned      INTEGER NOT NULL DEFAULT 0,
                expires_at  TEXT,
                last_surfaced_at TEXT,
                created_at  TEXT,
                updated_at  TEXT
            );
INSERT INTO memories VALUES (1, '/project', NULL, 'project', 'durable', 'Build', 'Old way', 0, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-01-02T03:04:05+01:00');
INSERT INTO memories VALUES (2, '/project', '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'project', 'durable', 'Build', 'Use make', 0, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (3, '/project', NULL, 'decision', 'priority', 'No ORM', 'Plain SQL', 0, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (4, '/project', NULL, 'user', 'durable', 'Tea', 'Likes tea', 1, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (5, NULL, NULL, 'project', 'durable', 'Everywhere', 'Applies to all projects', 0, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (6, '/project', NULL, 'project', 'working', 'Later', 'Still true', 0, '2099-01-01T00:00:00+00:00', NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (7, '/project', NULL, 'project', 'working', 'Gone', 'Not true any more', 0, '2020-01-01T00:00:00+00:00', NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
INSERT INTO memories VALUES (8, '/project', '3f72aa51-939b-42c9-a85a-3475a3deaa37', 'compaction', 'working', 'Summary', 'The user asked for one.', 0, NULL, NULL, '2026-01-02T03:04:05+01:00', '2026-12-22T21:55:07+00:00');
