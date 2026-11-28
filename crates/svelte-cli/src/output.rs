//! Safe filesystem output for generated compiler artifacts.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use svelte_ast::{CompileError, GeneratedOutput};

const DEFAULT_CSS_PATH: &str = "component.css";

/// Write generated files and optional CSS below `output_dir`.
///
/// Source maps are written beside their generated files as `<relative_path>.map`.
/// The returned paths contain each generated file followed by the optional CSS
/// file, in manifest order; source-map sidecars are not separate manifest entries.
pub fn write_output(
    output: &GeneratedOutput,
    output_dir: &Path,
) -> Result<Vec<PathBuf>, CompileError> {
    write_output_with_css_path(output, output_dir, DEFAULT_CSS_PATH)
}

/// Write generated files and optional CSS, using `css_relative_path` for CSS.
///
/// All manifest paths and filesystem destinations are validated before any
/// generated contents are written. Existing symlinks or junctions that resolve
/// outside the canonical output root are rejected.
pub fn write_output_with_css_path(
    output: &GeneratedOutput,
    output_dir: &Path,
    css_relative_path: &str,
) -> Result<Vec<PathBuf>, CompileError> {
    let manifest = build_manifest(output, css_relative_path)?;
    let root = prepare_output_root(output_dir)?;

    // Resolve every existing ancestor and destination before creating output
    // directories or writing any contents. This also catches aliases such as
    // two paths that pass through the same in-root symlink.
    let mut destinations = Vec::with_capacity(manifest.entries.len());
    for entry in &manifest.entries {
        destinations.push(resolve_destination(&root, &entry.relative_path)?);
    }
    validate_layout(
        destinations
            .iter()
            .map(|destination| (destination.as_path(), destination.to_string_lossy())),
    )?;

    // Create every parent first so a directory-creation failure cannot leave a
    // partially written set of generated contents.
    for destination in &destinations {
        let parent = destination.parent().ok_or_else(|| {
            CompileError::new(format!(
                "output destination `{}` has no parent directory",
                destination.display()
            ))
        })?;
        fs::create_dir_all(parent)
            .map_err(|error| io_error("create output directory", parent, error))?;
    }

    for (entry, destination) in manifest.entries.iter().zip(&destinations) {
        fs::write(destination, entry.contents)
            .map_err(|error| io_error("write generated output", destination, error))?;
    }

    Ok(manifest
        .returned_paths
        .into_iter()
        .map(|relative| output_dir.join(relative))
        .collect())
}

struct ManifestEntry<'a> {
    relative_path: PathBuf,
    contents: &'a str,
}

struct Manifest<'a> {
    entries: Vec<ManifestEntry<'a>>,
    returned_paths: Vec<PathBuf>,
}

fn build_manifest<'a>(
    output: &'a GeneratedOutput,
    css_relative_path: &str,
) -> Result<Manifest<'a>, CompileError> {
    let css_relative_path = validate_relative_path(css_relative_path, "CSS output")?;
    let mut entries = Vec::with_capacity(output.files.len() * 2 + 1);
    let mut returned_paths = Vec::with_capacity(output.files.len() + 1);

    for file in &output.files {
        let relative_path = validate_relative_path(&file.relative_path, "generated output")?;
        entries.push(ManifestEntry {
            relative_path: relative_path.clone(),
            contents: &file.contents,
        });
        returned_paths.push(relative_path.clone());

        if let Some(source_map) = &file.source_map {
            let mut map_path = relative_path.as_os_str().to_owned();
            map_path.push(".map");
            entries.push(ManifestEntry {
                relative_path: PathBuf::from(map_path),
                contents: source_map,
            });
        }
    }

    if let Some(css) = &output.css {
        entries.push(ManifestEntry {
            relative_path: css_relative_path.clone(),
            contents: css,
        });
        returned_paths.push(css_relative_path);
    }

    validate_layout(entries.iter().map(|entry| {
        (
            entry.relative_path.as_path(),
            entry.relative_path.to_string_lossy(),
        )
    }))?;

    Ok(Manifest {
        entries,
        returned_paths,
    })
}

fn validate_relative_path(raw: &str, kind: &str) -> Result<PathBuf, CompileError> {
    let path = Path::new(raw);
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(CompileError::new(format!("unsafe {kind} path `{raw}`")));
            }
        }
    }

    if normalized.as_os_str().is_empty() {
        return Err(CompileError::new(format!(
            "unsafe {kind} path `{raw}`: path is empty"
        )));
    }

    Ok(normalized)
}

