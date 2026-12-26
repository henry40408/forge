use std::fs;
use std::path::{Path, PathBuf};

const SOURCE_ROOTS: &[&str] = &["apps", "packages"];
const SKIPPED_DIRECTORIES: &[&str] = &["target", "node_modules", ".git"];
const WEB_EXTENSIONS: &[&str] = &["css", "js"];
const UI_STATIC: &str = "packages/ui/static";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn collect_web_files(directory: &Path, found: &mut Vec<PathBuf>) {
    let entries =
        fs::read_dir(directory).unwrap_or_else(|error| panic!("{}: {error}", directory.display()));
    for entry in entries {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() && !is_skipped(&path) {
            collect_web_files(&path, found);
        }
        if kind.is_file() && is_web_file(&path) {
            found.push(path);
        }
    }
}

fn is_skipped(directory: &Path) -> bool {
    directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name))
}

fn is_web_file(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| WEB_EXTENSIONS.contains(&extension))
}

fn web_files() -> Vec<PathBuf> {
    let root = workspace_root();
    let mut found = Vec::new();
    for source_root in SOURCE_ROOTS {
        collect_web_files(&root.join(source_root), &mut found);
    }
    let mut relative: Vec<PathBuf> = found
        .iter()
        .map(|path| path.strip_prefix(&root).unwrap().to_path_buf())
        .collect();
    relative.sort();
    relative
}

#[test]
fn css_and_js_live_only_in_ui() {
    let outside: Vec<String> = web_files()
        .iter()
        .filter(|path| !path.starts_with(UI_STATIC))
        .map(|path| path.display().to_string())
        .collect();
    assert!(
        outside.is_empty(),
        "CSS and JS belong in {UI_STATIC}: {outside:#?}"
    );
}

#[test]
fn the_guard_sees_the_shipped_stylesheet_and_script() {
    let files = web_files();
    for shipped in [
        "style.css",
        "local-time.js",
        "reading-position.js",
        "refresh-on-return.js",
        "pick-rows.js",
        "replace-page.js",
    ] {
        let expected = Path::new(UI_STATIC).join(shipped);
        assert!(files.contains(&expected), "{}", expected.display());
    }
}
