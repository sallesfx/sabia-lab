use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::Stdio;
use std::task::{Context, Poll};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::process::{Child, ChildStdout, Command};
use tokio::sync::{Mutex, OwnedSemaphorePermit, RwLock, Semaphore};
use tokio_util::io::ReaderStream;

use crate::error::AppError;
use crate::models::MediaInfo;
use crate::stream;

const MAX_CONCURRENT_TRANSCODES: usize = 2;
const FFMPEG_SEMAPHORE_TIMEOUT: Duration = Duration::from_secs(20);
const HLS_READY_TIMEOUT: Duration = Duration::from_secs(20);

/// Supported playback quality presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Quality {
    Original,
    P720,
    P480,
    P360,
    Audio,
}

#[derive(Debug, Clone, Copy)]
struct VideoPreset {
    max_height: u32,
    crf: &'static str,
    maxrate: &'static str,
    bufsize: &'static str,
    audio_bitrate: &'static str,
}

impl Quality {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "original" | "" => Some(Self::Original),
            "720p" => Some(Self::P720),
            "480p" => Some(Self::P480),
            "360p" => Some(Self::P360),
            "audio" => Some(Self::Audio),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::P720 => "720p",
            Self::P480 => "480p",
            Self::P360 => "360p",
            Self::Audio => "audio",
        }
    }

    pub fn is_transcoded(self) -> bool {
        !matches!(self, Self::Original)
    }

    fn video_preset(self) -> Option<VideoPreset> {
        match self {
            Self::P720 => Some(VideoPreset {
                max_height: 720,
                crf: "25",
                maxrate: "1500k",
                bufsize: "3000k",
                audio_bitrate: "96k",
            }),
            Self::P480 => Some(VideoPreset {
                max_height: 480,
                crf: "26",
                maxrate: "800k",
                bufsize: "1600k",
                audio_bitrate: "96k",
            }),
            Self::P360 => Some(VideoPreset {
                max_height: 360,
                crf: "28",
                maxrate: "420k",
                bufsize: "840k",
                audio_bitrate: "64k",
            }),
            Self::Original | Self::Audio => None,
        }
    }
}

/// Manages optional on-demand video/audio transcoding, probing, and bounded disk caching.
#[derive(Clone)]
pub struct TranscodeService {
    ffmpeg_available: bool,
    ffprobe_available: bool,
    cache_dir: PathBuf,
    max_cache_bytes: u64,
    threads: u8,
    semaphore: Arc<Semaphore>,
    probe_cache: Arc<RwLock<HashMap<String, MediaInfo>>>,
    audio_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    hls_locks: Arc<Mutex<HashMap<String, Arc<Mutex<()>>>>>,
    active_hls_jobs: Arc<Mutex<HashMap<String, tokio::sync::watch::Sender<bool>>>>,
    cache_prune_lock: Arc<Mutex<()>>,
}

use std::sync::Arc;

