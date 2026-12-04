use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use tokio::sync::RwLock;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::config::Config;
use crate::db::Database;
use crate::error::AppError;
use crate::models::{
    CompleteLessonRequest, CompleteLessonResponse, ContinueWatching, CourseDetail,
    CourseLastActivityRow, CourseProgressSummary, CourseSummary, CreateNoteRequest,
    DeleteNoteResponse, HealthResponse, LessonProgressRow, LessonView, LibraryResponse,
    LibraryStats, MaterialView, MediaInfo, ModuleView, Note, ProgressUpdateResponse,
    SubtitleTrackView, UpdateNoteRequest, UpdateProgressRequest,
};
use crate::scanner::{self, LibraryIndex, ScannedCourse, ScannedLesson};
use crate::stream;
use crate::transcode::{Quality, TranscodeService};

#[derive(Clone)]
pub struct AppState {
    pub config: Config,
    pub db: Database,
    pub library: Arc<RwLock<LibraryIndex>>,
    pub transcode: TranscodeService,
}

#[derive(Debug, Deserialize)]
pub struct MaterialQuery {
    pub download: Option<u8>,
}

#[derive(Debug, Deserialize)]
pub struct StreamQuery {
    pub quality: Option<String>,
    pub start: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct SubtitleQuery {
    pub offset: Option<f64>,
}

#[derive(Debug, Deserialize)]
pub struct HlsQuery {
    pub start: Option<f64>,
}

/// Builds the full Axum application router with `/api/*` endpoints and SPA static fallback.
pub fn build_router(state: AppState) -> Router {
    let api_routes = Router::new()
        .route("/health", get(health))
        .route("/library", get(get_library))
        .route("/courses/:course_id", get(get_course_detail))
        .route("/courses/:course_id/notes", get(get_course_notes))
        .route("/rescan", post(rescan_library))
        .route("/progress", put(update_progress))
        .route("/progress/complete", post(complete_lesson))
        .route(
            "/lessons/:lesson_id/notes",
            get(list_lesson_notes).post(create_lesson_note),
        )
        .route("/notes/:id", put(update_note).delete(delete_note))
        .route("/lessons/:lesson_id/media", get(probe_lesson_media))
        .route("/stream/:lesson_id", get(stream_lesson))
        .route(
            "/hls/:lesson_id/:quality/index.m3u8",
            get(serve_hls_playlist),
        )
        .route(
            "/hls/:lesson_id/:quality/:start_bucket/:segment",
            get(serve_hls_segment),
        )
        .route("/subtitles/:subtitle_id", get(serve_subtitle))
        .route("/materials/:material_id", get(serve_material))
        .fallback(api_not_found);

    let index_html = state.config.web_dir.join("index.html");
    let static_service = ServeDir::new(&state.config.web_dir).fallback(ServeFile::new(index_html));

    Router::new()
        .nest("/api", api_routes)
        .fallback_service(static_service)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn api_not_found() -> AppError {
    AppError::NotFound("Rota da API não encontrada.".to_string())
}

async fn health(State(state): State<AppState>) -> Json<HealthResponse> {
    let index = state.library.read().await;
    Json(HealthResponse {
        status: "ok",
        version: env!("CARGO_PKG_VERSION"),
        courses_dir: index.courses_dir.to_string_lossy().to_string(),
        courses_dir_exists: index.courses_dir_exists,
        transcode_enabled: state.transcode.is_enabled(),
        courses_count: index.courses.len(),
        lessons_count: index.lessons_by_id.len(),
        scanned_at: index.scanned_at.clone(),
    })
}

async fn get_library(State(state): State<AppState>) -> Result<Json<LibraryResponse>, AppError> {
    let (progress_map, last_activity_map) = tokio::try_join!(
        state.db.get_all_progress(),
        state.db.get_all_last_activity()
    )?;
    let index = state.library.read().await;
    Ok(Json(build_library_response(
        &index,
        &progress_map,
        &last_activity_map,
        state.transcode.is_enabled(),
    )))
}

async fn rescan_library(State(state): State<AppState>) -> Result<Json<LibraryResponse>, AppError> {
    let courses_dir = state.config.courses_dir.clone();
    let new_index = tokio::task::spawn_blocking(move || scanner::scan_courses(&courses_dir))
        .await
        .map_err(|e| AppError::Internal(format!("Falha ao executar rescan: {e}")))??;

    {
        let mut guard = state.library.write().await;
        *guard = new_index;
    }

    let (progress_map, last_activity_map) = tokio::try_join!(
        state.db.get_all_progress(),
        state.db.get_all_last_activity()
    )?;
    let index = state.library.read().await;
    Ok(Json(build_library_response(
        &index,
        &progress_map,
        &last_activity_map,
        state.transcode.is_enabled(),
    )))
}

async fn get_course_detail(
    State(state): State<AppState>,
    Path(course_id): Path<String>,
) -> Result<Json<CourseDetail>, AppError> {
    let (progress_map, last_activity_map, note_counts_map) = tokio::try_join!(
        state.db.get_all_progress(),
        state.db.get_all_last_activity(),
        state.db.get_note_counts_by_lesson()
    )?;

    let index = state.library.read().await;
    let course = index
        .course_by_id(&course_id)
        .ok_or_else(|| AppError::NotFound("Curso não encontrado.".to_string()))?;

    Ok(Json(build_course_detail(
        course,
        &progress_map,
        last_activity_map.get(&course.id),
        &note_counts_map,
        state.transcode.is_enabled(),
    )))
}

async fn update_progress(
    State(state): State<AppState>,
    Json(payload): Json<UpdateProgressRequest>,
) -> Result<Json<ProgressUpdateResponse>, AppError> {
    if !payload.position_seconds.is_finite() || payload.position_seconds < 0.0 {
        return Err(AppError::BadRequest(
            "position_seconds deve ser um número não negativo.".to_string(),
        ));
    }
    if !payload.duration_seconds.is_finite() || payload.duration_seconds < 0.0 {
        return Err(AppError::BadRequest(
            "duration_seconds deve ser um número não negativo.".to_string(),
        ));
    }

    let (course_id, module_id) = {
        let index = state.library.read().await;
        let lesson = index
            .lessons_by_id
            .get(&payload.lesson_id)
            .ok_or_else(|| AppError::NotFound("Aula não encontrada.".to_string()))?;
        (lesson.course_id.clone(), lesson.module_id.clone())
    };

    let progress = state
        .db
        .upsert_progress(
            payload.lesson_id,
            course_id.clone(),
            module_id,
            payload.position_seconds,
            payload.duration_seconds,
            payload.completed,
        )
        .await?;

    let progress_map = state.db.get_all_progress().await?;
    let index = state.library.read().await;
    let course_summary = compute_course_progress_summary(&index, &course_id, &progress_map)?;

    Ok(Json(ProgressUpdateResponse {
        progress,
        course_summary,
    }))
}

async fn complete_lesson(
    State(state): State<AppState>,
    Json(payload): Json<CompleteLessonRequest>,
) -> Result<Json<CompleteLessonResponse>, AppError> {
    let (course_id, module_id, next_lesson_id) = {
        let index = state.library.read().await;
        let lesson = index
            .lessons_by_id
            .get(&payload.lesson_id)
            .ok_or_else(|| AppError::NotFound("Aula não encontrada.".to_string()))?;
        (
            lesson.course_id.clone(),
            lesson.module_id.clone(),
            lesson.next_lesson_id.clone(),
        )
    };

    let existing = state
        .db
        .get_lesson_progress(payload.lesson_id.clone())
        .await?;

    let position_seconds = payload
        .position_seconds
        .unwrap_or_else(|| existing.as_ref().map(|p| p.position_seconds).unwrap_or(0.0));
    let duration_seconds = payload
        .duration_seconds
        .unwrap_or_else(|| existing.as_ref().map(|p| p.duration_seconds).unwrap_or(0.0));

    let progress = state
        .db
        .upsert_progress(
            payload.lesson_id,
            course_id.clone(),
            module_id,
            position_seconds,
            duration_seconds,
            Some(payload.completed),
        )
        .await?;

    let progress_map = state.db.get_all_progress().await?;
    let index = state.library.read().await;
    let course_summary = compute_course_progress_summary(&index, &course_id, &progress_map)?;

    Ok(Json(CompleteLessonResponse {
        progress,
        next_lesson_id,
        course_summary,
    }))
}

async fn list_lesson_notes(
    State(state): State<AppState>,
    Path(lesson_id): Path<String>,
) -> Result<Json<Vec<Note>>, AppError> {
    {
        let index = state.library.read().await;
        if !index.lessons_by_id.contains_key(&lesson_id) {
            return Err(AppError::NotFound("Aula não encontrada.".to_string()));
        }
    }
    let notes = state.db.list_notes(lesson_id).await?;
    Ok(Json(notes))
}

async fn get_course_notes(
    State(state): State<AppState>,
    Path(course_id): Path<String>,
) -> Result<Json<Vec<Note>>, AppError> {
    {
        let index = state.library.read().await;
        if !index.courses_by_id.contains_key(&course_id) {
            return Err(AppError::NotFound("Curso não encontrado.".to_string()));
        }
    }
    let notes = state.db.list_course_notes(course_id).await?;
    Ok(Json(notes))
}

async fn create_lesson_note(
    State(state): State<AppState>,
    Path(lesson_id): Path<String>,
    Json(payload): Json<CreateNoteRequest>,
) -> Result<(StatusCode, Json<Note>), AppError> {
    let trimmed = payload.content.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "O conteúdo da anotação não pode ficar vazio.".to_string(),
        ));
    }
    if !payload.timestamp_seconds.is_finite() || payload.timestamp_seconds < 0.0 {
        return Err(AppError::BadRequest(
            "timestamp_seconds inválido.".to_string(),
        ));
    }

    let course_id = {
        let index = state.library.read().await;
        index
            .lessons_by_id
            .get(&lesson_id)
            .map(|l| l.course_id.clone())
            .ok_or_else(|| AppError::NotFound("Aula não encontrada.".to_string()))?
    };

    let note = state
        .db
        .create_note(lesson_id, course_id, payload.timestamp_seconds, trimmed)
        .await?;
    Ok((StatusCode::CREATED, Json(note)))
}

