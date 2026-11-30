pub mod natural_sort;
pub mod subtitles;

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::AppError;
use crate::models::utc_now_iso8601;
use natural_sort::natural_cmp;

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mkv", "webm", "mov", "m4v"];
const SUBTITLE_EXTENSIONS: &[&str] = &["vtt", "srt"];
const MATERIAL_EXTENSIONS: &[&str] = &["pdf"];

#[derive(Debug, Clone)]
pub struct ScannedSubtitle {
    pub id: String,
    pub label: String,
    pub lang: String,
    pub format: String,
    pub default: bool,
    pub file_path: PathBuf,
    pub relative_path: String,
}

#[derive(Debug, Clone)]
pub struct ScannedMaterial {
    pub id: String,
    pub title: String,
    pub filename: String,
    pub scope: String, // "lesson" | "module" | "course"
    pub size_bytes: u64,
    pub file_path: PathBuf,
    pub relative_path: String,
}

#[derive(Debug, Clone)]
pub struct ScannedLesson {
    pub id: String,
    pub course_id: String,
    pub module_id: String,
    pub title: String,
    pub filename: String,
    pub relative_path: String,
    pub order: usize,
    pub size_bytes: u64,
    pub file_path: PathBuf,
    pub subtitles: Vec<ScannedSubtitle>,
    pub materials: Vec<ScannedMaterial>,
    pub prev_lesson_id: Option<String>,
    pub next_lesson_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ScannedModule {
    pub id: String,
    pub course_id: String,
    pub title: String,
    pub relative_path: String,
    pub order: usize,
    pub lessons: Vec<ScannedLesson>,
}

#[derive(Debug, Clone)]
pub struct ScannedCourse {
    pub id: String,
    pub title: String,
    pub relative_path: String,
    pub total_size_bytes: u64,
    pub lesson_count: usize,
    pub modules: Vec<ScannedModule>,
    pub course_materials: Vec<ScannedMaterial>,
}

#[derive(Debug, Clone)]
pub struct LibraryIndex {
    pub courses_dir: PathBuf,
    pub courses_dir_exists: bool,
    pub scanned_at: String,
    pub total_size_bytes: u64,
    pub courses: Vec<ScannedCourse>,
    pub courses_by_id: HashMap<String, usize>,
    pub lessons_by_id: HashMap<String, ScannedLesson>,
    pub subtitles_by_id: HashMap<String, ScannedSubtitle>,
    pub materials_by_id: HashMap<String, ScannedMaterial>,
}

impl LibraryIndex {
    pub fn empty(courses_dir: &Path, exists: bool) -> Self {
        Self {
            courses_dir: courses_dir.to_path_buf(),
            courses_dir_exists: exists,
            scanned_at: utc_now_iso8601(),
            total_size_bytes: 0,
            courses: Vec::new(),
            courses_by_id: HashMap::new(),
            lessons_by_id: HashMap::new(),
            subtitles_by_id: HashMap::new(),
            materials_by_id: HashMap::new(),
        }
    }