/// Check exact duplicates and file/directory prefix conflicts independent of
/// manifest order. Windows keys are case-insensitive, matching its ordinary
/// filesystem semantics.
fn validate_layout<'a, T: std::fmt::Display + Clone>(
    entries: impl IntoIterator<Item = (&'a Path, T)>,
) -> Result<(), CompileError> {
    let mut files: HashMap<Vec<String>, T> = HashMap::new();
    let mut directories: HashMap<Vec<String>, T> = HashMap::new();

    for (path, label) in entries {
        let key = path_key(path);

        if files.contains_key(&key) {
            return Err(CompileError::new(format!(
                "duplicate output path `{label}`"
            )));
        }
        if directories.contains_key(&key) {
            return Err(CompileError::new(format!(
                "output path conflict for `{label}`: a file cannot also be a directory"
            )));
        }

        for length in 1..key.len() {
            let ancestor = &key[..length];
            if let Some(previous) = files.get(ancestor) {
                return Err(CompileError::new(format!(
                    "output path conflict between `{previous}` and `{label}`: a file cannot also be a directory"
                )));
            }
            directories
                .entry(ancestor.to_vec())
                .or_insert_with(|| label.clone());
        }

        files.insert(key, label);
    }

    Ok(())
}

fn path_key(path: &Path) -> Vec<String> {
    path.components()
        .map(|component| {
            let value = component.as_os_str().to_string_lossy();
            #[cfg(windows)]
            {
                value.to_lowercase()
            }
            #[cfg(not(windows))]
            {
                value.into_owned()
            }
        })
        .collect()
}

fn prepare_output_root(output_dir: &Path) -> Result<PathBuf, CompileError> {
    fs::create_dir_all(output_dir)
        .map_err(|error| io_error("create output root", output_dir, error))?;
    let root = fs::canonicalize(output_dir)
        .map_err(|error| io_error("canonicalize output root", output_dir, error))?;
    let metadata =
        fs::metadata(&root).map_err(|error| io_error("inspect output root", &root, error))?;
    if !metadata.is_dir() {
        return Err(CompileError::new(format!(
            "output root `{}` is not a directory",
            root.display()
        )));
    }
    Ok(root)
}

fn resolve_destination(root: &Path, relative_path: &Path) -> Result<PathBuf, CompileError> {
    let components: Vec<_> = relative_path
        .components()
        .map(|component| match component {
            Component::Normal(part) => part,
            _ => unreachable!("manifest paths are normalized before filesystem access"),
        })
        .collect();
    let mut resolved = root.to_path_buf();

    for (index, component) in components.iter().enumerate() {
        let candidate = resolved.join(component);
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {
                let canonical = fs::canonicalize(&candidate).map_err(|error| {
                    io_error("canonicalize existing output path", &candidate, error)
                })?;
                if !is_within_root(root, &canonical) {
                    return Err(CompileError::new(format!(
                        "unsafe output path `{}`: existing symlink or junction escapes output root `{}`",
                        relative_path.display(),
                        root.display()
                    )));
                }

                let metadata = fs::metadata(&canonical)
                    .map_err(|error| io_error("inspect existing output path", &canonical, error))?;
                let is_last = index + 1 == components.len();
                if !is_last && !metadata.is_dir() {
                    return Err(CompileError::new(format!(
                        "output path conflict at `{}`: an existing file cannot be used as a directory",
                        candidate.display()
                    )));
                }
                if is_last && !metadata.is_file() {
                    return Err(CompileError::new(format!(
                        "output destination `{}` is not a regular file",
                        candidate.display()
                    )));
                }
                resolved = canonical;
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                resolved = candidate;
            }
            Err(error) => {
                return Err(io_error("inspect output path", &candidate, error));
            }
        }
    }

    Ok(resolved)
}

fn is_within_root(root: &Path, path: &Path) -> bool {
    #[cfg(windows)]
    {
        path_key(path).starts_with(&path_key(root))
    }
    #[cfg(not(windows))]
    {
        path.starts_with(root)
    }
}