async fn update_note(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(payload): Json<UpdateNoteRequest>,
) -> Result<Json<Note>, AppError> {
    let trimmed = payload.content.trim().to_string();
    if trimmed.is_empty() {
        return Err(AppError::BadRequest(
            "O conteúdo da anotação não pode ficar vazio.".to_string(),
        ));
    }
    if let Some(ts) = payload.timestamp_seconds {
        if !ts.is_finite() || ts < 0.0 {
            return Err(AppError::BadRequest(
                "timestamp_seconds inválido.".to_string(),
            ));
        }
    }

    let note = state
        .db
        .update_note(id, trimmed, payload.timestamp_seconds)
        .await?;
    Ok(Json(note))
}

async fn delete_note(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<DeleteNoteResponse>, AppError> {
    state.db.delete_note(id).await?;
    Ok(Json(DeleteNoteResponse { deleted: true, id }))
}

async fn get_lesson_source_path(state: &AppState, lesson_id: &str) -> Result<std::path::PathBuf, AppError> {
    let file_path = {
        let index = state.library.read().await;
        index
            .lessons_by_id
            .get(lesson_id)
            .map(|l| l.file_path.clone())
            .ok_or_else(|| AppError::NotFound("Aula não encontrada.".to_string()))?
    };
    stream::validate_path_within_root(&state.config.courses_dir, &file_path)
}

async fn probe_lesson_media(
    State(state): State<AppState>,
    Path(lesson_id): Path<String>,
) -> Result<Json<MediaInfo>, AppError> {
    let canonical = get_lesson_source_path(&state, &lesson_id).await?;
    let info = state.transcode.probe_media(&lesson_id, &canonical).await?;
    Ok(Json(info))
}

async fn stream_lesson(
    State(state): State<AppState>,
    Path(lesson_id): Path<String>,
    Query(query): Query<StreamQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let quality = Quality::parse(query.quality.as_deref().unwrap_or("original"))
        .ok_or_else(|| AppError::BadRequest("Qualidade de reprodução inválida.".to_string()))?;

    let canonical = get_lesson_source_path(&state, &lesson_id).await?;
    let range = headers.get(header::RANGE).and_then(|h| h.to_str().ok());

    match quality {
        Quality::Original => {
            stream::stream_file_with_range(&state.config.courses_dir, &canonical, range, None).await
        }
        Quality::Audio => {
            state
                .transcode
                .stream_audio_cached(&lesson_id, &canonical, range)
                .await
        }
        Quality::P720 | Quality::P480 | Quality::P360 => {
            let start = query.start.unwrap_or(0.0);
            if !start.is_finite() || start < 0.0 {
                return Err(AppError::BadRequest(
                    "Parâmetro start deve ser não negativo.".to_string(),
                ));
            }
            state
                .transcode
                .stream_fmp4(&lesson_id, &canonical, quality, start)
                .await
        }
    }
}

async fn serve_hls_playlist(
    State(state): State<AppState>,
    Path((lesson_id, quality_raw)): Path<(String, String)>,
    Query(query): Query<HlsQuery>,
) -> Result<Response, AppError> {
    let quality = Quality::parse(&quality_raw)
        .filter(|q| matches!(q, Quality::P720 | Quality::P480 | Quality::P360))
        .ok_or_else(|| AppError::BadRequest("Qualidade HLS inválida.".to_string()))?;

    let start = query.start.unwrap_or(0.0);
    if !start.is_finite() || start < 0.0 {
        return Err(AppError::BadRequest(
            "Parâmetro start deve ser não negativo.".to_string(),
        ));
    }

    let canonical = get_lesson_source_path(&state, &lesson_id).await?;
    state
        .transcode
        .serve_hls_playlist(&lesson_id, &canonical, quality, start)
        .await
}

async fn serve_hls_segment(
    State(state): State<AppState>,
    Path((lesson_id, quality_raw, start_bucket, segment)): Path<(String, String, u64, String)>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let quality = Quality::parse(&quality_raw)
        .filter(|q| matches!(q, Quality::P720 | Quality::P480 | Quality::P360))
        .ok_or_else(|| AppError::BadRequest("Qualidade HLS inválida.".to_string()))?;

    let canonical = get_lesson_source_path(&state, &lesson_id).await?;
    let range = headers.get(header::RANGE).and_then(|h| h.to_str().ok());
    state
        .transcode
        .serve_hls_segment(&lesson_id, &canonical, quality, start_bucket, &segment, range)
        .await
}

async fn serve_subtitle(
    State(state): State<AppState>,
    Path(subtitle_id): Path<String>,
    Query(query): Query<SubtitleQuery>,
) -> Result<Response, AppError> {
    let file_path = {
        let index = state.library.read().await;
        index
            .subtitles_by_id
            .get(&subtitle_id)
            .map(|s| s.file_path.clone())
            .ok_or_else(|| AppError::NotFound("Legenda não encontrada.".to_string()))?
    };

    let offset = query.offset.unwrap_or(0.0);
    if !offset.is_finite() || offset < 0.0 {
        return Err(AppError::BadRequest(
            "Parâmetro offset deve ser não negativo.".to_string(),
        ));
    }

    let root = state.config.courses_dir.clone();
    let vtt = tokio::task::spawn_blocking(move || -> Result<String, AppError> {
        let canonical = stream::validate_path_within_root(&root, &file_path)?;
        let raw_vtt = scanner::subtitles::load_subtitle_as_vtt(&canonical)?;
        if offset > 0.0 {
            Ok(scanner::subtitles::shift_vtt_timestamps(&raw_vtt, offset))
        } else {
            Ok(raw_vtt)
        }
    })
    .await
    .map_err(|e| AppError::Internal(format!("Falha ao processar legenda: {e}")))??;

    Ok((
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "text/vtt; charset=utf-8"),
            (header::CACHE_CONTROL, "no-cache"),
        ],
        vtt,
    )
        .into_response())
}

