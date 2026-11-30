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

        Self {
            bind_addr: get_var("SABIA_BIND_ADDR", "0.0.0.0:8080"),
            courses_dir: PathBuf::from(get_var("COURSES_DIR", "/courses")),
            data_dir: PathBuf::from(get_var("DATA_DIR", "/app/data")),
            web_dir: PathBuf::from(get_var("WEB_DIR", "./web")),
        }
    }

    /// Path to the persistent SQLite database file inside `data_dir`.
    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("sabia-lab.db")
    }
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
    fn db_path_joins_sabia_lab_db() {
        let cfg = Config {
            bind_addr: "0.0.0.0:8080".into(),
            courses_dir: PathBuf::from("/courses"),
            data_dir: PathBuf::from("/app/data"),
            web_dir: PathBuf::from("./web"),
        };
        assert_eq!(cfg.db_path(), PathBuf::from("/app/data/sabia-lab.db"));
    }
}
