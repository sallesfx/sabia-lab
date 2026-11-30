use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::AppError;
use crate::models::{utc_now_iso8601, CourseLastActivityRow, LessonProgressRow, Note};

const MIGRATION_001: &str = include_str!("../../migrations/001_init.sql");
const MIGRATIONS: &[(i64, &str)] = &[(1, MIGRATION_001)];

/// Thread-safe SQLite persistence handle using WAL mode and blocking pool offloading.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
}

impl Database {
    /// Opens (or creates) the SQLite database at `db_path`, applies WAL pragmas and migrations.
    pub fn open(db_path: &Path) -> Result<Self, AppError> {
        if let Some(parent) = db_path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(db_path)?;
        init_connection(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Opens an isolated in-memory SQLite database with migrations applied (used for tests).
    pub fn open_in_memory() -> Result<Self, AppError> {
        let mut conn = Connection::open_in_memory()?;
        init_connection(&mut conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    async fn run_blocking<F, T>(&self, f: F) -> Result<T, AppError>
    where
        F: FnOnce(&mut Connection) -> Result<T, AppError> + Send + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn
                .lock()
                .map_err(|_| AppError::Internal("Falha ao adquirir trava do banco SQLite.".into()))?;
            f(&mut guard)
        })
        .await
        .map_err(|e| AppError::Internal(format!("Falha na tarefa assíncrona do banco: {e}")))?
    }

    pub async fn get_all_progress(&self) -> Result<HashMap<String, LessonProgressRow>, AppError> {
        self.run_blocking(|conn| {
            let mut stmt = conn.prepare(
                "SELECT lesson_id, course_id, module_id, completed, position_seconds, duration_seconds, completed_at, updated_at
                 FROM lesson_progress",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(LessonProgressRow {
                    lesson_id: row.get(0)?,
                    course_id: row.get(1)?,
                    module_id: row.get(2)?,
                    completed: row.get::<_, i64>(3)? != 0,
                    position_seconds: row.get(4)?,
                    duration_seconds: row.get(5)?,
                    completed_at: row.get(6)?,
                    updated_at: row.get(7)?,
                })
            })?;

            let mut map = HashMap::new();
            for item in rows {
                let row = item?;
                map.insert(row.lesson_id.clone(), row);
            }
            Ok(map)
        })
        .await
    }

    pub async fn get_all_last_activity(
        &self,
    ) -> Result<HashMap<String, CourseLastActivityRow>, AppError> {
        self.run_blocking(|conn| {
            let mut stmt = conn.prepare(
                "SELECT course_id, last_lesson_id, last_module_id, updated_at
                 FROM course_last_activity",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok(CourseLastActivityRow {
                    course_id: row.get(0)?,
                    last_lesson_id: row.get(1)?,
                    last_module_id: row.get(2)?,
                    updated_at: row.get(3)?,
                })
            })?;

            let mut map = HashMap::new();
            for item in rows {
                let row = item?;
                map.insert(row.course_id.clone(), row);
            }
            Ok(map)
        })
        .await
    }

    pub async fn get_note_counts_by_lesson(&self) -> Result<HashMap<String, usize>, AppError> {
        self.run_blocking(|conn| {
            let mut stmt =
                conn.prepare("SELECT lesson_id, COUNT(*) FROM lesson_notes GROUP BY lesson_id")?;
            let rows = stmt.query_map([], |row| {
                let lesson_id: String = row.get(0)?;
                let count: i64 = row.get(1)?;
                Ok((lesson_id, count.max(0) as usize))
            })?;

            let mut map = HashMap::new();
            for item in rows {
                let (lesson_id, count) = item?;
                map.insert(lesson_id, count);
            }
            Ok(map)
        })
        .await
    }

    pub async fn get_lesson_progress(
        &self,
        lesson_id: String,
    ) -> Result<Option<LessonProgressRow>, AppError> {
        self.run_blocking(move |conn| {
            conn.query_row(
                "SELECT lesson_id, course_id, module_id, completed, position_seconds, duration_seconds, completed_at, updated_at
                 FROM lesson_progress WHERE lesson_id = ?1",
                params![lesson_id],
                |row| {
                    Ok(LessonProgressRow {
                        lesson_id: row.get(0)?,
                        course_id: row.get(1)?,
                        module_id: row.get(2)?,
                        completed: row.get::<_, i64>(3)? != 0,
                        position_seconds: row.get(4)?,
                        duration_seconds: row.get(5)?,
                        completed_at: row.get(6)?,
                        updated_at: row.get(7)?,
                    })
                },
            )
            .optional()
            .map_err(AppError::Database)
        })
        .await
    }

    pub async fn upsert_progress(
        &self,
        lesson_id: String,
        course_id: String,
        module_id: String,
        position_seconds: f64,
        duration_seconds: f64,
        completed: Option<bool>,
    ) -> Result<LessonProgressRow, AppError> {
        self.run_blocking(move |conn| {
            let now = utc_now_iso8601();
            let tx = conn.transaction()?;

            let existing: Option<(bool, f64, Option<String>)> = tx
                .query_row(
                    "SELECT completed, duration_seconds, completed_at FROM lesson_progress WHERE lesson_id = ?1",
                    params![lesson_id],
                    |row| {
                        Ok((
                            row.get::<_, i64>(0)? != 0,
                            row.get::<_, f64>(1)?,
                            row.get::<_, Option<String>>(2)?,
                        ))
                    },
                )
                .optional()?;

            let (existing_completed, existing_duration, existing_completed_at) =
                existing.unwrap_or((false, 0.0, None));

            let final_completed = completed.unwrap_or(existing_completed);
            let final_completed_at = if final_completed {
                if !existing_completed || existing_completed_at.is_none() {
                    Some(now.clone())
                } else {
                    existing_completed_at
                }
            } else {
                None
            };

            let final_duration = if duration_seconds > 0.0 && duration_seconds.is_finite() {
                duration_seconds
            } else {
                existing_duration
            };

            let final_position = if position_seconds.is_finite() {
                position_seconds.max(0.0)
            } else {
                0.0
            };

            tx.execute(
                "INSERT INTO lesson_progress (
                    lesson_id, course_id, module_id, completed, position_seconds, duration_seconds, completed_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(lesson_id) DO UPDATE SET
                    course_id = excluded.course_id,
                    module_id = excluded.module_id,
                    completed = excluded.completed,
                    position_seconds = excluded.position_seconds,
                    duration_seconds = excluded.duration_seconds,
                    completed_at = excluded.completed_at,
                    updated_at = excluded.updated_at",
                params![
                    lesson_id,
                    course_id,
                    module_id,
                    if final_completed { 1 } else { 0 },
                    final_position,
                    final_duration,
                    final_completed_at,
                    now
                ],
            )?;

            tx.execute(
                "INSERT INTO course_last_activity (
                    course_id, last_lesson_id, last_module_id, updated_at
                 ) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(course_id) DO UPDATE SET
                    last_lesson_id = excluded.last_lesson_id,
                    last_module_id = excluded.last_module_id,
                    updated_at = excluded.updated_at",
                params![course_id, lesson_id, module_id, now],
            )?;

            tx.commit()?;

            Ok(LessonProgressRow {
                lesson_id,
                course_id,
                module_id,
                completed: final_completed,
                position_seconds: final_position,
                duration_seconds: final_duration,
                completed_at: final_completed_at,
                updated_at: now,
            })
        })
        .await
    }

    pub async fn list_notes(&self, lesson_id: String) -> Result<Vec<Note>, AppError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, lesson_id, course_id, timestamp_seconds, content, created_at, updated_at
                 FROM lesson_notes
                 WHERE lesson_id = ?1
                 ORDER BY timestamp_seconds ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![lesson_id], map_note_row)?;
            let mut notes = Vec::new();
            for item in rows {
                notes.push(item?);
            }
            Ok(notes)
        })
        .await
    }

    pub async fn list_course_notes(&self, course_id: String) -> Result<Vec<Note>, AppError> {
        self.run_blocking(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, lesson_id, course_id, timestamp_seconds, content, created_at, updated_at
                 FROM lesson_notes
                 WHERE course_id = ?1
                 ORDER BY lesson_id ASC, timestamp_seconds ASC, id ASC",
            )?;
            let rows = stmt.query_map(params![course_id], map_note_row)?;
            let mut notes = Vec::new();
            for item in rows {
                notes.push(item?);
            }
            Ok(notes)
        })
        .await
    }

    pub async fn create_note(
        &self,
        lesson_id: String,
        course_id: String,
        timestamp_seconds: f64,
        content: String,
    ) -> Result<Note, AppError> {
        self.run_blocking(move |conn| {
            let now = utc_now_iso8601();
            let clean_ts = if timestamp_seconds.is_finite() {
                timestamp_seconds.max(0.0)
            } else {
                0.0
            };

            conn.execute(
                "INSERT INTO lesson_notes (lesson_id, course_id, timestamp_seconds, content, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![lesson_id, course_id, clean_ts, content, now, now],
            )?;
            let id = conn.last_insert_rowid();

            Ok(Note {
                id,
                lesson_id,
                course_id,
                timestamp_seconds: clean_ts,
                content,
                created_at: now.clone(),
                updated_at: now,
            })
        })
        .await
    }

    pub async fn update_note(
        &self,
        id: i64,
        content: String,
        timestamp_seconds: Option<f64>,
    ) -> Result<Note, AppError> {
        self.run_blocking(move |conn| {
            let now = utc_now_iso8601();
            let changed = match timestamp_seconds {
                Some(ts) => {
                    let clean_ts = if ts.is_finite() { ts.max(0.0) } else { 0.0 };
                    conn.execute(
                        "UPDATE lesson_notes SET content = ?1, timestamp_seconds = ?2, updated_at = ?3 WHERE id = ?4",
                        params![content, clean_ts, now, id],
                    )?
                }
                None => conn.execute(
                    "UPDATE lesson_notes SET content = ?1, updated_at = ?2 WHERE id = ?3",
                    params![content, now, id],
                )?,
            };

            if changed == 0 {
                return Err(AppError::NotFound("Anotação não encontrada.".to_string()));
            }

            conn.query_row(
                "SELECT id, lesson_id, course_id, timestamp_seconds, content, created_at, updated_at
                 FROM lesson_notes WHERE id = ?1",
                params![id],
                map_note_row,
            )
            .map_err(AppError::Database)
        })
        .await
    }

    pub async fn delete_note(&self, id: i64) -> Result<(), AppError> {
        self.run_blocking(move |conn| {
            let changed = conn.execute("DELETE FROM lesson_notes WHERE id = ?1", params![id])?;
            if changed == 0 {
                return Err(AppError::NotFound("Anotação não encontrada.".to_string()));
            }
            Ok(())
        })
        .await
    }
}