    pub fn course_by_id(&self, course_id: &str) -> Option<&ScannedCourse> {
        self.courses_by_id
            .get(course_id)
            .and_then(|&idx| self.courses.get(idx))
    }
}

#[derive(Debug, Clone)]
struct FileEntry {
    path: PathBuf,
    rel_path: String,
    filename: String,
    stem: String,
    ext: String,
    size_bytes: u64,
    parent_rel: String,
}

#[derive(Default)]
struct DirBucket {
    videos: Vec<FileEntry>,
    subtitles: Vec<FileEntry>,
    pdfs: Vec<FileEntry>,
}

/// Generates a deterministic 24-hex-char identifier from entity kind and normalized relative path.
pub fn deterministic_id(kind: &str, normalized_rel_path: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(kind.as_bytes());
    hasher.update(b":");
    hasher.update(normalized_rel_path.as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..24].to_string()
}

/// Scans `courses_dir` in strict read-only mode and returns an indexed library snapshot.
pub fn scan_courses(courses_dir: &Path) -> Result<LibraryIndex, AppError> {
    if !courses_dir.exists() || !courses_dir.is_dir() {
        return Ok(LibraryIndex::empty(courses_dir, false));
    }

    let canonical_root = fs::canonicalize(courses_dir)?;
    let mut index = LibraryIndex::empty(courses_dir, true);

    let mut course_dirs = read_sorted_entries(&canonical_root, &canonical_root)?;
    course_dirs.retain(|e| e.is_dir);

    for course_entry in course_dirs {
        if let Some(course) = scan_single_course(&canonical_root, &course_entry.path, &course_entry.name, &mut index)? {
            let idx = index.courses.len();
            index.total_size_bytes += course.total_size_bytes;
            index.courses_by_id.insert(course.id.clone(), idx);
            index.courses.push(course);
        }
    }

    index.scanned_at = utc_now_iso8601();
    Ok(index)
}

fn scan_single_course(
    canonical_root: &Path,
    course_path: &Path,
    course_name: &str,
    index: &mut LibraryIndex,
) -> Result<Option<ScannedCourse>, AppError> {
    let course_rel = normalize_rel_path(course_path, canonical_root)?;
    let course_id = deterministic_id("course", &course_rel);

    let entries = read_sorted_entries(course_path, canonical_root)?;
    let mut root_bucket = DirBucket::default();
    let mut subdirs = Vec::new();

    for entry in entries {
        if entry.is_dir {
            subdirs.push(entry);
        } else if let Some(fe) = classify_file(&entry.path, canonical_root)? {
            push_to_bucket(&mut root_bucket, fe);
        }
    }

    // Collect course-level PDFs: directly in course root + PDFs in non-video subdirectories.
    let mut course_pdf_entries: Vec<FileEntry> = root_bucket.pdfs.clone();
    let mut module_candidates: Vec<(String, PathBuf, Vec<FileEntry>, Vec<FileEntry>, HashMap<String, Vec<FileEntry>>)> =
        Vec::new();

    for subdir in subdirs {
        let mut videos = Vec::new();
        let mut pdfs = Vec::new();
        let mut subs_by_dir: HashMap<String, Vec<FileEntry>> = HashMap::new();
        let mut visited_dirs = HashSet::new();

        collect_subtree(
            canonical_root,
            &subdir.path,
            &mut visited_dirs,
            &mut videos,
            &mut pdfs,
            &mut subs_by_dir,
        )?;

        if videos.is_empty() {
            // Folder has no videos (e.g., "Materiais/", "Slides/") -> elevate PDFs to course scope.
            course_pdf_entries.extend(pdfs);
        } else {
            module_candidates.push((subdir.name, subdir.path, videos, pdfs, subs_by_dir));
        }
    }

    if root_bucket.videos.is_empty() && module_candidates.is_empty() {
        return Ok(None);
    }

    let mut course_materials: Vec<ScannedMaterial> = Vec::with_capacity(course_pdf_entries.len());
    let mut course_bytes: u64 = 0;

    for pdf in &course_pdf_entries {
        let mat = make_material(pdf, "course");
        course_bytes += pdf.size_bytes;
        index
            .materials_by_id
            .entry(mat.id.clone())
            .or_insert_with(|| mat.clone());
        course_materials.push(mat);
    }

    let mut modules: Vec<ScannedModule> = Vec::new();
    let mut module_order = 0usize;

    // Default module for videos placed directly inside the course folder.
    if !root_bucket.videos.is_empty() {
        let mod_rel = format!("{course_rel}/__root_module__");
        let module_id = deterministic_id("module", &mod_rel);

        let mut subs_map: HashMap<String, Vec<FileEntry>> = HashMap::new();
        for sub in &root_bucket.subtitles {
            subs_map
                .entry(sub.parent_rel.clone())
                .or_default()
                .push(sub.clone());
        }

        // PDFs in course root can also match a specific root lesson, while all course PDFs remain available.
        let mut pdfs_by_dir: HashMap<String, Vec<FileEntry>> = HashMap::new();
        for pdf in &root_bucket.pdfs {
            pdfs_by_dir
                .entry(pdf.parent_rel.clone())
                .or_default()
                .push(pdf.clone());
        }

        let lessons = build_module_lessons(
            &course_id,
            &module_id,
            &root_bucket.videos,
            &subs_map,
            &pdfs_map_to_slice(&pdfs_by_dir),
            &[],
            &course_materials,
            index,
            &mut course_bytes,
        );

        modules.push(ScannedModule {
            id: module_id,
            course_id: course_id.clone(),
            title: "Módulo Principal".to_string(),
            relative_path: course_rel.clone(),
            order: module_order,
            lessons,
        });
        module_order += 1;
    }

    // Subfolder modules.
    for (mod_name, mod_path, videos, pdfs, subs_by_dir) in module_candidates {
        let mod_rel = normalize_rel_path(&mod_path, canonical_root)?;
        let module_id = deterministic_id("module", &mod_rel);

        for pdf in &pdfs {
            course_bytes += pdf.size_bytes;
        }

        let lessons = build_module_lessons(
            &course_id,
            &module_id,
            &videos,
            &subs_by_dir,
            &pdfs,
            &pdfs,
            &course_materials,
            index,
            &mut course_bytes,
        );

        modules.push(ScannedModule {
            id: module_id,
            course_id: course_id.clone(),
            title: mod_name,
            relative_path: mod_rel,
            order: module_order,
            lessons,
        });
        module_order += 1;
    }

    // Flatten lesson IDs in curriculum order to compute prev/next links across modules.
    let ordered_ids: Vec<String> = modules
        .iter()
        .flat_map(|m| m.lessons.iter().map(|l| l.id.clone()))
        .collect();
    let total_lessons = ordered_ids.len();

    let mut global_idx = 0usize;
    for module in &mut modules {
        for lesson in &mut module.lessons {
            lesson.prev_lesson_id = if global_idx > 0 {
                ordered_ids.get(global_idx - 1).cloned()
            } else {
                None
            };
            lesson.next_lesson_id = ordered_ids.get(global_idx + 1).cloned();
            index
                .lessons_by_id
                .insert(lesson.id.clone(), lesson.clone());
            global_idx += 1;
        }
    }

    Ok(Some(ScannedCourse {
        id: course_id,
        title: course_name.to_string(),
        relative_path: course_rel,
        total_size_bytes: course_bytes,
        lesson_count: total_lessons,
        modules,
        course_materials,
    }))
}

fn pdfs_map_to_slice(map: &HashMap<String, Vec<FileEntry>>) -> Vec<FileEntry> {
    map.values().flatten().cloned().collect()
}

#[allow(clippy::too_many_arguments)]
fn build_module_lessons(
    course_id: &str,
    module_id: &str,
    videos: &[FileEntry],
    subs_by_dir: &HashMap<String, Vec<FileEntry>>,
    candidate_lesson_pdfs: &[FileEntry],
    all_module_pdfs: &[FileEntry],
    course_materials: &[ScannedMaterial],
    index: &mut LibraryIndex,
    course_bytes: &mut u64,
) -> Vec<ScannedLesson> {
    // Identify which PDFs in this module specifically belong to a lesson.
    let mut lesson_matched_pdf_ids: HashSet<String> = HashSet::new();
    let mut per_lesson_pdfs: Vec<Vec<ScannedMaterial>> = Vec::with_capacity(videos.len());

    for video in videos {
        let mut matched = Vec::new();
        for pdf in candidate_lesson_pdfs {
            if pdf.parent_rel == video.parent_rel && matches_lesson_material(&video.stem, &pdf.stem)
            {
                let mat = make_material(pdf, "lesson");
                lesson_matched_pdf_ids.insert(mat.id.clone());
                index
                    .materials_by_id
                    .entry(mat.id.clone())
                    .or_insert_with(|| mat.clone());
                matched.push(mat);
            }
        }
        per_lesson_pdfs.push(matched);
    }

    // Module-wide PDFs are PDFs inside the module not exclusively bound to a specific lesson.
    let mut module_wide_materials = Vec::new();
    for pdf in all_module_pdfs {
        let id = deterministic_id("material", &pdf.rel_path);
        if !lesson_matched_pdf_ids.contains(&id) {
            let mat = make_material(pdf, "module");
            index
                .materials_by_id
                .entry(mat.id.clone())
                .or_insert_with(|| mat.clone());
            module_wide_materials.push(mat);
        }
    }

    let mut lessons = Vec::with_capacity(videos.len());
    for (idx, video) in videos.iter().enumerate() {
        *course_bytes += video.size_bytes;

        let lesson_id = deterministic_id("lesson", &video.rel_path);
        let dir_subs = subs_by_dir
            .get(&video.parent_rel)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let subtitles = match_subtitles_for_video(video, dir_subs);
        for sub in &subtitles {
            if let Some(sub_file) = dir_subs.iter().find(|s| s.rel_path == sub.relative_path) {
                *course_bytes += sub_file.size_bytes;
            }
            index
                .subtitles_by_id
                .entry(sub.id.clone())
                .or_insert_with(|| sub.clone());
        }

        // Assemble deduplicated lesson -> module -> course materials.
        let mut materials = Vec::new();
        let mut seen_ids = HashSet::new();
        for mat in per_lesson_pdfs[idx]
            .iter()
            .chain(module_wide_materials.iter())
            .chain(course_materials.iter())
        {
            if seen_ids.insert(mat.id.clone()) {
                materials.push(mat.clone());
            }
        }

        lessons.push(ScannedLesson {
            id: lesson_id,
            course_id: course_id.to_string(),
            module_id: module_id.to_string(),
            title: clean_display_title(&video.stem),
            filename: video.filename.clone(),
            relative_path: video.rel_path.clone(),
            order: idx,
            size_bytes: video.size_bytes,
            file_path: video.path.clone(),
            subtitles,
            materials,
            prev_lesson_id: None,
            next_lesson_id: None,
        });
    }

    lessons
}

fn collect_subtree(
    canonical_root: &Path,
    dir: &Path,
    visited_dirs: &mut HashSet<PathBuf>,
    videos: &mut Vec<FileEntry>,
    pdfs: &mut Vec<FileEntry>,
    subs_by_dir: &mut HashMap<String, Vec<FileEntry>>,
) -> Result<(), AppError> {
    let canonical_dir = fs::canonicalize(dir)?;
    if !canonical_dir.starts_with(canonical_root) || !visited_dirs.insert(canonical_dir) {
        return Ok(());
    }

    let entries = read_sorted_entries(dir, canonical_root)?;
    let mut subdirs = Vec::new();

    for entry in entries {
        if entry.is_dir {
            subdirs.push(entry.path);
        } else if let Some(fe) = classify_file(&entry.path, canonical_root)? {
            let ext = fe.ext.as_str();
            if VIDEO_EXTENSIONS.contains(&ext) {
                videos.push(fe);
            } else if SUBTITLE_EXTENSIONS.contains(&ext) {
                subs_by_dir
                    .entry(fe.parent_rel.clone())
                    .or_default()
                    .push(fe);
            } else if MATERIAL_EXTENSIONS.contains(&ext) {
                pdfs.push(fe);
            }
        }
    }

    for subdir in subdirs {
        collect_subtree(
            canonical_root,
            &subdir,
            visited_dirs,
            videos,
            pdfs,
            subs_by_dir,
        )?;
    }

    Ok(())
}

struct DirEntryInfo {
    name: String,
    path: PathBuf,
    is_dir: bool,
}

fn read_sorted_entries(dir: &Path, canonical_root: &Path) -> Result<Vec<DirEntryInfo>, AppError> {
    let mut entries = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        let Ok(canonical) = fs::canonicalize(&path) else {
            continue;
        };
        if !canonical.starts_with(canonical_root) {
            continue;
        }
        let Ok(meta) = fs::metadata(&canonical) else {
            continue;
        };
        entries.push(DirEntryInfo {
            name,
            path: canonical,
            is_dir: meta.is_dir(),
        });
    }

