use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// Formats the current UTC wall-clock time as ISO-8601 (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
pub fn utc_now_iso8601() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let total_secs = duration.as_secs();
    let millis = duration.subsec_millis();

    let days = (total_secs / 86_400) as i64;
    let secs_of_day = total_secs % 86_400;
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;

    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z"
    )
}

/// Howard Hinnant's civil-from-days algorithm (`days` since 1970-01-01).
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryStats {
    pub total_courses: usize,
    pub in_progress_courses: usize,
    pub completed_courses: usize,
    pub not_started_courses: usize,
    pub total_lessons: usize,
    pub completed_lessons: usize,
    pub total_size_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ContinueWatching {
    pub course_id: String,
    pub course_title: String,
    pub module_id: String,
    pub module_title: String,
    pub lesson_id: String,
    pub lesson_title: String,
    pub lesson_index: usize,
    pub total_lessons_in_course: usize,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub course_progress_percent: u8,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CourseSummary {
    pub id: String,
    pub title: String,
    pub relative_path: String,
    pub module_count: usize,
    pub lesson_count: usize,
    pub completed_lessons: usize,
    pub progress_percent: u8,
    pub status: String, // "not_started" | "in_progress" | "completed"
    pub total_size_bytes: u64,
    pub last_lesson_id: Option<String>,
    pub last_lesson_title: Option<String>,
    pub last_module_title: Option<String>,
    pub last_activity_at: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LibraryResponse {
    pub courses_dir: String,
    pub courses_dir_exists: bool,
    pub scanned_at: String,
    pub transcode_enabled: bool,
    pub stats: LibraryStats,
    pub continue_watching: Option<ContinueWatching>,
    pub courses: Vec<CourseSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubtitleTrackView {
    pub id: String,
    pub label: String,
    pub lang: String,
    pub format: String,
    pub url: String,
    pub default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct MaterialView {
    pub id: String,
    pub title: String,
    pub filename: String,
    pub scope: String, // "lesson" | "module" | "course"
    pub size_bytes: u64,
    pub view_url: String,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LessonView {
    pub id: String,
    pub course_id: String,
    pub module_id: String,
    pub title: String,
    pub filename: String,
    pub relative_path: String,
    pub order: usize,
    pub size_bytes: u64,
    pub stream_url: String,
    pub completed: bool,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub completed_at: Option<String>,
    pub updated_at: Option<String>,
    pub notes_count: usize,
    pub subtitles: Vec<SubtitleTrackView>,
    pub materials: Vec<MaterialView>,
    pub prev_lesson_id: Option<String>,
    pub next_lesson_id: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleView {
    pub id: String,
    pub title: String,
    pub order: usize,
    pub lesson_count: usize,
    pub completed_lessons: usize,
    pub progress_percent: u8,
    pub lessons: Vec<LessonView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CourseDetail {
    pub id: String,
    pub title: String,
    pub relative_path: String,
    pub module_count: usize,
    pub lesson_count: usize,
    pub completed_lessons: usize,
    pub progress_percent: u8,
    pub status: String,
    pub total_size_bytes: u64,
    pub active_lesson_id: Option<String>,
    pub last_activity_at: Option<String>,
    pub transcode_enabled: bool,
    pub modules: Vec<ModuleView>,
    pub course_materials: Vec<MaterialView>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaInfo {
    pub duration_seconds: f64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LessonProgressRow {
    pub lesson_id: String,
    pub course_id: String,
    pub module_id: String,
    pub completed: bool,
    pub position_seconds: f64,
    pub duration_seconds: f64,
    pub completed_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CourseLastActivityRow {
    pub course_id: String,
    pub last_lesson_id: String,
    pub last_module_id: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct CourseProgressSummary {
    pub course_id: String,
    pub completed_lessons: usize,
    pub lesson_count: usize,
    pub progress_percent: u8,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProgressUpdateResponse {
    pub progress: LessonProgressRow,
    pub course_summary: CourseProgressSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct CompleteLessonResponse {
    pub progress: LessonProgressRow,
    pub next_lesson_id: Option<String>,
    pub course_summary: CourseProgressSummary,
}

#[derive(Debug, Clone, Serialize)]
pub struct Note {
    pub id: i64,
    pub lesson_id: String,
    pub course_id: String,
    pub timestamp_seconds: f64,
    pub content: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateProgressRequest {
    pub lesson_id: String,
    #[serde(default)]
    pub position_seconds: f64,
    #[serde(default)]
    pub duration_seconds: f64,
    pub completed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct CompleteLessonRequest {
    pub lesson_id: String,
    #[serde(default = "default_true")]
    pub completed: bool,
    pub position_seconds: Option<f64>,
    pub duration_seconds: Option<f64>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
pub struct CreateNoteRequest {
    #[serde(default)]
    pub timestamp_seconds: f64,
    pub content: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateNoteRequest {
    pub content: String,
    pub timestamp_seconds: Option<f64>,
}

#[derive(Debug, Serialize)]
pub struct DeleteNoteResponse {
    pub deleted: bool,
    pub id: i64,
}

#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub version: &'static str,
    pub courses_dir: String,
    pub courses_dir_exists: bool,
    pub transcode_enabled: bool,
    pub courses_count: usize,
    pub lessons_count: usize,
    pub scanned_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_is_well_formed() {
        let ts = utc_now_iso8601();
        assert_eq!(ts.len(), 24);
        assert!(ts.ends_with('Z'));
        assert_eq!(&ts[4..5], "-");
        assert_eq!(&ts[7..8], "-");
        assert_eq!(&ts[10..11], "T");
    }

    #[test]
    fn epoch_day_zero_maps_to_1970_01_01() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
    }
}