impl TranscodeService {
    /// Detects `ffmpeg`/`ffprobe` binaries in PATH and initializes cache directories.
    pub fn detect(cache_dir: PathBuf, max_cache_mb: u64, threads: u8) -> Self {
        let ffmpeg_available = probe_binary("ffmpeg");
        let ffprobe_available = probe_binary("ffprobe");

        if ffmpeg_available {
            if let Err(err) = std::fs::create_dir_all(cache_dir.join("audio")) {
                tracing::warn!(error = %err, "Failed to create transcode audio cache dir");
            }
            if let Err(err) = std::fs::create_dir_all(cache_dir.join("hls")) {
                tracing::warn!(error = %err, "Failed to create transcode hls cache dir");
            }
        }

        tracing::info!(
            ffmpeg_available,
            ffprobe_available,
            cache_dir = %cache_dir.display(),
            max_cache_mb,
            threads = threads.clamp(1, 8),
            "Transcode service initialized"
        );

        Self {
            ffmpeg_available,
            ffprobe_available,
            cache_dir,
            max_cache_bytes: max_cache_mb.saturating_mul(1024 * 1024),
            threads: threads.clamp(1, 8),
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_TRANSCODES)),
            probe_cache: Arc::new(RwLock::new(HashMap::new())),
            audio_locks: Arc::new(Mutex::new(HashMap::new())),
            hls_locks: Arc::new(Mutex::new(HashMap::new())),
            active_hls_jobs: Arc::new(Mutex::new(HashMap::new())),
            cache_prune_lock: Arc::new(Mutex::new(())),
        }
    }

    /// Creates a service instance with transcoding explicitly disabled (useful in offline unit tests).
    pub fn disabled(cache_dir: PathBuf) -> Self {
        Self {
            ffmpeg_available: false,
            ffprobe_available: false,
            cache_dir,
            max_cache_bytes: 0,
            threads: 2,
            semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_TRANSCODES)),
            probe_cache: Arc::new(RwLock::new(HashMap::new())),
            audio_locks: Arc::new(Mutex::new(HashMap::new())),
            hls_locks: Arc::new(Mutex::new(HashMap::new())),
            active_hls_jobs: Arc::new(Mutex::new(HashMap::new())),
            cache_prune_lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.ffmpeg_available
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Returns cached or freshly probed media duration & resolution using `ffprobe`.
    pub async fn probe_media(
        &self,
        lesson_id: &str,
        file_path: &Path,
    ) -> Result<MediaInfo, AppError> {
        let cache_key = source_cache_key(lesson_id, file_path).await;
        if let Some(cached) = self.probe_cache.read().await.get(&cache_key).cloned() {
            return Ok(cached);
        }

        if !self.ffprobe_available {
            return Err(AppError::BadRequest(
                "ffprobe não está disponível para inspecionar a mídia.".to_string(),
            ));
        }

        let output = Command::new("ffprobe")
            .args([
                "-v",
                "quiet",
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
            ])
            .arg(file_path)
            .output()
            .await
            .map_err(|err| AppError::Internal(format!("Falha ao executar ffprobe: {err}")))?;

        if !output.status.success() {
            return Err(AppError::Internal(
                "ffprobe retornou erro ao analisar o arquivo de aula.".to_string(),
            ));
        }

        let parsed: Value = serde_json::from_slice(&output.stdout).map_err(|err| {
            AppError::Internal(format!("Saída inválida do ffprobe: {err}"))
        })?;

        let duration_seconds = parsed
            .get("format")
            .and_then(|f| f.get("duration"))
            .and_then(|d| d.as_str())
            .and_then(|s| s.parse::<f64>().ok())
            .filter(|d| d.is_finite() && *d >= 0.0)
            .unwrap_or(0.0);

        let video_stream = parsed
            .get("streams")
            .and_then(|s| s.as_array())
            .and_then(|arr| {
                arr.iter().find(|item| {
                    item.get("codec_type").and_then(|v| v.as_str()) == Some("video")
                })
            });

        let width = video_stream
            .and_then(|s| s.get("width"))
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());
        let height = video_stream
            .and_then(|s| s.get("height"))
            .and_then(|v| v.as_u64())
            .and_then(|v| u32::try_from(v).ok());

        let info = MediaInfo {
            duration_seconds,
            width,
            height,
        };

        self.probe_cache.write().await.insert(cache_key, info.clone());
        Ok(info)
    }

    /// Streams audio-only AAC/M4A with disk caching and HTTP Range support.
    pub async fn stream_audio_cached(
        &self,
        lesson_id: &str,
        source_path: &Path,
        range_header: Option<&str>,
    ) -> Result<Response, AppError> {
        self.ensure_ffmpeg_enabled()?;

        let audio_dir = self.cache_dir.join("audio");
        tokio::fs::create_dir_all(&audio_dir).await?;

        let key = source_cache_key(lesson_id, source_path).await;
        let final_path = audio_dir.join(format!("{key}.m4a"));

        if !tokio::fs::try_exists(&final_path).await.unwrap_or(false) {
            let lock = get_key_lock(&self.audio_locks, &key).await;
            let _guard = lock.lock().await;

            if !tokio::fs::try_exists(&final_path).await.unwrap_or(false) {
                let _permit = self.acquire_permit().await?;
                let tmp_path = audio_dir.join(format!("{key}.{}.tmp.m4a", std::process::id()));

                let status = Command::new("ffmpeg")
                    .args(["-hide_banner", "-nostats", "-loglevel", "error", "-y", "-i"])
                    .arg(source_path)
                    .args([
                        "-vn",
                        "-c:a",
                        "aac",
                        "-b:a",
                        "64k",
                        "-ac",
                        "2",
                        "-movflags",
                        "+faststart",
                        "-threads",
                    ])
                    .arg(self.threads.to_string())
                    .args(["-f", "mp4"])
                    .arg(&tmp_path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .output()
                    .await
                    .map_err(|err| AppError::Internal(format!("Falha ao executar ffmpeg: {err}")))?;

                if !status.status.success() {
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    let stderr_msg = String::from_utf8_lossy(&status.stderr);
                    return Err(AppError::Internal(format!(
                        "Falha ao gerar faixa de áudio: {}",
                        stderr_msg.trim()
                    )));
                }

                tokio::fs::rename(&tmp_path, &final_path).await?;
                self.spawn_prune_lru();
            }
        } else {
            touch_path_best_effort(&final_path).await;
        }

        stream::stream_file_with_range(&self.cache_dir, &final_path, range_header, None).await
    }

    /// Streams live fragmented MP4 (`ffmpeg -> pipe:1`) starting at `start_seconds`.
    pub async fn stream_fmp4(
        &self,
        lesson_id: &str,
        source_path: &Path,
        quality: Quality,
        start_seconds: f64,
    ) -> Result<Response, AppError> {
        self.ensure_ffmpeg_enabled()?;
        let preset = quality.video_preset().ok_or_else(|| {
            AppError::BadRequest("Qualidade de vídeo inválida para fMP4.".to_string())
        })?;

        let start = if start_seconds.is_finite() && start_seconds > 0.0 {
            start_seconds
        } else {
            0.0
        };

        let permit = self.acquire_permit().await?;

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-nostats", "-loglevel", "error"]);
        if start > 0.05 {
            cmd.args(["-ss", &format!("{start:.3}")]);
        }
        let scale_filter = format!(
            "scale=-2:'min(ih,{})':flags=fast_bilinear,pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p",
            preset.max_height
        );
        cmd.arg("-i")
            .arg(source_path)
            .args(["-map", "0:v:0", "-map", "0:a:0?"])
            .args(["-vf", &scale_filter])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-profile:v",
                "main",
                "-level",
                "3.1",
                "-crf",
                preset.crf,
                "-maxrate",
                preset.maxrate,
                "-bufsize",
                preset.bufsize,
                "-g",
                "48",
                "-keyint_min",
                "48",
                "-sc_threshold",
                "0",
                "-threads",
            ])
            .arg(self.threads.to_string())
            .args(["-c:a", "aac", "-b:a", preset.audio_bitrate, "-ac", "2"])
            .args([
                "-movflags",
                "frag_keyframe+empty_moov+default_base_moof",
                "-f",
                "mp4",
                "pipe:1",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|err| AppError::Internal(format!("Falha ao iniciar ffmpeg: {err}")))?;

        let stdout = child.stdout.take().ok_or_else(|| {
            AppError::Internal("ffmpeg não disponibilizou stdout para streaming.".to_string())
        })?;
        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_logger(stderr, lesson_id.to_string(), quality.as_str());
        }

        let guarded = GuardedChildStdout {
            stdout,
            child,
            _permit: permit,
            lesson_id: lesson_id.to_string(),
            profile: quality.as_str(),
        };

        let body = Body::from_stream(ReaderStream::with_capacity(guarded, 64 * 1024));
        let mut response = Response::new(body);
        *response.status_mut() = StatusCode::OK;
        response.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("video/mp4"),
        );
        response.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store"),
        );
        Ok(response)
    }

    /// Generates (or reuses cached) HLS playlist + segments starting at `start_seconds`.
    pub async fn serve_hls_playlist(
        &self,
        lesson_id: &str,
        source_path: &Path,
        quality: Quality,
        start_seconds: f64,
    ) -> Result<Response, AppError> {
        self.ensure_ffmpeg_enabled()?;
        let preset = quality.video_preset().ok_or_else(|| {
            AppError::BadRequest("Qualidade inválida para playlist HLS.".to_string())
        })?;

        let bucket = if start_seconds.is_finite() && start_seconds > 0.0 {
            start_seconds.floor() as u64
        } else {
            0
        };

        let source_key = source_cache_key(lesson_id, source_path).await;
        let bucket_dir_name = format!("{source_key}_{}_{bucket}", quality.as_str());
        let hls_root = self.cache_dir.join("hls");
        let bucket_dir = hls_root.join(&bucket_dir_name);
        let playlist_path = bucket_dir.join("index.m3u8");

        if !tokio::fs::try_exists(&playlist_path).await.unwrap_or(false) {
            let lock = get_key_lock(&self.hls_locks, &bucket_dir_name).await;
            let _guard = lock.lock().await;

            if !tokio::fs::try_exists(&playlist_path).await.unwrap_or(false) {
                self.start_hls_job(
                    lesson_id,
                    source_path,
                    quality,
                    preset,
                    bucket,
                    &bucket_dir,
                    &playlist_path,
                )
                .await?;
            }
        }

        let content = tokio::fs::read(&playlist_path).await?;
        touch_path_best_effort(&bucket_dir).await;

        let is_complete = content
            .windows(b"#EXT-X-ENDLIST".len())
            .any(|w| w == b"#EXT-X-ENDLIST");
        let cache_control = if is_complete {
            "public, max-age=3600"
        } else {
            "no-store"
        };

        Ok((
            StatusCode::OK,
            [
                (header::CONTENT_TYPE, "application/vnd.apple.mpegurl"),
                (header::CACHE_CONTROL, cache_control),
            ],
            content,
        )
            .into_response())
    }

    /// Serves a validated cached HLS `.ts` segment from a previously started bucket.
    pub async fn serve_hls_segment(
        &self,
        lesson_id: &str,
        source_path: &Path,
        quality: Quality,
        start_bucket: u64,
        segment: &str,
        range_header: Option<&str>,
    ) -> Result<Response, AppError> {
        self.ensure_ffmpeg_enabled()?;
        if !is_valid_hls_segment_name(segment) {
            return Err(AppError::BadRequest(
                "Nome de segmento HLS inválido.".to_string(),
            ));
        }

        let source_key = source_cache_key(lesson_id, source_path).await;
        let bucket_dir_name = format!("{source_key}_{}_{start_bucket}", quality.as_str());
        let seg_path = self.cache_dir.join("hls").join(bucket_dir_name).join(segment);

        // Wait briefly in case ffmpeg is actively flushing the requested segment
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !tokio::fs::try_exists(&seg_path).await.unwrap_or(false) {
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::NotFound(
                    "Segmento HLS ainda não disponível.".to_string(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(120)).await;
        }

        touch_path_best_effort(&seg_path).await;
        stream::stream_file_with_range(&self.cache_dir, &seg_path, range_header, None).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_hls_job(
        &self,
        lesson_id: &str,
        source_path: &Path,
        quality: Quality,
        preset: VideoPreset,
        bucket: u64,
        bucket_dir: &Path,
        playlist_path: &Path,
    ) -> Result<(), AppError> {
        // Cancel any previous active HLS transcode for the same lesson so rapid scrubbing doesn't stack CPU jobs
        {
            let mut active = self.active_hls_jobs.lock().await;
            if let Some(prev_cancel) = active.remove(lesson_id) {
                let _ = prev_cancel.send(true);
            }
        }

        let permit = self.acquire_permit().await?;
        tokio::fs::create_dir_all(bucket_dir).await?;

        let segment_pattern = bucket_dir.join("seg_%04d.ts");
        let base_url = format!(
            "/api/hls/{lesson_id}/{}/{bucket}/",
            quality.as_str()
        );
        let scale_filter = format!(
            "scale=-2:'min(ih,{})':flags=fast_bilinear,pad=ceil(iw/2)*2:ceil(ih/2)*2,format=yuv420p",
            preset.max_height
        );

        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-hide_banner", "-nostats", "-loglevel", "error", "-y"]);
        if bucket > 0 {
            cmd.args(["-ss", &bucket.to_string()]);
        }
        cmd.arg("-i")
            .arg(source_path)
            .args(["-map", "0:v:0", "-map", "0:a:0?"])
            .args(["-vf", &scale_filter])
            .args([
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-profile:v",
                "main",
                "-level",
                "3.1",
                "-crf",
                preset.crf,
                "-maxrate",
                preset.maxrate,
                "-bufsize",
                preset.bufsize,
                "-g",
                "48",
                "-keyint_min",
                "48",
                "-sc_threshold",
                "0",
                "-threads",
            ])
            .arg(self.threads.to_string())
            .args(["-c:a", "aac", "-b:a", preset.audio_bitrate, "-ac", "2"])
            .args([
                "-f",
                "hls",
                "-hls_time",
                "4",
                "-hls_playlist_type",
                "event",
                "-hls_flags",
                "independent_segments+temp_file",
                "-hls_base_url",
                &base_url,
                "-hls_segment_filename",
            ])
            .arg(&segment_pattern)
            .arg(playlist_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .map_err(|err| AppError::Internal(format!("Falha ao iniciar ffmpeg HLS: {err}")))?;

        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_logger(stderr, lesson_id.to_string(), quality.as_str());
        }

        let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
        {
            let mut active = self.active_hls_jobs.lock().await;
            active.insert(lesson_id.to_string(), cancel_tx);
        }

        let first_seg = bucket_dir.join("seg_0000.ts");
        let playlist_clone = playlist_path.to_path_buf();
        let service_for_bg = self.clone();
        let lesson_for_bg = lesson_id.to_string();

        // Spawn supervisor so ffmpeg continues generating segments for full playback duration
        // and drops the semaphore permit upon exit or cancellation.
        tokio::spawn(async move {
            let _permit = permit;
            tokio::select! {
                _ = child.wait() => {}
                _ = cancel_rx.changed() => {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                }
            }
            let mut active = service_for_bg.active_hls_jobs.lock().await;
            active.remove(&lesson_for_bg);
            service_for_bg.spawn_prune_lru();
        });

        let deadline = tokio::time::Instant::now() + HLS_READY_TIMEOUT;
        loop {
            let has_playlist = tokio::fs::try_exists(&playlist_clone).await.unwrap_or(false);
            let has_first_seg = tokio::fs::try_exists(&first_seg).await.unwrap_or(false);
            if has_playlist && has_first_seg {
                if let Ok(text) = tokio::fs::read_to_string(&playlist_clone).await {
                    if text.contains("seg_0000.ts") {
                        return Ok(());
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(AppError::Internal(
                    "Tempo limite aguardando o primeiro segmento HLS.".to_string(),
                ));
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn ensure_ffmpeg_enabled(&self) -> Result<(), AppError> {
        if !self.ffmpeg_available {
            return Err(AppError::BadRequest(
                "Transcodificação indisponível porque o binário ffmpeg não foi encontrado."
                    .to_string(),
            ));
        }
        Ok(())
    }

    async fn acquire_permit(&self) -> Result<OwnedSemaphorePermit, AppError> {
        tokio::time::timeout(
            FFMPEG_SEMAPHORE_TIMEOUT,
            self.semaphore.clone().acquire_owned(),
        )
        .await
        .map_err(|_| {
            AppError::Internal(
                "Servidor ocupado com outras transcodificações; tente novamente em instantes."
                    .to_string(),
            )
        })?
        .map_err(|_| AppError::Internal("Semáforo de transcodificação encerrado.".to_string()))
    }

    fn spawn_prune_lru(&self) {
        if self.max_cache_bytes == 0 {
            return;
        }
        let cache_dir = self.cache_dir.clone();
        let max_bytes = self.max_cache_bytes;
        let lock = self.cache_prune_lock.clone();
        tokio::spawn(async move {
            let _guard = lock.lock().await;
            let _ = tokio::task::spawn_blocking(move || prune_cache_lru_sync(&cache_dir, max_bytes))
                .await;
        });
    }
}

struct GuardedChildStdout {
    stdout: ChildStdout,
    child: Child,
    _permit: OwnedSemaphorePermit,
    lesson_id: String,
    profile: &'static str,
}

impl AsyncRead for GuardedChildStdout {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

impl Drop for GuardedChildStdout {
    fn drop(&mut self) {
        if let Err(err) = self.child.start_kill() {
            tracing::debug!(
                lesson_id = %self.lesson_id,
                profile = self.profile,
                error = %err,
                "start_kill skipped or failed on ffmpeg stream drop"
            );
        }
        let _ = self.child.try_wait();
    }
}

fn spawn_stderr_logger(
    mut stderr: tokio::process::ChildStderr,
    lesson_id: String,
    profile: &'static str,
) {
    tokio::spawn(async move {
        let mut buf = Vec::new();
        if stderr.read_to_end(&mut buf).await.is_ok() && !buf.is_empty() {
            let msg = String::from_utf8_lossy(&buf);
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                tracing::warn!(lesson_id = %lesson_id, profile, stderr = %trimmed, "ffmpeg stderr");
            }
        }
    });
}

fn probe_binary(name: &str) -> bool {
    std::process::Command::new(name)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

async fn source_cache_key(lesson_id: &str, source_path: &Path) -> String {
    let meta = tokio::fs::metadata(source_path).await.ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);

    let mut hasher = Sha256::new();
    hasher.update(lesson_id.as_bytes());
    hasher.update(b":");
    hasher.update(size.to_le_bytes());
    hasher.update(mtime.to_le_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..12])
}

async fn get_key_lock(
    map: &Mutex<HashMap<String, Arc<Mutex<()>>>>,
    key: &str,
) -> Arc<Mutex<()>> {
    let mut guard = map.lock().await;
    guard
        .entry(key.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(())))
        .clone()
}

async fn touch_path_best_effort(path: &Path) {
    let p = path.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || {
        if let Ok(file) = std::fs::OpenOptions::new().write(true).open(&p) {
            let _ = file.set_modified(SystemTime::now());
        }
    })
    .await;
}

/// Validates HLS segment names strictly against `seg_<digits>.ts`.
pub fn is_valid_hls_segment_name(segment: &str) -> bool {
    let Some(stem) = segment.strip_prefix("seg_").and_then(|s| s.strip_suffix(".ts")) else {
        return false;
    };
    !stem.is_empty() && stem.bytes().all(|b| b.is_ascii_digit())
}

#[derive(Debug)]
struct CacheUnit {
    path: PathBuf,
    is_dir: bool,
    size_bytes: u64,
    modified: SystemTime,
}

/// Enforces `max_bytes` across cached audio files and HLS bucket directories using oldest mtime first.
pub fn prune_cache_lru_sync(cache_dir: &Path, max_bytes: u64) -> std::io::Result<()> {
    let mut units: Vec<CacheUnit> = Vec::new();
    let mut total_bytes: u64 = 0;

    let audio_dir = cache_dir.join("audio");
    if let Ok(entries) = std::fs::read_dir(&audio_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() {
                if let Ok(meta) = entry.metadata() {
                    let size = meta.len();
                    let modified = meta.modified().unwrap_or(UNIX_EPOCH);
                    total_bytes = total_bytes.saturating_add(size);
                    units.push(CacheUnit {
                        path,
                        is_dir: false,
                        size_bytes: size,
                        modified,
                    });
                }
            }
        }
    }

    let hls_dir = cache_dir.join("hls");
    if let Ok(entries) = std::fs::read_dir(&hls_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let (size, latest_mtime) = dir_size_and_latest_mtime(&path);
                total_bytes = total_bytes.saturating_add(size);
                units.push(CacheUnit {
                    path,
                    is_dir: true,
                    size_bytes: size,
                    modified: latest_mtime,
                });
            }
        }
    }

    if total_bytes <= max_bytes {
        return Ok(());
    }

    units.sort_by_key(|u| u.modified);

    for unit in units {
        if total_bytes <= max_bytes {
            break;
        }
        let removed = if unit.is_dir {
            std::fs::remove_dir_all(&unit.path).is_ok()
        } else {
            std::fs::remove_file(&unit.path).is_ok()
        };
        if removed {
            total_bytes = total_bytes.saturating_sub(unit.size_bytes);
        }
    }

    Ok(())
}