async fn serve_material(
    State(state): State<AppState>,
    Path(material_id): Path<String>,
    Query(query): Query<MaterialQuery>,
    headers: HeaderMap,
) -> Result<Response, AppError> {
    let (file_path, filename) = {
        let index = state.library.read().await;
        index
            .materials_by_id
            .get(&material_id)
            .map(|m| (m.file_path.clone(), m.filename.clone()))
            .ok_or_else(|| AppError::NotFound("Material não encontrado.".to_string()))?
    };

    let safe_name = sanitize_disposition_filename(&filename);
    let disposition_type = if query.download == Some(1) {
        "attachment"
    } else {
        "inline"
    };
    let disposition = format!("{disposition_type}; filename=\"{safe_name}\"");

    let range = headers.get(header::RANGE).and_then(|h| h.to_str().ok());
    stream::stream_file_with_range(
        &state.config.courses_dir,
        &file_path,
        range,
        Some(disposition),
    )
    .await
}

fn sanitize_disposition_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' | '/' | ';' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if clean.trim().is_empty() {
        "material.pdf".to_string()
    } else {
        clean
    }
}

fn build_library_response(
    index: &LibraryIndex,
    progress_map: &HashMap<String, LessonProgressRow>,
    last_activity_map: &HashMap<String, CourseLastActivityRow>,
    transcode_enabled: bool,
) -> LibraryResponse {
    let mut courses = Vec::with_capacity(index.courses.len());
    let mut total_lessons = 0usize;
    let mut total_completed_lessons = 0usize;
    let mut in_progress_courses = 0usize;
    let mut completed_courses = 0usize;
    let mut not_started_courses = 0usize;

    for course in &index.courses {
        let summary = build_course_summary(course, progress_map, last_activity_map.get(&course.id));
        total_lessons += summary.lesson_count;
        total_completed_lessons += summary.completed_lessons;
        match summary.status.as_str() {
            "completed" => completed_courses += 1,
            "in_progress" => in_progress_courses += 1,
            _ => not_started_courses += 1,
        }
        courses.push(summary);
    }

    let continue_watching = build_continue_watching(index, progress_map, last_activity_map, &courses);

    LibraryResponse {
        courses_dir: index.courses_dir.to_string_lossy().to_string(),
        courses_dir_exists: index.courses_dir_exists,
        scanned_at: index.scanned_at.clone(),
        transcode_enabled,
        stats: LibraryStats {
            total_courses: courses.len(),
            in_progress_courses,
            completed_courses,
            not_started_courses,
            total_lessons,
            completed_lessons: total_completed_lessons,
            total_size_bytes: index.total_size_bytes,
        },
        continue_watching,
        courses,
    }
}