    entries.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    Ok(entries)
}

fn classify_file(path: &Path, canonical_root: &Path) -> Result<Option<FileEntry>, AppError> {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return Ok(None);
    };
    let ext_lower = ext.to_ascii_lowercase();
    if !VIDEO_EXTENSIONS.contains(&ext_lower.as_str())
        && !SUBTITLE_EXTENSIONS.contains(&ext_lower.as_str())
        && !MATERIAL_EXTENSIONS.contains(&ext_lower.as_str())
    {
        return Ok(None);
    }

    let meta = fs::metadata(path)?;
    if !meta.is_file() {
        return Ok(None);
    }

    let filename = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| filename.clone());
    let rel_path = normalize_rel_path(path, canonical_root)?;
    let parent_rel = path
        .parent()
        .and_then(|p| normalize_rel_path(p, canonical_root).ok())
        .unwrap_or_default();

    Ok(Some(FileEntry {
        path: path.to_path_buf(),
        rel_path,
        filename,
        stem,
        ext: ext_lower,
        size_bytes: meta.len(),
        parent_rel,
    }))
}

fn push_to_bucket(bucket: &mut DirBucket, fe: FileEntry) {
    let ext = fe.ext.as_str();
    if VIDEO_EXTENSIONS.contains(&ext) {
        bucket.videos.push(fe);
    } else if SUBTITLE_EXTENSIONS.contains(&ext) {
        bucket.subtitles.push(fe);
    } else if MATERIAL_EXTENSIONS.contains(&ext) {
        bucket.pdfs.push(fe);
    }
}

