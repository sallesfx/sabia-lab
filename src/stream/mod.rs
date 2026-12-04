use std::fs;
use std::io::SeekFrom;
use std::path::{Component, Path, PathBuf};

use axum::body::Body;
use axum::http::{header, HeaderValue, Response, StatusCode};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;

use crate::error::AppError;

const STREAM_CHUNK_BYTES: usize = 64 * 1024;

/// Validates that `candidate` has no parent-directory traversal (`..`) and resolves
/// inside `root` after canonicalizing symlinks.
pub fn validate_path_within_root(root: &Path, candidate: &Path) -> Result<PathBuf, AppError> {
    if candidate
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(AppError::Forbidden(
            "Caminho inválido: tentativa de travessia de diretório.".to_string(),
        ));
    }

    let canonical_root = fs::canonicalize(root).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound("Diretório raiz de cursos não encontrado.".to_string())
        } else {
            AppError::Io(e)
        }
    })?;

    let canonical_candidate = fs::canonicalize(candidate).map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            AppError::NotFound("Arquivo solicitado não encontrado.".to_string())
        } else {
            AppError::Io(e)
        }
    })?;

    if !canonical_candidate.starts_with(&canonical_root) {
        return Err(AppError::Forbidden(
            "Acesso negado: arquivo fora do diretório permitido.".to_string(),
        ));
    }

    if !canonical_candidate.is_file() {
        return Err(AppError::NotFound(
            "Arquivo solicitado não existe.".to_string(),
        ));
    }

    Ok(canonical_candidate)
}

/// Parses an RFC 7233 single byte range (`bytes=start-end`, `bytes=start-`, `bytes=-suffix`).
pub fn parse_range_header(header_val: &str, total_size: u64) -> Result<(u64, u64), AppError> {
    if total_size == 0 {
        return Err(AppError::RangeNotSatisfiable { total_size });
    }

    let trimmed = header_val.trim();
    let Some(prefix) = trimmed.get(..6) else {
        return Err(AppError::RangeNotSatisfiable { total_size });
    };
    if !prefix.eq_ignore_ascii_case("bytes=") {
        return Err(AppError::RangeNotSatisfiable { total_size });
    }

    let spec = trimmed[6..].trim();
    if spec.is_empty() || spec.contains(',') {
        return Err(AppError::RangeNotSatisfiable { total_size });
    }

    let Some((start_str, end_str)) = spec.split_once('-') else {
        return Err(AppError::RangeNotSatisfiable { total_size });
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix range: bytes=-N
        let suffix: u64 = end_str
            .parse()
            .map_err(|_| AppError::RangeNotSatisfiable { total_size })?;
        if suffix == 0 {
            return Err(AppError::RangeNotSatisfiable { total_size });
        }
        let start = total_size.saturating_sub(suffix);
        let end = total_size - 1;
        return Ok((start, end));
    }

    let start: u64 = start_str
        .parse()
        .map_err(|_| AppError::RangeNotSatisfiable { total_size })?;
    if start >= total_size {
        return Err(AppError::RangeNotSatisfiable { total_size });
    }

    let end = if end_str.is_empty() {
        total_size - 1
    } else {
        let parsed_end: u64 = end_str
            .parse()
            .map_err(|_| AppError::RangeNotSatisfiable { total_size })?;
        parsed_end.min(total_size - 1)
    };

    if start > end {
        return Err(AppError::RangeNotSatisfiable { total_size });
    }

    Ok((start, end))
}