fn build_course_summary(
    course: &ScannedCourse,
    progress_map: &HashMap<String, LessonProgressRow>,
    last_activity: Option<&CourseLastActivityRow>,
) -> CourseSummary {
    let mut completed_lessons = 0usize;
    let mut has_any_position = false;

    for module in &course.modules {
        for lesson in &module.lessons {
            if let Some(p) = progress_map.get(&lesson.id) {
                if p.completed {
                    completed_lessons += 1;
                }
                if p.position_seconds > 0.0 {
                    has_any_position = true;
                }
            }
        }
    }

    let progress_percent = calc_percent(completed_lessons, course.lesson_count);

    let (last_lesson_id, last_lesson_title, last_module_title, last_activity_at) =
        if let Some(act) = last_activity {
            if let Some((lesson, module_title)) = find_lesson_in_course(course, &act.last_lesson_id)
            {
                (
                    Some(lesson.id.clone()),
                    Some(lesson.title.clone()),
                    Some(module_title.to_string()),
                    Some(act.updated_at.clone()),
                )
            } else {
                (None, None, None, Some(act.updated_at.clone()))
            }
        } else {
            (None, None, None, None)
        };

    let status = if course.lesson_count > 0 && completed_lessons == course.lesson_count {
        "completed"
    } else if completed_lessons > 0 || has_any_position || last_lesson_id.is_some() {
        "in_progress"
    } else {
        "not_started"
    };

    CourseSummary {
        id: course.id.clone(),
        title: course.title.clone(),
        relative_path: course.relative_path.clone(),
        module_count: course.modules.len(),
        lesson_count: course.lesson_count,
        completed_lessons,
        progress_percent,
        status: status.to_string(),
        total_size_bytes: course.total_size_bytes,
        last_lesson_id,
        last_lesson_title,
        last_module_title,
        last_activity_at,
    }
}