fn normalize_rel_path(path: &Path, root: &Path) -> Result<String, AppError> {
    let rel = path
        .strip_prefix(root)
        .map_err(|_| AppError::Forbidden("Acesso fora da pasta de cursos.".to_string()))?;
    let parts: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    Ok(parts.join("/"))
}

fn clean_display_title(stem: &str) -> String {
    stem.trim().to_string()
}

fn matches_lesson_material(video_stem: &str, pdf_stem: &str) -> bool {
    let v = video_stem.to_lowercase();
    let p = pdf_stem.to_lowercase();
    if p == v {
        return true;
    }
    if let Some(rest) = p.strip_prefix(&v) {
        return rest.starts_with(' ')
            || rest.starts_with('-')
            || rest.starts_with('_')
            || rest.starts_with('.');
    }
    false
}

fn match_subtitles_for_video(video: &FileEntry, dir_subs: &[FileEntry]) -> Vec<ScannedSubtitle> {
    let v_stem = video.stem.to_lowercase();
    let mut by_lang: HashMap<String, ScannedSubtitle> = HashMap::new();

    for sub in dir_subs {
        let s_stem = sub.stem.to_lowercase();
        let lang_raw = if s_stem == v_stem {
            "pt-BR".to_string()
        } else if let Some(suffix) = s_stem.strip_prefix(&format!("{v_stem}.")) {
            let trimmed = suffix.trim();
            if trimmed.is_empty() {
                "pt-BR".to_string()
            } else {
                trimmed.to_string()
            }
        } else {
            continue;
        };

        let (lang, label) = format_language_tag(&lang_raw);
        let key = lang.to_lowercase();
        let candidate = ScannedSubtitle {
            id: deterministic_id("subtitle", &sub.rel_path),
            label,
            lang,
            format: sub.ext.clone(),
            default: false,
            file_path: sub.path.clone(),
            relative_path: sub.rel_path.clone(),
        };

        match by_lang.get(&key) {
            Some(existing) if existing.format == "vtt" && candidate.format != "vtt" => {}
            _ => {
                by_lang.insert(key, candidate);
            }
        }
    }

    let mut tracks: Vec<ScannedSubtitle> = by_lang.into_values().collect();
    tracks.sort_by(|a, b| natural_cmp(&a.label, &b.label));

    if let Some(pt_idx) = tracks
        .iter()
        .position(|t| t.lang.to_ascii_lowercase().starts_with("pt"))
    {
        tracks[pt_idx].default = true;
    } else if let Some(first) = tracks.first_mut() {
        first.default = true;
    }

    tracks
}

