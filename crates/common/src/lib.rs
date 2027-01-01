use std::env;
use std::path::{Path, PathBuf};

/// Gets the absolute path to the workspace root directory            
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("Error parsing workspace directory from crate `common`") // crates/
        .parent() // workspace root
        .expect("Failed to get workspace root")
        .to_path_buf()
}

/// Gets the absolute path to the fixtures directory                  
pub fn fixtures_dir() -> PathBuf {
    workspace_root().join("tests/fixtures")
}

pub fn fixtures_crates_dir() -> PathBuf {
    workspace_root().join("tests/fixture_crates")
}

/// WARNING: Only use this for testing error handling!!!
/// Get the absolute path to the malformed fixtures directory
pub fn malformed_fixtures_dir() -> PathBuf {
    workspace_root().join("tests/malformed_fixtures")
}

/// Gets the absolute path to the fixture_github_clones directory.
///
/// This directory holds real-world crates cloned from GitHub, used for
/// robustness and integration testing against production-grade Rust code.
// NOTE:2026-03-28 updated from tests/fixture_github_clones to tests/fixture_github_clones/corpus
// where corpus is a symlink. See xtask for more details on corpus contents.
pub fn fixture_github_clones_dir() -> PathBuf {
    workspace_root().join("tests/fixture_github_clones/corpus")
}

/// The variable that moves the directory of the shared DB snapshot fixtures.
pub const PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV: &str = "PLOKE_DB_SNAPSHOT_FIXTURE_DIR";

/// Gets the directory that holds the shared DB snapshot fixtures: the
/// `PLOKE_DB_SNAPSHOT_FIXTURE_DIR` variable when it is set, else the user
/// config directory (`XDG_CONFIG_HOME`, else `HOME/.config`).
pub fn backup_db_snapshot_fixture_dir() -> PathBuf {
    if let Some(path) = env::var_os(PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV) {
        return PathBuf::from(path);
    }
    user_config_local_dir()
        .join("ploke")
        .join("db_snapshot_fixtures")
}

fn user_config_local_dir() -> PathBuf {
    if let Some(path) = env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(path);
    }
    if let Some(home) = env::var_os("HOME") {
        return PathBuf::from(home).join(".config");
    }
    panic!(
        "could not determine config dir; set {PLOKE_DB_SNAPSHOT_FIXTURE_DIR_ENV}, XDG_CONFIG_HOME, or HOME"
    )
}

/// The commit that `cargo xtask setup-github-fixtures` pins the serde corpus
/// checkout to. The serde checkout lives only in the repository's corpus
/// folder; the shared source cache keeps no serde.
pub const GITHUB_FIXTURE_SERDE_REV: &str = "fa7da4a93567ed347ad0735c28e439fca688ef26";

/// Locate a GitHub corpus checkout for tests.
///
/// Looks in the repository's own `tests/fixture_github_clones/corpus` folder
/// first, under the folder name the checkout keeps there, then in the shared
/// source cache that `xtask` keeps under the DB snapshot fixture directory,
/// under the checkout slug of the fixture registry, at the pinned commit.
/// The two names differ when the repository folder is a plain clone, as for
/// `axum` against the cache slug `tokio-rs__axum`. Panics when neither place
/// has the checkout, naming both paths and the commands that fetch them, so
/// a missing fixture fails a test instead of hiding it.
pub fn github_corpus_checkout(corpus_dir: &str, checkout_slug: &str, rev: &str) -> PathBuf {
    github_corpus_checkout_in(
        &workspace_root().join("tests/fixture_github_clones/corpus"),
        &backup_db_snapshot_fixture_dir()
            .join("_source_cache")
            .join("corpus")
            .join("checkouts"),
        corpus_dir,
        checkout_slug,
        rev,
    )
}