fn build_continue_watching(
    index: &LibraryIndex,
    progress_map: &HashMap<String, LessonProgressRow>,
    last_activity_map: &HashMap<String, CourseLastActivityRow>,
    course_summaries: &[CourseSummary],
) -> Option<ContinueWatching> {
    let mut activities: Vec<&CourseLastActivityRow> = last_activity_map.values().collect();
    activities.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

    for act in activities {
        let Some(course) = index.course_by_id(&act.course_id) else {
            continue;
        };

        let mut lesson_index = 0usize;
        for module in &course.modules {
            for lesson in &module.lessons {
                lesson_index += 1;
                if lesson.id == act.last_lesson_id {
                    let progress = progress_map.get(&lesson.id);
                    let course_pct = course_summaries
                        .iter()
                        .find(|c| c.id == course.id)
                        .map(|c| c.progress_percent)
                        .unwrap_or(0);
                    return Some(ContinueWatching {
                        course_id: course.id.clone(),
                        course_title: course.title.clone(),
                        module_id: module.id.clone(),
                        module_title: module.title.clone(),
                        lesson_id: lesson.id.clone(),
                        lesson_title: lesson.title.clone(),
                        lesson_index,
                        total_lessons_in_course: course.lesson_count,
                        position_seconds: progress.map(|p| p.position_seconds).unwrap_or(0.0),
                        duration_seconds: progress.map(|p| p.duration_seconds).unwrap_or(0.0),
                        course_progress_percent: course_pct,
                        updated_at: act.updated_at.clone(),
                    });
                }
            }
        }
    }

    None
}

