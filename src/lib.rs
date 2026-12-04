pub mod api;
pub mod config;
pub mod db;
pub mod error;
pub mod models;
pub mod scanner;
pub mod stream;
pub mod transcode;

#[cfg(test)]
mod integration_tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use axum::body::Body;
    use axum::http::{header, Method, Request, StatusCode};
    use http_body_util::BodyExt;
    use serde_json::{json, Value};
    use tempfile::TempDir;
    use tokio::sync::RwLock;
    use tower::ServiceExt;

    use crate::api::{build_router, AppState};
    use crate::config::Config;
    use crate::db::Database;
    use crate::scanner;

    fn write_file(path: &Path, data: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, data).unwrap();
    }

    async fn setup_test_app() -> (axum::Router, TempDir, TempDir) {
        let courses_dir = TempDir::new().unwrap();
        let web_dir = TempDir::new().unwrap();

        write_file(&web_dir.path().join("index.html"), b"<html><body>SabiaLabSPA</body></html>");
        write_file(
            &courses_dir.path().join("01 - Rust/01 - Intro/01 - Ola.mp4"),
            b"0123456789ABCDEF",
        );
        write_file(
            &courses_dir.path().join("01 - Rust/01 - Intro/01 - Ola.srt"),
            b"1\n00:00:00,000 --> 00:00:02,000\nBem-vindo ao Sabi\xc3\xa1-Lab\n",
        );
        write_file(
            &courses_dir
                .path()
                .join("01 - Rust/01 - Intro/01 - Ola - Slides.pdf"),
            b"%PDF-1.4\n%%EOF\n",
        );
        write_file(
            &courses_dir.path().join("01 - Rust/01 - Intro/02 - Cargo.mp4"),
            b"CARGO_VIDEO_DATA",
        );

        let cfg = Config {
            bind_addr: "127.0.0.1:0".into(),
            courses_dir: courses_dir.path().to_path_buf(),
            data_dir: courses_dir.path().to_path_buf(),
            web_dir: web_dir.path().to_path_buf(),
            transcode_cache_max_mb: 1024,
            transcode_threads: 2,
        };
        let db = Database::open_in_memory().unwrap();
        let index = scanner::scan_courses(&cfg.courses_dir).unwrap();
        let transcode = crate::transcode::TranscodeService::disabled(cfg.transcode_cache_dir());
        let state = AppState {
            config: cfg,
            db,
            library: Arc::new(RwLock::new(index)),
            transcode,
        };

        (build_router(state), courses_dir, web_dir)
    }

    async fn json_body(res: axum::response::Response) -> Value {
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn full_api_flow_progress_notes_streaming_and_rescan() {
        let (app, courses_dir, _web_dir) = setup_test_app().await;

        // 1. Health check
        let res = app
            .clone()
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let health = json_body(res).await;
        assert_eq!(health["status"], "ok");
        assert_eq!(health["courses_count"], 1);
        assert_eq!(health["lessons_count"], 2);

        // 2. Library listing
        let res = app
            .clone()
            .oneshot(Request::get("/api/library").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let lib = json_body(res).await;
        let course_id = lib["courses"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(lib["courses"][0]["lesson_count"], 2);
        assert_eq!(lib["courses"][0]["progress_percent"], 0);

        // 3. Course detail
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/courses/{course_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let detail = json_body(res).await;
        let lesson1 = &detail["modules"][0]["lessons"][0];
        let lesson2 = &detail["modules"][0]["lessons"][1];
        let l1_id = lesson1["id"].as_str().unwrap().to_string();
        let l2_id = lesson2["id"].as_str().unwrap().to_string();
        let sub_id = lesson1["subtitles"][0]["id"].as_str().unwrap().to_string();
        let mat_id = lesson1["materials"][0]["id"].as_str().unwrap().to_string();
        assert_eq!(lesson1["next_lesson_id"], l2_id);

        // 4. Progress update & complete
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri("/api/progress")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({
                            "lesson_id": l1_id,
                            "position_seconds": 42.5,
                            "duration_seconds": 180.0
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let upd = json_body(res).await;
        assert_eq!(upd["progress"]["position_seconds"], 42.5);
        assert_eq!(upd["progress"]["completed"], false);

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/progress/complete")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "lesson_id": l1_id, "completed": true }).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let comp = json_body(res).await;
        assert_eq!(comp["progress"]["completed"], true);
        assert_eq!(comp["next_lesson_id"], l2_id);
        assert_eq!(comp["course_summary"]["progress_percent"], 50);

        // Verify Continue Watching now points to lesson 1
        let res = app
            .clone()
            .oneshot(Request::get("/api/library").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let lib2 = json_body(res).await;
        assert_eq!(lib2["continue_watching"]["lesson_id"], l1_id);
        assert_eq!(lib2["continue_watching"]["course_progress_percent"], 50);

        // 5. Notes CRUD
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri(format!("/api/lessons/{l1_id}/notes"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "timestamp_seconds": 15.0, "content": "Ponto importante" })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::CREATED);
        let created_note = json_body(res).await;
        let note_id = created_note["id"].as_i64().unwrap();

        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/lessons/{l1_id}/notes"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let notes = json_body(res).await;
        assert_eq!(notes.as_array().unwrap().len(), 1);

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::PUT)
                    .uri(format!("/api/notes/{note_id}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        json!({ "content": "Ponto atualizado", "timestamp_seconds": 18.0 })
                            .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let upd_note = json_body(res).await;
        assert_eq!(upd_note["content"], "Ponto atualizado");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/notes/{note_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // 6. Range streaming (200, 206, 416)
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/stream/{l1_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get(header::ACCEPT_RANGES).unwrap(), "bytes");
        assert_eq!(res.headers().get(header::CONTENT_TYPE).unwrap(), "video/mp4");
        let full_bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&full_bytes[..], b"0123456789ABCDEF");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/stream/{l1_id}"))
                    .header(header::RANGE, "bytes=4-9")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 4-9/16"
        );
        let partial_bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&partial_bytes[..], b"456789");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/stream/{l1_id}"))
                    .header(header::RANGE, "bytes=0-0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 0-0/16"
        );
        assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "1");
        let single_byte = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&single_byte[..], b"0");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/stream/{l1_id}"))
                    .header(header::RANGE, "bytes=0-")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 0-15/16"
        );
        assert_eq!(res.headers().get(header::CONTENT_LENGTH).unwrap(), "16");
        let open_end_bytes = res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&open_end_bytes[..], b"0123456789ABCDEF");

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/stream/{l1_id}"))
                    .header(header::RANGE, "bytes=999-1005")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */16"
        );

        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/stream/{l1_id}"))
                    .header(header::RANGE, "bytes=-0")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            res.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */16"
        );

        // 7. SRT -> VTT subtitle serving
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/subtitles/{sub_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/vtt; charset=utf-8"
        );
        let vtt_body = String::from_utf8(
            res.into_body().collect().await.unwrap().to_bytes().to_vec(),
        )
        .unwrap();
        assert!(vtt_body.starts_with("WEBVTT\n\n"));
        assert!(vtt_body.contains("00:00:00.000 --> 00:00:02.000"));

        // 8. PDF material serving (inline & download)
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/materials/{mat_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/pdf"
        );
        assert!(res
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("inline;"));

        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/materials/{mat_id}?download=1"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(res
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("attachment;"));

        // 9. Rescan picks up newly created course
        write_file(
            &courses_dir.path().join("02 - Go/01 - Goroutines.mp4"),
            b"GO_VIDEO",
        );
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::POST)
                    .uri("/api/rescan")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let rescanned = json_body(res).await;
        assert_eq!(rescanned["stats"]["total_courses"], 2);

        // 10. API 404 returns JSON vs SPA fallback returns HTML
        let res = app
            .clone()
            .oneshot(
                Request::get("/api/rota-inexistente")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let err_json = json_body(res).await;
        assert!(err_json["error"].as_str().is_some());

        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/course/{course_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let html = String::from_utf8(
            res.into_body().collect().await.unwrap().to_bytes().to_vec(),
        )
        .unwrap();
        assert!(html.contains("SabiaLabSPA"));
    }

    #[tokio::test]
    async fn subtitle_offset_and_invalid_quality_parameters_behave_correctly() {
        let (app, _courses_dir, _web_dir) = setup_test_app().await;

        let res = app
            .clone()
            .oneshot(Request::get("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let health = json_body(res).await;
        assert_eq!(health["transcode_enabled"], false);

        let res = app
            .clone()
            .oneshot(Request::get("/api/library").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let lib = json_body(res).await;
        assert_eq!(lib["transcode_enabled"], false);
        let course_id = lib["courses"][0]["id"].as_str().unwrap();

        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/courses/{course_id}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let detail = json_body(res).await;
        assert_eq!(detail["transcode_enabled"], false);
        let lesson = &detail["modules"][0]["lessons"][0];
        let lesson_id = lesson["id"].as_str().unwrap();
        let subtitle_id = lesson["subtitles"][0]["id"].as_str().unwrap();

        // Shifted subtitle
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/subtitles/{subtitle_id}?offset=1"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let vtt = String::from_utf8(
            res.into_body().collect().await.unwrap().to_bytes().to_vec(),
        )
        .unwrap();
        assert!(vtt.contains("00:00:00.000 --> 00:00:01.000"));

        // Invalid quality returns 400 Bad Request
        let res = app
            .clone()
            .oneshot(
                Request::get(format!("/api/stream/{lesson_id}?quality=invalid"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }
}