/// Maps media/document file extensions to HTTP Content-Type MIME types.
pub fn mime_for_path(path: &Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "mp4" => "video/mp4",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "m4v" => "video/x-m4v",
        "m4a" => "audio/mp4",
        "ts" => "video/mp2t",
        "pdf" => "application/pdf",
        "vtt" => "text/vtt; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// Streams a validated file using chunked async I/O with full `206 Partial Content` Range support.
pub async fn stream_file_with_range(
    root: &Path,
    path: &Path,
    range_header: Option<&str>,
    content_disposition: Option<String>,
) -> Result<Response<Body>, AppError> {
    let canonical = validate_path_within_root(root, path)?;
    let mut file = tokio::fs::File::open(&canonical).await?;
    let total_size = file.metadata().await?.len();
    let mime = mime_for_path(&canonical);

    if let Some(raw_range) = range_header {
        let (start, end) = parse_range_header(raw_range, total_size)?;
        let length = end - start + 1;

        file.seek(SeekFrom::Start(start)).await?;
        let limited = file.take(length);
        let stream = ReaderStream::with_capacity(limited, STREAM_CHUNK_BYTES);
        let body = Body::from_stream(stream);

        let mut builder = Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(
                header::CONTENT_RANGE,
                format!("bytes {start}-{end}/{total_size}"),
            )
            .header(header::CONTENT_LENGTH, length.to_string())
            .header(header::CONTENT_TYPE, mime);

        if let Some(disp) = content_disposition {
            if let Ok(hv) = HeaderValue::from_str(&disp) {
                builder = builder.header(header::CONTENT_DISPOSITION, hv);
            }
        }

        builder
            .body(body)
            .map_err(|e| AppError::Internal(format!("Falha ao construir resposta Range: {e}")))
    } else {
        let stream = ReaderStream::with_capacity(file, STREAM_CHUNK_BYTES);
        let body = Body::from_stream(stream);

        let mut builder = Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total_size.to_string())
            .header(header::CONTENT_TYPE, mime);

        if let Some(disp) = content_disposition {
            if let Ok(hv) = HeaderValue::from_str(&disp) {
                builder = builder.header(header::CONTENT_DISPOSITION, hv);
            }
        }

        builder
            .body(body)
            .map_err(|e| AppError::Internal(format!("Falha ao construir resposta de streaming: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_valid_and_invalid_ranges() {
        assert_eq!(parse_range_header("bytes=0-0", 1000).unwrap(), (0, 0));
        assert_eq!(parse_range_header("bytes=0-99", 1000).unwrap(), (0, 99));
        assert_eq!(parse_range_header("bytes=500-", 1000).unwrap(), (500, 999));
        assert_eq!(
            parse_range_header("bytes=500-9999", 1000).unwrap(),
            (500, 999)
        );
        assert_eq!(
            parse_range_header("bytes=10-999999", 100).unwrap(),
            (10, 99)
        );
        assert_eq!(parse_range_header("bytes=-200", 1000).unwrap(), (800, 999));
        assert_eq!(parse_range_header("bytes=-2000", 1000).unwrap(), (0, 999));

        // Large files (> 4 GiB) using u64 offsets
        let ten_gib: u64 = 10 * 1024 * 1024 * 1024;
        assert_eq!(
            parse_range_header("bytes=0-", ten_gib).unwrap(),
            (0, ten_gib - 1)
        );
        assert_eq!(
            parse_range_header("bytes=5000000000-", ten_gib).unwrap(),
            (5_000_000_000, ten_gib - 1)
        );

        assert!(matches!(
            parse_range_header("bytes=500-999", 100),
            Err(AppError::RangeNotSatisfiable { total_size: 100 })
        ));
        assert!(matches!(
            parse_range_header("bytes=1000-", 1000),
            Err(AppError::RangeNotSatisfiable { total_size: 1000 })
        ));
        assert!(matches!(
            parse_range_header("bytes=500-100", 1000),
            Err(AppError::RangeNotSatisfiable { total_size: 1000 })
        ));
        assert!(matches!(
            parse_range_header("bytes=-0", 1000),
            Err(AppError::RangeNotSatisfiable { total_size: 1000 })
        ));
        assert!(matches!(
            parse_range_header("bytes=0-10", 0),
            Err(AppError::RangeNotSatisfiable { total_size: 0 })
        ));
    }

    #[test]
    fn blocks_path_traversal_and_symlink_escapes() {
        let root = TempDir::new().unwrap();
        let outside = TempDir::new().unwrap();

        let valid_file = root.path().join("curso/aula.mp4");
        fs::create_dir_all(valid_file.parent().unwrap()).unwrap();
        fs::write(&valid_file, b"video").unwrap();

        let outside_file = outside.path().join("segredo.txt");
        fs::write(&outside_file, b"secret").unwrap();

        assert!(validate_path_within_root(root.path(), &valid_file).is_ok());

        // Traversal via ..
        let traversal = root.path().join("curso/../curso/aula.mp4");
        assert!(matches!(
            validate_path_within_root(root.path(), &traversal),
            Err(AppError::Forbidden(_))
        ));

        // Symlink escaping root
        #[cfg(unix)]
        {
            let link_path = root.path().join("escape.mp4");
            std::os::unix::fs::symlink(&outside_file, &link_path).unwrap();
            assert!(matches!(
                validate_path_within_root(root.path(), &link_path),
                Err(AppError::Forbidden(_))
            ));
        }
    }
}