fn dir_size_and_latest_mtime(dir: &Path) -> (u64, SystemTime) {
    let mut total = 0u64;
    let mut latest = UNIX_EPOCH;
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if meta.is_file() {
                    total = total.saturating_add(meta.len());
                    if let Ok(m) = meta.modified() {
                        if m > latest {
                            latest = m;
                        }
                    }
                }
            }
        }
    }
    (total, latest)
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;
    use tempfile::TempDir;

    #[test]
    fn parses_quality_presets_and_validates_hls_segment_names() {
        assert_eq!(Quality::parse("original"), Some(Quality::Original));
        assert_eq!(Quality::parse("720p"), Some(Quality::P720));
        assert_eq!(Quality::parse("480P"), Some(Quality::P480));
        assert_eq!(Quality::parse("360p"), Some(Quality::P360));
        assert_eq!(Quality::parse("audio"), Some(Quality::Audio));
        assert_eq!(Quality::parse("1080p"), None);

        assert!(is_valid_hls_segment_name("seg_0000.ts"));
        assert!(is_valid_hls_segment_name("seg_123.ts"));
        assert!(!is_valid_hls_segment_name("../seg_0000.ts"));
        assert!(!is_valid_hls_segment_name("seg_abc.ts"));
        assert!(!is_valid_hls_segment_name("index.m3u8"));
    }

    #[test]
    fn prunes_oldest_cached_entries_first() {
        let tmp = TempDir::new().unwrap();
        let audio = tmp.path().join("audio");
        std::fs::create_dir_all(&audio).unwrap();

        let old_file = audio.join("old.m4a");
        let new_file = audio.join("new.m4a");
        std::fs::write(&old_file, vec![1u8; 600]).unwrap();
        std::fs::write(&new_file, vec![2u8; 600]).unwrap();

        let f_old = std::fs::OpenOptions::new().write(true).open(&old_file).unwrap();
        f_old
            .set_modified(UNIX_EPOCH + Duration::from_secs(100))
            .unwrap();
        let f_new = std::fs::OpenOptions::new().write(true).open(&new_file).unwrap();
        f_new
            .set_modified(UNIX_EPOCH + Duration::from_secs(200))
            .unwrap();

        prune_cache_lru_sync(tmp.path(), 700).unwrap();
        assert!(!old_file.exists());
        assert!(new_file.exists());
    }

    #[tokio::test]
    async fn probes_and_transcodes_synthetic_video_when_ffmpeg_exists() {
        if !probe_binary("ffmpeg") || !probe_binary("ffprobe") {
            return;
        }

        let tmp = TempDir::new().unwrap();
        let sample = tmp.path().join("sample.mp4");
        let cache = tmp.path().join("cache");

        // Generate a tiny 1-second 640x360 synthetic MP4 with audio
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=640x360:d=1",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=1",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                "-y",
            ])
            .arg(&sample)
            .status()
            .unwrap();
        assert!(status.success());

        let svc = TranscodeService::detect(cache.clone(), 64, 1);
        assert!(svc.is_enabled());

        let info = svc.probe_media("lesson-1", &sample).await.unwrap();
        assert!(info.duration_seconds >= 0.8);
        assert_eq!(info.width, Some(640));
        assert_eq!(info.height, Some(360));

        // Test live fMP4 streaming
        let fmp4_res = svc
            .stream_fmp4("lesson-1", &sample, Quality::P360, 0.0)
            .await
            .unwrap();
        assert_eq!(fmp4_res.status(), StatusCode::OK);
        let bytes = fmp4_res.into_body().collect().await.unwrap().to_bytes();
        assert!(!bytes.is_empty());

        // Test cached audio streaming with Range
        let audio_res = svc
            .stream_audio_cached("lesson-1", &sample, Some("bytes=0-63"))
            .await
            .unwrap();
        assert_eq!(audio_res.status(), StatusCode::PARTIAL_CONTENT);
        let audio_bytes = audio_res.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(audio_bytes.len(), 64);

        // Test HLS playlist + segment serving
        let hls_res = svc
            .serve_hls_playlist("lesson-1", &sample, Quality::P360, 0.0)
            .await
            .unwrap();
        assert_eq!(hls_res.status(), StatusCode::OK);
        let playlist = String::from_utf8(
            hls_res
                .into_body()
                .collect()
                .await
                .unwrap()
                .to_bytes()
                .to_vec(),
        )
        .unwrap();
        assert!(playlist.contains("#EXTM3U"));
        assert!(playlist.contains("seg_0000.ts"));

        let seg_res = svc
            .serve_hls_segment("lesson-1", &sample, Quality::P360, 0, "seg_0000.ts", None)
            .await
            .unwrap();
        assert_eq!(seg_res.status(), StatusCode::OK);
    }
}