fn format_language_tag(raw: &str) -> (String, String) {
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "pt" | "pt-br" | "pt_br" | "por" => ("pt-BR".to_string(), "PT-BR".to_string()),
        "en" | "en-us" | "en_us" | "eng" => ("en".to_string(), "EN".to_string()),
        "es" | "es-es" | "spa" => ("es".to_string(), "ES".to_string()),
        other => (other.to_string(), other.to_ascii_uppercase()),
    }
}

fn make_material(pdf: &FileEntry, scope: &str) -> ScannedMaterial {
    ScannedMaterial {
        id: deterministic_id("material", &pdf.rel_path),
        title: clean_display_title(&pdf.stem),
        filename: pdf.filename.clone(),
        scope: scope.to_string(),
        size_bytes: pdf.size_bytes,
        file_path: pdf.path.clone(),
        relative_path: pdf.rel_path.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn touch_file(path: &Path, content: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, content).unwrap();
    }

    #[test]
    fn scans_courses_modules_lessons_subtitles_and_pdfs_naturally() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();

        // Course 1 with root video, module 02, module 10, and a Materials-only dir
        let c1 = root.join("01 - Rust Prático");
        touch_file(&c1.join("00 - Boas Vindas.mp4"), b"video0");
        touch_file(&c1.join("00 - Boas Vindas.srt"), b"1\n00:00:00,000 --> 00:00:01,000\nOi\n");
        touch_file(&c1.join("Plano_de_Estudos.pdf"), b"%PDF-1.4");
        touch_file(&c1.join("Materiais/Guia_Geral.pdf"), b"%PDF-1.4-guide");

        touch_file(&c1.join("02 - Fundamentos/01 - Ownership.mp4"), b"v1");
        touch_file(&c1.join("02 - Fundamentos/01 - Ownership.pt-BR.srt"), b"srt");
        touch_file(&c1.join("02 - Fundamentos/01 - Ownership.pt-BR.vtt"), b"WEBVTT\n\n");
        touch_file(&c1.join("02 - Fundamentos/01 - Ownership.en.srt"), b"en");
        touch_file(&c1.join("02 - Fundamentos/01 - Ownership - Slides.pdf"), b"%PDF-lesson");
        touch_file(&c1.join("02 - Fundamentos/10 - Lifetimes.mkv"), b"v10");
        touch_file(&c1.join("02 - Fundamentos/02 - Borrowing.webm"), b"v2");
        touch_file(&c1.join("02 - Fundamentos/Resumo_Modulo.pdf"), b"%PDF-mod");

        touch_file(&c1.join("10 - Assincrono/01 - Tokio.mov"), b"vtokio");

        // Folder without any videos should be ignored as a course
        touch_file(&root.join("99 - Apenas Docs/readme.txt"), b"ignore");
        touch_file(&root.join("99 - Apenas Docs/manual.pdf"), b"%PDF");

        // Hidden folder should be ignored
        touch_file(&root.join(".hidden_course/01.mp4"), b"hidden");

        let index = scan_courses(root).unwrap();
        assert!(index.courses_dir_exists);
        assert_eq!(index.courses.len(), 1);

        let course = &index.courses[0];
        assert_eq!(course.title, "01 - Rust Prático");
        assert_eq!(course.lesson_count, 5);
        assert_eq!(course.modules.len(), 3);
        assert_eq!(course.modules[0].title, "Módulo Principal");
        assert_eq!(course.modules[1].title, "02 - Fundamentos");
        assert_eq!(course.modules[2].title, "10 - Assincrono");

        // Check natural order inside module 02: 01 -> 02 -> 10
        let mod2_titles: Vec<&str> = course.modules[1]
            .lessons
            .iter()
            .map(|l| l.title.as_str())
            .collect();
        assert_eq!(
            mod2_titles,
            vec!["01 - Ownership", "02 - Borrowing", "10 - Lifetimes"]
        );

        // Check subtitle preference (.vtt over .srt for pt-BR) and default flag
        let ownership = &course.modules[1].lessons[0];
        assert_eq!(ownership.subtitles.len(), 2);
        let pt_sub = ownership
            .subtitles
            .iter()
            .find(|s| s.lang == "pt-BR")
            .unwrap();
        assert_eq!(pt_sub.format, "vtt");
        assert!(pt_sub.default);

        // Check material scopes on Ownership lesson (lesson + module + 2 course PDFs)
        assert_eq!(ownership.materials.len(), 4);
        assert!(ownership
            .materials
            .iter()
            .any(|m| m.scope == "lesson" && m.filename == "01 - Ownership - Slides.pdf"));
        assert!(ownership
            .materials
            .iter()
            .any(|m| m.scope == "module" && m.filename == "Resumo_Modulo.pdf"));
        assert!(ownership
            .materials
            .iter()
            .any(|m| m.scope == "course" && m.filename == "Guia_Geral.pdf"));

        // Check cross-module prev/next links
        let welcome = &course.modules[0].lessons[0];
        assert_eq!(welcome.prev_lesson_id, None);
        assert_eq!(welcome.next_lesson_id.as_deref(), Some(ownership.id.as_str()));
        assert_eq!(ownership.prev_lesson_id.as_deref(), Some(welcome.id.as_str()));

        let last = &course.modules[2].lessons[0];
        assert_eq!(last.next_lesson_id, None);

        // Rescanning produces identical deterministic IDs
        let index2 = scan_courses(root).unwrap();
        assert_eq!(index2.courses[0].id, course.id);
        assert_eq!(index2.courses[0].modules[1].lessons[0].id, ownership.id);
    }

    #[test]
    fn missing_courses_dir_returns_empty_index() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("nao-existe");
        let index = scan_courses(&missing).unwrap();
        assert!(!index.courses_dir_exists);
        assert!(index.courses.is_empty());
    }
}
