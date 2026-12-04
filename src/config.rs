use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Runtime configuration loaded from environment variables (with optional `.env` fallback).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub bind_addr: String,
    pub courses_dir: PathBuf,
    pub data_dir: PathBuf,
    pub web_dir: PathBuf,
    pub transcode_cache_max_mb: u64,
    pub transcode_threads: u8,
}

impl Config {
    /// Load configuration from process environment variables, falling back to `.env` in the
    /// current working directory and finally sensible defaults.
    pub fn from_env() -> Self {
        let dotenv = load_dotenv_file(Path::new(".env"));

        let get_var = |key: &str, default: &str| -> String {
            if let Ok(val) = std::env::var(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
            if let Some(val) = dotenv.get(key) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
            default.to_string()
        };

        let transcode_cache_max_mb =
            parse_transcode_cache_mb(&get_var("SABIA_TRANSCODE_CACHE_MB", "1024"));
        let transcode_threads =
            parse_transcode_threads(&get_var("SABIA_TRANSCODE_THREADS", "2"));

        Self {
            bind_addr: get_var("SABIA_BIND_ADDR", "0.0.0.0:8080"),
            courses_dir: PathBuf::from(get_var("COURSES_DIR", "/courses")),
            data_dir: PathBuf::from(get_var("DATA_DIR", "/app/data")),
            web_dir: PathBuf::from(get_var("WEB_DIR", "./web")),
            transcode_cache_max_mb,
            transcode_threads,
        }
    }

    /// Path to the persistent SQLite database file inside `data_dir`.
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("sabia-lab.db")
    }

    /// Path to the persistent on-demand transcoding cache inside `data_dir`.
    pub fn transcode_cache_dir(&self) -> PathBuf {
        self.data_dir.join("transcode_cache")
    }
}

fn parse_transcode_cache_mb(raw: &str) -> u64 {
    raw.trim().parse::<u64>().unwrap_or(1024)
}

fn parse_transcode_threads(raw: &str) -> u8 {
    raw.trim().parse::<u8>().unwrap_or(2).clamp(1, 8)
}

fn load_dotenv_file(path: &Path) -> HashMap<String, String> {
    let Ok(content) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    parse_dotenv(&content)
}

fn parse_dotenv(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line).trim();
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let mut val = value.trim().to_string();
        if (val.starts_with('"') && val.ends_with('"') && val.len() >= 2)
            || (val.starts_with('\'') && val.ends_with('\'') && val.len() >= 2)
        {
            val = val[1..val.len() - 1].to_string();
        }
        map.insert(key.to_string(), val);
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_dotenv_lines_cleanly() {
        let raw = r#"
# Comentário
SABIA_BIND_ADDR=127.0.0.1:9090
export COURSES_DIR="/mnt/cursos"
DATA_DIR='./data'
EMPTY=
INVALID_LINE
"#;
        let parsed = parse_dotenv(raw);
        assert_eq!(
            parsed.get("SABIA_BIND_ADDR").map(String::as_str),
            Some("127.0.0.1:9090")
        );
        assert_eq!(
            parsed.get("COURSES_DIR").map(String::as_str),
            Some("/mnt/cursos")
        );
        assert_eq!(parsed.get("DATA_DIR").map(String::as_str), Some("./data"));
        assert_eq!(parsed.get("EMPTY").map(String::as_str), Some(""));
        assert!(!parsed.contains_key("INVALID_LINE"));
    }

    #[test]
    fn db_path_and_transcode_cache_dir_join_data_dir() {
        let cfg = Config {
            bind_addr: "0.0.0.0:8080".into(),
            courses_dir: PathBuf::from("/courses"),
            data_dir: PathBuf::from("/app/data"),
            web_dir: PathBuf::from("./web"),
            transcode_cache_max_mb: 1024,
            transcode_threads: 2,
        };
        assert_eq!(cfg.db_path(), PathBuf::from("/app/data/sabia-lab.db"));
        assert_eq!(
            cfg.transcode_cache_dir(),
            PathBuf::from("/app/data/transcode_cache")
        );
    }

    #[test]
    fn parses_transcode_settings_with_clamping_and_fallbacks() {
        assert_eq!(parse_transcode_cache_mb("2048"), 2048);
        assert_eq!(parse_transcode_cache_mb("invalid"), 1024);
        assert_eq!(parse_transcode_threads("0"), 1);
        assert_eq!(parse_transcode_threads("4"), 4);
        assert_eq!(parse_transcode_threads("99"), 8);
        assert_eq!(parse_transcode_threads("bad"), 2);
    }
}