fn init_connection(conn: &mut Connection) -> Result<(), AppError> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA foreign_keys = ON;
         PRAGMA busy_timeout = 5000;",
    )?;
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            applied_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
        );",
    )?;
    apply_migrations(conn, MIGRATIONS)?;
    Ok(())
}

fn apply_migrations(conn: &mut Connection, migrations: &[(i64, &str)]) -> Result<(), AppError> {
    let applied: HashSet<i64> = {
        let mut stmt = conn.prepare("SELECT version FROM schema_migrations")?;
        let rows = stmt.query_map([], |row| row.get::<_, i64>(0))?;
        let mut set = HashSet::new();
        for item in rows {
            set.insert(item?);
        }
        set
    };

    for &(version, sql) in migrations {
        if applied.contains(&version) {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.execute(
            "INSERT INTO schema_migrations (version) VALUES (?1)",
            params![version],
        )?;
        tx.commit()?;
    }

    Ok(())
}

fn map_note_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    Ok(Note {
        id: row.get(0)?,
        lesson_id: row.get(1)?,
        course_id: row.get(2)?,
        timestamp_seconds: row.get(3)?,
        content: row.get(4)?,
        created_at: row.get(5)?,
        updated_at: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[tokio::test]
    async fn opens_disk_db_with_wal_and_applies_migration() {
        let tmp = TempDir::new().unwrap();
        let db_path = tmp.path().join("nested/sabia-lab.db");
        let db = Database::open(&db_path).unwrap();

        let mode: String = {
            let guard = db.conn.lock().unwrap();
            guard
                .query_row("PRAGMA journal_mode;", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(mode.to_ascii_lowercase(), "wal");

        let migration_ver: i64 = {
            let guard = db.conn.lock().unwrap();
            guard
                .query_row(
                    "SELECT version FROM schema_migrations WHERE version = 1",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
        };
        assert_eq!(migration_ver, 1);
    }

    #[tokio::test]
    async fn upserts_progress_and_preserves_completion_and_duration() {
        let db = Database::open_in_memory().unwrap();

        let p1 = db
            .upsert_progress(
                "l1".into(),
                "c1".into(),
                "m1".into(),
                120.5,
                600.0,
                Some(true),
            )
            .await
            .unwrap();
        assert!(p1.completed);
        assert!(p1.completed_at.is_some());
        assert_eq!(p1.duration_seconds, 600.0);

        // Subsequent progress ping without explicit `completed` or `duration` preserves both.
        let p2 = db
            .upsert_progress("l1".into(), "c1".into(), "m1".into(), 45.0, 0.0, None)
            .await
            .unwrap();
        assert!(p2.completed);
        assert_eq!(p2.completed_at, p1.completed_at);
        assert_eq!(p2.duration_seconds, 600.0);
        assert_eq!(p2.position_seconds, 45.0);

        let activity = db.get_all_last_activity().await.unwrap();
        assert_eq!(activity.get("c1").unwrap().last_lesson_id, "l1");
    }

    #[tokio::test]
    async fn performs_full_notes_crud_sorted_by_timestamp() {
        let db = Database::open_in_memory().unwrap();

        let n1 = db
            .create_note("l1".into(), "c1".into(), 120.0, "Nota tardia".into())
            .await
            .unwrap();
        let n2 = db
            .create_note("l1".into(), "c1".into(), 15.5, "Nota inicial".into())
            .await
            .unwrap();

        let list = db.list_notes("l1".into()).await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, n2.id);
        assert_eq!(list[1].id, n1.id);

        let counts = db.get_note_counts_by_lesson().await.unwrap();
        assert_eq!(counts.get("l1"), Some(&2));

        let updated = db
            .update_note(n2.id, "Nota inicial editada".into(), Some(20.0))
            .await
            .unwrap();
        assert_eq!(updated.content, "Nota inicial editada");
        assert_eq!(updated.timestamp_seconds, 20.0);

        db.delete_note(n1.id).await.unwrap();
        let list_after = db.list_notes("l1".into()).await.unwrap();
        assert_eq!(list_after.len(), 1);

        let missing = db.delete_note(9999).await;
        assert!(matches!(missing, Err(AppError::NotFound(_))));
    }

    #[test]
    fn skips_already_applied_migrations_and_applies_new_versions() {
        let mut conn = Connection::open_in_memory().unwrap();
        init_connection(&mut conn).unwrap();

        // Version 1 is already recorded, so invalid SQL for v1 must be skipped, while v2 applies.
        let custom = [
            (1_i64, "THIS SQL SHOULD BE SKIPPED;"),
            (2_i64, "CREATE TABLE test_v2 (id INTEGER PRIMARY KEY);"),
        ];
        apply_migrations(&mut conn, &custom).unwrap();

        let count_v2: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM schema_migrations WHERE version = 2",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count_v2, 1);

        let table_exists: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='test_v2'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(table_exists, 1);
    }
}