fn build_course_detail(
    course: &ScannedCourse,
    progress_map: &HashMap<String, LessonProgressRow>,
    last_activity: Option<&CourseLastActivityRow>,
    note_counts_map: &HashMap<String, usize>,
    transcode_enabled: bool,
) -> CourseDetail {
    let mut total_completed = 0usize;
    let mut has_any_position = false;
    let mut first_lesson_id: Option<String> = None;
    let mut first_uncompleted_id: Option<String> = None;
    let mut last_lesson_valid = false;

    let mut modules = Vec::with_capacity(course.modules.len());

    for module in &course.modules {
        let mut mod_completed = 0usize;
        let mut lessons = Vec::with_capacity(module.lessons.len());

        for lesson in &module.lessons {
            if first_lesson_id.is_none() {
                first_lesson_id = Some(lesson.id.clone());
            }
            if let Some(act) = last_activity {
                if act.last_lesson_id == lesson.id {
                    last_lesson_valid = true;
                }
            }

            let progress = progress_map.get(&lesson.id);
            let completed = progress.map(|p| p.completed).unwrap_or(false);
            let position_seconds = progress.map(|p| p.position_seconds).unwrap_or(0.0);
            let duration_seconds = progress.map(|p| p.duration_seconds).unwrap_or(0.0);

            if completed {
                mod_completed += 1;
                total_completed += 1;
            } else if first_uncompleted_id.is_none() {
                first_uncompleted_id = Some(lesson.id.clone());
            }
            if position_seconds > 0.0 {
                has_any_position = true;
            }

            lessons.push(LessonView {
                id: lesson.id.clone(),
                course_id: lesson.course_id.clone(),
                module_id: lesson.module_id.clone(),
                title: lesson.title.clone(),
                filename: lesson.filename.clone(),
                relative_path: lesson.relative_path.clone(),
                order: lesson.order,
                size_bytes: lesson.size_bytes,
                stream_url: format!("/api/stream/{}", lesson.id),
                completed,
                position_seconds,
                duration_seconds,
                completed_at: progress.and_then(|p| p.completed_at.clone()),
                updated_at: progress.map(|p| p.updated_at.clone()),
                notes_count: note_counts_map.get(&lesson.id).copied().unwrap_or(0),
                subtitles: lesson
                    .subtitles
                    .iter()
                    .map(|s| SubtitleTrackView {
                        id: s.id.clone(),
                        label: s.label.clone(),
                        lang: s.lang.clone(),
                        format: s.format.clone(),
                        url: format!("/api/subtitles/{}", s.id),
                        default: s.default,
                    })
                    .collect(),
                materials: lesson
                    .materials
                    .iter()
                    .map(|m| MaterialView {
                        id: m.id.clone(),
                        title: m.title.clone(),
                        filename: m.filename.clone(),
                        scope: m.scope.clone(),
                        size_bytes: m.size_bytes,
                        view_url: format!("/api/materials/{}", m.id),
                        download_url: format!("/api/materials/{}?download=1", m.id),
                    })
                    .collect(),
                prev_lesson_id: lesson.prev_lesson_id.clone(),
                next_lesson_id: lesson.next_lesson_id.clone(),
            });
        }

        let mod_total = lessons.len();
        modules.push(ModuleView {
            id: module.id.clone(),
            title: module.title.clone(),
            order: module.order,
            lesson_count: mod_total,
            completed_lessons: mod_completed,
            progress_percent: calc_percent(mod_completed, mod_total),
            lessons,
        });
    }

    let active_lesson_id = if last_lesson_valid {
        last_activity.map(|a| a.last_lesson_id.clone())
    } else {
        first_uncompleted_id.or(first_lesson_id)
    };

    let progress_percent = calc_percent(total_completed, course.lesson_count);
    let status = if course.lesson_count > 0 && total_completed == course.lesson_count {
        "completed"
    } else if total_completed > 0 || has_any_position || last_lesson_valid {
        "in_progress"
    } else {
        "not_started"
    };

    CourseDetail {
        id: course.id.clone(),
        title: course.title.clone(),
        relative_path: course.relative_path.clone(),
        module_count: modules.len(),
        lesson_count: course.lesson_count,
        completed_lessons: total_completed,
        progress_percent,
        status: status.to_string(),
        total_size_bytes: course.total_size_bytes,
        active_lesson_id,
        last_activity_at: last_activity.map(|a| a.updated_at.clone()),
        transcode_enabled,
        modules,
        course_materials: course
            .course_materials
            .iter()
            .map(|m| MaterialView {
                id: m.id.clone(),
                title: m.title.clone(),
                filename: m.filename.clone(),
                scope: m.scope.clone(),
                size_bytes: m.size_bytes,
                view_url: format!("/api/materials/{}", m.id),
                download_url: format!("/api/materials/{}?download=1", m.id),
            })
            .collect(),
    }
}

