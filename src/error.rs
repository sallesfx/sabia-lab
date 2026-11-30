use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use thiserror::Error;

/// Unified application error type mapped cleanly to HTTP responses.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("{0}")]
    NotFound(String),

    #[error("{0}")]
    BadRequest(String),

    #[error("{0}")]
    Forbidden(String),

    #[error("Intervalo de bytes inválido (tamanho total: {total_size})")]
    RangeNotSatisfiable { total_size: u64 },

    #[error("Erro no banco de dados: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("Erro de entrada/saída: {0}")]
    Io(#[from] std::io::Error),

    #[error("Erro interno: {0}")]
    Internal(String),
}

#[derive(Serialize)]
struct ErrorBody {
    error: String,
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            AppError::RangeNotSatisfiable { total_size } => {
                let mut res = (StatusCode::RANGE_NOT_SATISFIABLE, "").into_response();
                if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
                    res.headers_mut().insert(header::CONTENT_RANGE, val);
                }
                res
            }
            AppError::NotFound(msg) => (
                StatusCode::NOT_FOUND,
                Json(ErrorBody { error: msg }),
            )
                .into_response(),
            AppError::BadRequest(msg) => (
                StatusCode::BAD_REQUEST,
                Json(ErrorBody { error: msg }),
            )
                .into_response(),
            AppError::Forbidden(msg) => (
                StatusCode::FORBIDDEN,
                Json(ErrorBody { error: msg }),
            )
                .into_response(),
            AppError::Database(err) => {
                tracing::error!(error = %err, "SQLite error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorBody {
                        error: "Erro interno ao acessar o banco de dados.".to_string(),
                    }),
                )
                    .into_response()
            }
            AppError::Io(err) => {
                tracing::error!(error = %err, "I/O error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorBody {
                        error: "Erro de leitura ou acesso ao arquivo solicitado.".to_string(),
                    }),
                )
                    .into_response()
            }
            AppError::Internal(msg) => {
                tracing::error!(error = %msg, "Internal application error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(ErrorBody { error: msg }),
                )
                    .into_response()
            }
        }
    }
}