fn io_error(action: &str, path: &Path, error: std::io::Error) -> CompileError {
    CompileError::new(format!("failed to {action} `{}`: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    use svelte_ast::GeneratedFile;

    use super::*;

    static NEXT_TEMP_DIR: AtomicUsize = AtomicUsize::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let id = NEXT_TEMP_DIR.fetch_add(1, Ordering::Relaxed);
            let timestamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "svelto-output-{label}-{}-{timestamp}-{id}",
                std::process::id()
            ));
            fs::create_dir(&path).unwrap();
            Self { path }
        }

        fn output_root(&self) -> PathBuf {
            self.path.join("output")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn generated(relative_path: &str, contents: &str, source_map: Option<&str>) -> GeneratedFile {
        GeneratedFile {
            relative_path: relative_path.into(),
            contents: contents.into(),
            source_map: source_map.map(str::to_owned),
        }
    }

    fn output(files: Vec<GeneratedFile>) -> GeneratedOutput {
        GeneratedOutput { files, css: None }
    }

    #[test]
    fn rejects_unsafe_paths_before_creating_or_writing_output() {
        let temp = TempDir::new("unsafe-paths");
        let root = temp.output_root();
        let mut unsafe_paths = vec![
            "",
            ".",
            "./",
            "..",
            "../escape.txt",
            "nested/../../escape.txt",
        ];
        #[cfg(windows)]
        unsafe_paths.extend([
            "C:\\escape.txt",
            "C:escape.txt",
            "\\escape.txt",
            "\\\\server\\share\\escape.txt",
        ]);
        #[cfg(not(windows))]
        unsafe_paths.push("/escape.txt");

        for unsafe_path in unsafe_paths {
            let generated_output = output(vec![
                generated("safe.txt", "must not be written", None),
                generated(unsafe_path, "bad", None),
            ]);
            assert!(
                write_output(&generated_output, &root).is_err(),
                "{unsafe_path:?}"
            );
            assert!(
                !root.exists(),
                "manifest was not fully validated for {unsafe_path:?}"
            );
        }

        let css_output = GeneratedOutput {
            files: vec![generated("safe.txt", "must not be written", None)],
            css: Some("bad".into()),
        };
        assert!(write_output_with_css_path(&css_output, &root, "../escape.css").is_err());
        assert!(!root.exists());
    }

    #[test]
    fn rejects_duplicate_normalized_paths() {
        let temp = TempDir::new("duplicates");
        let root = temp.output_root();
        let generated_output = output(vec![
            generated("nested/file.txt", "first", None),
            generated("nested//file.txt", "second", None),
            generated("nested/./file.txt", "third", None),
        ]);

        let error = write_output(&generated_output, &root).unwrap_err();
        assert!(error.to_string().contains("duplicate output path"));
        assert!(!root.exists());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_case_insensitive_windows_duplicates() {
        let temp = TempDir::new("case-duplicates");
        let root = temp.output_root();
        let generated_output = output(vec![
            generated("Nested/Component.js", "first", None),
            generated("nested/component.JS", "second", None),
        ]);

        let error = write_output(&generated_output, &root).unwrap_err();
        assert!(error.to_string().contains("duplicate output path"));
        assert!(!root.exists());
    }

    #[test]
    fn rejects_file_directory_prefix_conflicts_in_either_order() {
        let temp = TempDir::new("prefix-conflicts");
        let root = temp.output_root();

        for paths in [
            ["assets", "assets/component.js"],
            ["assets/component.js", "assets"],
        ] {
            let generated_output = output(vec![
                generated(paths[0], "first", None),
                generated(paths[1], "second", None),
            ]);
            let error = write_output(&generated_output, &root).unwrap_err();
            assert!(error.to_string().contains("output path conflict"));
            assert!(!root.exists());
        }

        let generated_output = output(vec![
            generated("safe.txt", "must not be written", None),
            generated("assets", "file", None),
            generated("assets/component.js", "child", None),
        ]);
        assert!(write_output(&generated_output, &root).is_err());
        assert!(!root.exists());
    }

    #[test]
    fn rejects_css_collisions_with_files_and_directories() {
        let temp = TempDir::new("css-collisions");
        let root = temp.output_root();

        for file_path in ["assets", "assets/app.css"] {
            let generated_output = GeneratedOutput {
                files: vec![generated(file_path, "generated", None)],
                css: Some("css".into()),
            };
            let error =
                write_output_with_css_path(&generated_output, &root, "assets/app.css").unwrap_err();
            assert!(error.to_string().contains("output path"));
            assert!(!root.exists());
        }

        let generated_output = GeneratedOutput {
            files: vec![generated("component.css", "generated", None)],
            css: Some("css".into()),
        };
        assert!(write_output(&generated_output, &root).is_err());
        assert!(!root.exists());
    }

    #[test]
    fn writes_source_map_sidecars_and_returns_manifest_order() {
        let temp = TempDir::new("source-maps");
        let root = temp.output_root();
        let generated_output = GeneratedOutput {
            files: vec![
                generated("nested/second.js", "second", Some("second map")),
                generated("first.js", "first", None),
            ],
            css: Some("body {}".into()),
        };

        let paths =
            write_output_with_css_path(&generated_output, &root, "assets/component.css").unwrap();
        assert_eq!(
            paths,
            vec![
                root.join("nested/second.js"),
                root.join("first.js"),
                root.join("assets/component.css"),
            ]
        );
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), "second");
        assert_eq!(fs::read_to_string(&paths[1]).unwrap(), "first");
        assert_eq!(fs::read_to_string(&paths[2]).unwrap(), "body {}");
        assert_eq!(
            fs::read_to_string(root.join("nested/second.js.map")).unwrap(),
            "second map"
        );
        assert!(!root.join("first.js.map").exists());
    }

    #[test]
    fn rejects_source_map_collisions_before_writing() {
        let temp = TempDir::new("map-collisions");
        let root = temp.output_root();
        let generated_output = output(vec![
            generated("safe.js", "must not be written", None),
            generated("component.js", "component", Some("map")),
            generated("component.js.map", "explicit map", None),
        ]);

        let error = write_output(&generated_output, &root).unwrap_err();
        assert!(error.to_string().contains("duplicate output path"));
        assert!(!root.exists());

        let generated_output = output(vec![generated("component.js", "component", Some("map"))]);
        let map_directory = root.join("component.js.map");
        fs::create_dir_all(&map_directory).unwrap();
        let error = write_output(&generated_output, &root).unwrap_err();
        assert!(error.to_string().contains("not a regular file"));
        assert!(!root.join("component.js").exists());
    }

    #[test]
    fn creates_output_root_for_css_only_output() {
        let temp = TempDir::new("css-only");
        let root = temp.output_root();
        let generated_output = GeneratedOutput {
            files: vec![],
            css: Some(".component {}".into()),
        };

        let paths = write_output(&generated_output, &root).unwrap();
        assert_eq!(paths, vec![root.join("component.css")]);
        assert!(root.is_dir());
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), ".component {}");

        let nested_root = temp.path.join("nested/output");
        let paths =
            write_output_with_css_path(&generated_output, &nested_root, "styles/app.css").unwrap();
        assert_eq!(paths, vec![nested_root.join("styles/app.css")]);
        assert_eq!(fs::read_to_string(&paths[0]).unwrap(), ".component {}");
    }

    #[test]
    fn validates_existing_filesystem_conflicts_before_writing() {
        let temp = TempDir::new("existing-conflicts");
        let root = temp.output_root();
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("assets"), "existing file").unwrap();

        let generated_output = output(vec![
            generated("safe.txt", "must not be written", None),
            generated("assets/component.js", "child", None),
        ]);
        let error = write_output(&generated_output, &root).unwrap_err();
        assert!(error.to_string().contains("output path conflict"));
        assert!(!root.join("safe.txt").exists());
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlink_escapes_through_ancestors_and_destinations() {
        use std::os::unix::fs::symlink;

        let temp = TempDir::new("symlink-escape");
        let root = temp.output_root();
        let outside = temp.path.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();
        symlink(&outside, root.join("linked")).unwrap();

        let outside_file = outside.join("escape.txt");
        fs::write(&outside_file, "outside").unwrap();
        symlink(&outside_file, root.join("escape.txt")).unwrap();

        for relative_path in ["linked/new.txt", "escape.txt"] {
            let generated_output = output(vec![generated(relative_path, "bad", None)]);
            let error = write_output(&generated_output, &root).unwrap_err();
            assert!(error.to_string().contains("escapes output root"));
        }

        assert_eq!(fs::read_to_string(outside_file).unwrap(), "outside");
        assert!(!outside.join("new.txt").exists());
    }

    #[cfg(windows)]
    #[test]
    fn rejects_symlink_escapes_where_supported() {
        use std::os::windows::fs::{symlink_dir, symlink_file};

        let temp = TempDir::new("symlink-escape");
        let root = temp.output_root();
        let outside = temp.path.join("outside");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&outside).unwrap();

        if let Err(error) = symlink_dir(&outside, root.join("linked")) {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                return;
            }
            panic!("failed to create test directory symlink: {error}");
        }

        let outside_file = outside.join("escape.txt");
        fs::write(&outside_file, "outside").unwrap();
        if let Err(error) = symlink_file(&outside_file, root.join("escape.txt")) {
            if error.kind() == std::io::ErrorKind::PermissionDenied {
                return;
            }
            panic!("failed to create test file symlink: {error}");
        }

        for relative_path in ["linked/new.txt", "escape.txt"] {
            let generated_output = output(vec![generated(relative_path, "bad", None)]);
            let error = write_output(&generated_output, &root).unwrap_err();
            assert!(error.to_string().contains("escapes output root"));
        }

        assert_eq!(fs::read_to_string(outside_file).unwrap(), "outside");
        assert!(!outside.join("new.txt").exists());
    }
}