fn compute_course_progress_summary(
    index: &LibraryIndex,
    course_id: &str,
    progress_map: &HashMap<String, LessonProgressRow>,
) -> Result<CourseProgressSummary, AppError> {
    let course = index
        .course_by_id(course_id)
        .ok_or_else(|| AppError::NotFound("Curso não encontrado.".to_string()))?;

    let completed_lessons = course
        .modules
        .iter()
        .flat_map(|m| m.lessons.iter())
        .filter(|l| progress_map.get(&l.id).map(|p| p.completed).unwrap_or(false))
        .count();

    Ok(CourseProgressSummary {
        course_id: course.id.clone(),
        completed_lessons,
        lesson_count: course.lesson_count,
        progress_percent: calc_percent(completed_lessons, course.lesson_count),
    })
}

fn find_lesson_in_course<'a>(
    course: &'a ScannedCourse,
    lesson_id: &str,
) -> Option<(&'a ScannedLesson, &'a str)> {
    for module in &course.modules {
        for lesson in &module.lessons {
            if lesson.id == lesson_id {
                return Some((lesson, module.title.as_str()));
            }
        }
    }
    None
}

fn calc_percent(completed: usize, total: usize) -> u8 {
    if total == 0 {
        0
    } else {
        ((completed * 100) / total).min(100) as u8
    }
}