/// The same search under explicit roots, so that tests can check it against
/// temporary folders without touching the variables of the process.
fn github_corpus_checkout_in(
    corpus_root: &Path,
    cache_root: &Path,
    corpus_dir: &str,
    checkout_slug: &str,
    rev: &str,
) -> PathBuf {
    let repo_folder = corpus_root.join(corpus_dir);
    if repo_folder.exists() {
        return repo_folder;
    }
    let cached = cache_root.join(checkout_slug).join(rev);
    if cached.exists() {
        return cached;
    }
    panic!(
        "GitHub corpus checkout `{corpus_dir}` is missing in both places it is kept:\n\
         - {} (cloned by `cargo xtask setup-github-fixtures`)\n\
         - {} (cache checkout at the pinned commit, fetched by `cargo xtask fixtures ensure --typed`)",
        repo_folder.display(),
        cached.display(),
    )
}

#[cfg(test)]
mod github_corpus_checkout_tests {
    use super::*;
    use std::fs;

    /// Fresh roots under the system temp folder; `corpus_root` and
    /// `cache_root` share one base, so removing the base tidies both.
    fn temp_roots(tag: &str) -> (PathBuf, PathBuf) {
        let base = env::temp_dir().join(format!(
            "ploke_common_corpus_checkout_{}_{}",
            tag,
            std::process::id()
        ));
        let corpus_root = base.join("corpus");
        let cache_root = base.join("checkouts");
        fs::create_dir_all(&corpus_root).expect("create corpus root");
        fs::create_dir_all(&cache_root).expect("create cache root");
        (corpus_root, cache_root)
    }

    fn remove_temp_roots(corpus_root: &Path, cache_root: &Path) {
        let _ = cache_root; // shares the base with `corpus_root`
        if let Some(base) = corpus_root.parent() {
            let _ = fs::remove_dir_all(base);
        }
    }

    #[test]
    fn repository_folder_is_found_first() {
        let (corpus_root, cache_root) = temp_roots("repo_first");
        fs::create_dir_all(corpus_root.join("serde")).unwrap();
        fs::create_dir_all(cache_root.join("serde").join("a-rev")).unwrap();

        let found = github_corpus_checkout_in(&corpus_root, &cache_root, "serde", "serde", "a-rev");

        assert_eq!(found, corpus_root.join("serde"));
        remove_temp_roots(&corpus_root, &cache_root);
    }

    #[test]
    fn cache_checkout_is_found_second() {
        let (corpus_root, cache_root) = temp_roots("cache_second");
        fs::create_dir_all(cache_root.join("BurntSushi__memchr").join("24f5")).unwrap();

        let found = github_corpus_checkout_in(
            &corpus_root,
            &cache_root,
            "BurntSushi__memchr",
            "BurntSushi__memchr",
            "24f5",
        );

        assert_eq!(found, cache_root.join("BurntSushi__memchr").join("24f5"));
        remove_temp_roots(&corpus_root, &cache_root);
    }

    #[test]
    fn missing_in_both_places_names_both_and_the_fetch_commands() {
        let (corpus_root, cache_root) = temp_roots("missing");
        let repo_folder = corpus_root.join("axum");
        let cached = cache_root.join("tokio-rs__axum").join("a3446");

        let outcome = std::panic::catch_unwind(|| {
            github_corpus_checkout_in(&corpus_root, &cache_root, "axum", "tokio-rs__axum", "a3446")
        });

        let message = outcome
            .err()
            .and_then(|payload| {
                payload
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
            })
            .expect("finder should panic when the checkout is missing in both places");
        assert_eq!(
            message,
            format!(
                "GitHub corpus checkout `axum` is missing in both places it is kept:\n\
                 - {} (cloned by `cargo xtask setup-github-fixtures`)\n\
                 - {} (cache checkout at the pinned commit, fetched by `cargo xtask fixtures ensure --typed`)",
                repo_folder.display(),
                cached.display(),
            )
        );
        remove_temp_roots(&corpus_root, &cache_root);
    }
}
