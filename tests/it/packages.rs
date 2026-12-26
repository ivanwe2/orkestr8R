//! A job runs its own code (v0.9.8 T02, #288): what's installed in your checkout is borrowed, and what in there leads
//! back to your code leads to the job's copy. Your own folders are the same before and after.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use orkestr8r::cli::exit;
use orkestr8r::env::Env;
use orkestr8r::jobs::JobStore;
use orkestr8r::packages;
use orkestr8r::process::{ProcessRunner, ProcessSpec};
use orkestr8r::worktree::{self, LinkKind};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::support::cli::run_cli;
use crate::support::fake_server::{FakeModelServer, Script};
use crate::support::temp_repo::{TempRepo, git};
use crate::support::workspace::{Workspace, json_lines};

/// A folder's link, as npm and pnpm make them: a symlink, on Windows a junction.
fn link(to: &Path, place: &Path) {
    std::fs::create_dir_all(place.parent().unwrap()).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, place).unwrap();
    #[cfg(windows)]
    junction::create(to, place).unwrap();
}

fn real(path: PathBuf) -> PathBuf {
    dunce::canonicalize(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Everything under `dir` but git's and ork's folders: what each file says, where each link leads.
fn everything(dir: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut left = vec![dir.to_path_buf()];
    while let Some(folder) = left.pop() {
        for entry in std::fs::read_dir(&folder).unwrap().flatten() {
            let (path, kind) = (entry.path(), entry.file_type().unwrap());
            if [".git", ".ork"].iter().any(|name| path.ends_with(name)) {
                continue;
            }
            let what = if kind.is_symlink() {
                format!("-> {}", std::fs::read_link(&path).unwrap().display())
            } else if kind.is_dir() {
                left.push(path.clone());
                "folder".into()
            } else {
                String::from_utf8_lossy(&std::fs::read(&path).unwrap()).into_owned()
            };
            out.insert(path, what);
        }
    }
    out
}

/// A repo of two packages, `b` using `a`, installed as npm does it: `dep` is somebody else's.
fn workspace_repo() -> TempRepo {
    let repo = TempRepo::with_files(&[
        (".gitignore", "node_modules/\n"),
        ("package.json", r#"{"workspaces": ["packages/*"]}"#),
        ("packages/a/package.json", r#"{"name": "@ws/a"}"#),
        ("packages/a/index.js", "1\n"),
        ("packages/b/package.json", r#"{"name": "@ws/b"}"#),
    ]);
    repo.write("node_modules/dep/index.js", "dep\n");
    repo.write("node_modules/@other/lib/index.js", "lib\n");
    repo.write("node_modules/.package-lock.json", "{}\n");
    repo.write("node_modules/.cache/x", "old\n");
    repo.write(
        "packages/b/node_modules/dep/index.js",
        "dep, another version\n",
    );
    link(
        &repo.path.join("packages/a"),
        &repo.path.join("node_modules/@ws/a"),
    );
    link(
        &repo.path.join("packages/b"),
        &repo.path.join("node_modules/@ws/b"),
    );
    repo
}

/// A worktree of the repo's HEAD, where a job's would be.
fn job_folder(repo: &TempRepo, id: &str) -> PathBuf {
    let dir = repo.path.join(".ork").join("worktrees").join(id);
    let path = dir.display().to_string();
    repo.git(&["worktree", "add", "-q", "--detach", &path]);
    dir
}

fn installed() -> Vec<String> {
    vec!["node_modules".to_string()]
}

#[test]
fn a_package_of_the_project_leads_to_the_jobs_copy_and_an_installed_one_to_yours() {
    let repo = workspace_repo();
    let before = everything(&repo.path);
    let job = job_folder(&repo, "k7f2");
    std::fs::write(job.join("packages/a/index.js"), "2\n").unwrap();

    let (links, skipped) = worktree::make(&repo.path, &job, &installed());

    assert!(skipped.is_empty(), "{skipped:?}");
    let made: Vec<(&str, LinkKind)> = links.iter().map(|l| (l.path.as_str(), l.kind)).collect();
    let entries = LinkKind::Entries;
    assert_eq!(
        made,
        [
            ("node_modules", entries),
            ("packages/b/node_modules", entries)
        ],
        "a package's own folder too"
    );
    let modules = job.join("node_modules");
    let a = std::fs::read_to_string(modules.join("@ws/a/index.js")).unwrap();
    assert_eq!(a, "2\n", "the job's copy");
    assert_eq!(real(modules.join("@ws/a")), real(job.join("packages/a")));
    assert_eq!(
        real(modules.join("dep")),
        real(repo.path.join("node_modules/dep"))
    );
    assert_eq!(
        real(modules.join("@other/lib")),
        real(repo.path.join("node_modules/@other/lib"))
    );
    assert_eq!(
        real(job.join("packages/b/node_modules/dep")),
        real(repo.path.join("packages/b/node_modules/dep"))
    );
    assert!(modules.join(".package-lock.json").is_file());
    assert!(!modules.join(".cache").exists(), "a cache of its own");

    // What a job leaves in there goes with the job, and yours is as it was.
    std::fs::create_dir_all(modules.join(".cache")).unwrap();
    std::fs::write(modules.join(".cache/new"), "new\n").unwrap();
    worktree::unlink(&job, &links);
    std::fs::remove_dir_all(&job).unwrap();
    assert_eq!(everything(&repo.path), before);
}

/// A lock file that git leaves out (a library's), an environment's programs, a submodule: what a checkout has and git doesn't
/// track is what a job misses.
#[test]
fn a_lock_file_thats_not_in_git_is_there_and_never_committed() {
    let repo = TempRepo::with_files(&[
        (".gitignore", "Cargo.lock\n"),
        ("Cargo.toml", "[package]\n"),
        ("web/package.json", "{}\n"),
        ("web/yarn.lock", "tracked\n"),
    ]);
    repo.write("Cargo.lock", "yours\n");
    repo.write("web/yarn.lock", "changed since\n");
    let job = job_folder(&repo, "k7f2");

    let (links, skipped) = worktree::make(&repo.path, &job, &[]);

    assert!(skipped.is_empty(), "{skipped:?}");
    let made: Vec<(&str, LinkKind)> = links.iter().map(|l| (l.path.as_str(), l.kind)).collect();
    assert_eq!(made, [("Cargo.lock", LinkKind::Copy)]);
    assert_eq!(
        std::fs::read_to_string(job.join("Cargo.lock")).unwrap(),
        "yours\n"
    );
    assert_eq!(
        std::fs::read_to_string(job.join("web/yarn.lock")).unwrap(),
        "tracked\n"
    );
}

#[test]
fn your_environments_programs_come_first_and_never_a_jobs_own() {
    let repo = TempRepo::with_files(&[(".gitignore", ".venv\n"), ("pyproject.toml", "\n")]);
    let programs = |dir: &Path| {
        let name = if cfg!(windows) { "Scripts" } else { "bin" };
        dir.join(".venv").join(name)
    };
    let job = job_folder(&repo, "k7f2");
    let env = Env::default().with("PATH", "somewhere");
    let path = |env: &Env| {
        let env = packages::with_programs(env, &job);
        std::env::split_paths(env.get("PATH").unwrap()).collect::<Vec<_>>()
    };
    std::fs::create_dir_all(programs(&repo.path)).unwrap();
    repo.write(".venv/pyvenv.cfg", "");
    assert_eq!(path(&env), [Path::new("somewhere")], "it isn't linked");

    // A job that makes one, with a `pytest` of its own in it, and git wouldn't show it.
    std::fs::create_dir_all(programs(&job)).unwrap();
    std::fs::write(job.join(".venv/pyvenv.cfg"), "").unwrap();
    assert_eq!(path(&env), [Path::new("somewhere")]);
    std::fs::remove_dir_all(job.join(".venv")).unwrap();

    let (links, _) = worktree::make(&repo.path, &job, &[".venv".to_string()]);

    assert_eq!(links.len(), 1);
    let yours = programs(&real(repo.path.clone()));
    assert_eq!(path(&env), [yours.clone(), "somewhere".into()]);
    // Active already: once is enough.
    let active = std::env::join_paths([yours.clone(), "somewhere".into()]).unwrap();
    assert_eq!(path(&env.with("PATH", active.to_string_lossy())).len(), 2);
}

#[tokio::test]
async fn submodules_are_there_and_nothing_is_cloned() {
    let lib = TempRepo::with_files(&[("data.txt", "one\n")]);
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let from = lib.path.display().to_string();
    repo.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        &from,
        "tests/data",
    ]);
    repo.git(&["commit", "-q", "-m", "data"]);
    let git = orkestr8r::git::Git::new(ProcessRunner::new(Env::from_process()));
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    // Gone, so nothing could be fetched from it.
    std::fs::rename(&lib.path, lib.dir.path().join("moved")).unwrap();
    for id in ["k7f2", "m3x9"] {
        let job = repo.path.join(".ork/worktrees").join(id);

        git.worktree_add(&repo.path, &job, &format!("ork/{id}"), &head)
            .await
            .unwrap();

        let data = std::fs::read_to_string(job.join("tests/data/data.txt"));
        assert_eq!(data.unwrap().trim(), "one");
        let status = crate::support::temp_repo::git(&job, &["status", "--porcelain"]);
        assert_eq!(status, "", "it's as the commit says");
        assert!(
            !job.join("tests/data/.git").exists(),
            "files, not a repository"
        );
        git.worktree_remove(&repo.path, &job).await.unwrap();
        assert!(!job.exists());
        assert!(repo.path.join("tests/data/data.txt").is_file());
    }
}

#[test]
fn a_package_from_a_folder_of_the_repo_leads_to_the_jobs_copy() {
    // `"lib": "file:../lib"`, in a project that isn't a workspace.
    let repo = TempRepo::with_files(&[
        (".gitignore", "node_modules/\n"),
        (
            "web/package.json",
            r#"{"dependencies": {"lib": "file:../lib"}}"#,
        ),
        ("lib/index.js", "1\n"),
    ]);
    link(
        &repo.path.join("lib"),
        &repo.path.join("web/node_modules/lib"),
    );
    // One that isn't in git: this commit doesn't have it.
    repo.write(".git/info/exclude", "gone/\n");
    repo.write("gone/index.js", "1\n");
    link(
        &repo.path.join("gone"),
        &repo.path.join("web/node_modules/gone"),
    );
    let job = job_folder(&repo, "k7f2");

    let (_, skipped) = worktree::make(&repo.path, &job, &["web/node_modules".to_string()]);

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(
        real(job.join("web/node_modules/lib")),
        real(job.join("lib"))
    );
    let gone = job.join("web/node_modules/gone").symlink_metadata();
    assert!(
        gone.is_err(),
        "a job's tests say that it's missing, not run yours"
    );
}

/// A model's commit, or what it left before it asked, may have a link where a package's folder was. ork writes there
/// outside the sandbox.
#[test]
fn nothing_is_written_through_a_link_that_leads_out_of_the_worktree() {
    let repo = workspace_repo();
    repo.write("web/package.json", "{}\n");
    repo.write("web/node_modules/dep/index.js", "dep\n");
    repo.commit("web");
    let job = job_folder(&repo, "k7f2");
    let yours = repo.dir.path().join("yours");
    std::fs::create_dir_all(&yours).unwrap();
    for folder in ["web", "packages/b"] {
        std::fs::remove_dir_all(job.join(folder)).unwrap();
        link(&yours, &job.join(folder));
    }

    let wanted = ["node_modules", "web/node_modules"].map(String::from);
    let (links, skipped) = worktree::make(&repo.path, &job, &wanted);

    let made: Vec<&str> = links.iter().map(|link| link.path.as_str()).collect();
    assert_eq!(made, ["node_modules"]);
    assert_eq!(
        skipped,
        ["web/node_modules: a link in the worktree leads out of it"]
    );
    let there: Vec<_> = std::fs::read_dir(&yours).unwrap().collect();
    assert!(there.is_empty(), "{there:?}");
}

#[test]
fn pnpms_folder_is_the_jobs_own_and_pnpm_doesnt_install_first() {
    let repo = TempRepo::with_files(&[("package.json", "{}"), (".gitignore", "node_modules/\n")]);
    let store = "node_modules/.pnpm/dep@1/node_modules/dep";
    repo.write(&format!("{store}/index.js"), "dep\n");
    link(&repo.path.join(store), &repo.path.join("node_modules/dep"));
    let job = job_folder(&repo, "k7f2");

    let (links, _) = worktree::make(&repo.path, &job, &installed());

    assert_eq!(links[0].kind, LinkKind::Entries);
    assert_eq!(
        real(job.join("node_modules/dep")),
        real(repo.path.join(store))
    );
    let vars = packages::vars(&job, &Env::default());
    let told = (
        "pnpm_config_verify_deps_before_run".to_string(),
        "false".to_string(),
    );
    assert!(vars.contains(&told), "{vars:?}");
}

#[test]
fn composers_folder_has_its_own_copy_of_what_says_where_classes_are() {
    let repo = TempRepo::with_files(&[("composer.json", "{}"), (".gitignore", "vendor/\n")]);
    repo.write("vendor/autoload.php", "<?php // by __DIR__\n");
    repo.write("vendor/composer/autoload_static.php", "<?php\n");
    repo.write("vendor/bin/phpunit", "#!/usr/bin/env php\n");
    repo.write("vendor/phpunit/phpunit/phpunit", "<?php\n");
    let job = job_folder(&repo, "k7f2");

    let (links, skipped) = worktree::make(&repo.path, &job, &["vendor".to_string()]);

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(links[0].kind, LinkKind::Entries);
    for file in [
        "autoload.php",
        "composer/autoload_static.php",
        "bin/phpunit",
    ] {
        let path = job.join("vendor").join(file);
        assert!(
            real(path.clone()).starts_with(real(job.clone())),
            "{file} is a copy"
        );
    }
    let phpunit = real(job.join("vendor/phpunit/phpunit"));
    assert_eq!(phpunit, real(repo.path.join("vendor/phpunit/phpunit")));
}

/// The folders in `PYTHONPATH`, from the worktree, with `/`.
fn python_path(job: &Path, env: &Env) -> Vec<String> {
    let vars = packages::vars(job, env);
    let value = vars.iter().find(|(name, _)| name == "PYTHONPATH");
    let value = value.map(|(_, value)| value.clone()).unwrap_or_default();
    std::env::split_paths(&value)
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| {
            let rel = path
                .strip_prefix(job)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            if rel.is_empty() { ".".into() } else { rel }
        })
        .collect()
}

#[test]
fn python_looks_in_the_jobs_folders_first() {
    let repo = TempRepo::with_files(&[
        ("pyproject.toml", "[project]\nname = \"pkg\"\n"),
        ("src/pkg/__init__.py", "\n"),
        ("tools/cli/setup.py", "\n"),
        ("tools/cli/cli.py", "\n"),
        ("libs/one/one/__init__.py", "\n"),
        ("docs/readme.md", "\n"),
    ]);
    let job = job_folder(&repo, "k7f2");
    let none = Env::default();
    assert_eq!(
        python_path(&job, &none),
        ["src"],
        "where a project keeps its code"
    );

    // An environment that has three things of the checkout in place, and one that isn't the project's.
    let packages = if cfg!(windows) {
        "Lib/site-packages"
    } else {
        "lib/python3.14/site-packages"
    };
    let at = |rel: &str| repo.path.join(rel).display().to_string();
    let table = |name: &str, folder: &str| {
        let folder = at(folder).replace('\\', "\\\\");
        format!("import sys\nMAPPING: dict[str, str] = {{'{name}': '{folder}'}}\n")
    };
    for (name, text) in [
        (
            "_pkg.pth",
            format!("import x; x.install()\n{}\n", at("src")),
        ),
        ("__editable___one_1_finder.py", table("one", "libs/one/one")),
        (
            "__editable___cli_1_finder.py",
            table("cli", "tools/cli/cli.py"),
        ),
        (
            "__editable___other_1_finder.py",
            table("other", "libs/renamed"),
        ),
        (
            "else.pth",
            format!("{}\n", repo.dir.path().join("elsewhere").display()),
        ),
        ("gone.pth", format!("{}\n", at("never/was"))),
    ] {
        repo.write(&format!(".venv/{packages}/{name}"), &text);
    }
    assert_eq!(python_path(&job, &none), ["tools/cli", "libs/one", "src"]);

    // One that's active, wherever it is.
    let away = repo.dir.path().join("envs/work");
    std::fs::create_dir_all(away.join(packages)).unwrap();
    std::fs::write(away.join(packages).join("docs.pth"), at("docs")).unwrap();
    let active = none.with("VIRTUAL_ENV", away.display().to_string());
    assert!(python_path(&job, &active).contains(&"docs".to_string()));

    // A repo with no Python in it has nothing to say.
    let plain = TempRepo::with_files(&[("Cargo.toml", "[package]\n")]);
    let job = job_folder(&plain, "k7f2");
    assert!(packages::vars(&job, &Env::default()).is_empty());
}

#[tokio::test]
async fn a_jobs_command_gets_them_and_orks_own_git_doesnt() {
    let repo = TempRepo::with_files(&[("setup.py", "\n"), ("pkg.py", "\n")]);
    let job = job_folder(&repo, "k7f2");
    let config = orkestr8r::config::OrkConfig::default();
    let env = Env::from_process().with("PYTHONPATH", "/yours");
    let runner = worktree::job_runner(&env, &job, &config);
    let said = async |runner: &ProcessRunner| {
        let spec = ProcessSpec {
            argv: vec![
                env!("CARGO_BIN_EXE_ork-testtool").into(),
                "env".into(),
                "PYTHONPATH".into(),
            ],
            cwd: job.clone(),
            timeout: std::time::Duration::from_secs(60),
        };
        let done = runner.run(spec, &CancellationToken::new()).await.unwrap();
        done.output
    };

    assert_eq!(said(&runner).await, job.display().to_string());
    // git may start a program of yours (a filter in Python), outside any sandbox: it mustn't load a job's code.
    let gits = runner.child_env();
    assert!(
        !gits.iter().any(|(name, _)| name == "PYTHONPATH"),
        "{gits:?}"
    );
    // Nor may what `worktree.setup` starts.
    assert_eq!(said(&worktree::setup_runner(&env, &job, &config)).await, "");
}

/// What the trial in v1.0's plan did by hand: a project installed in place, and a job that breaks its code.
#[tokio::test]
async fn a_python_jobs_check_runs_the_jobs_code() {
    let env = Env::from_process();
    let found = ["python3", "python"]
        .iter()
        .find_map(|name| orkestr8r::process::find(name, &env, Path::new(".")));
    let Some(python) = found else {
        assert!(env.get("CI").is_none(), "GitHub's machines have a Python");
        return;
    };
    for (yours, the_jobs, code) in [("1", "2", exit::CHECKS_FAILED), ("2", "1", exit::OK)] {
        let script = Script::new()
            .tool_call(
                "edit_file",
                json!({ "path": "src/pkg/__init__.py", "old": format!("ONE = {yours}"), "new": format!("ONE = {the_jobs}") }),
            )
            .tool_call("finish", json!({ "summary": "Done" }))
            .tool_call("finish", json!({ "summary": "Done" }));
        let server = FakeModelServer::start(script).await;
        let mut ws = Workspace::with_config(json!({
            "servers": { "box": { "url": server.base_url() } },
            "roles": { "grunt": { "server": "box", "model": "fake-model" } },
            "allow_commands": ["python check.py"],
            "worktree": { "link": [".venv"] },
            "defaults": { "max_repairs": 0 },
        }));
        ws.write(".gitignore", ".venv/\n");
        ws.write("pyproject.toml", "[project]\nname = \"pkg\"\n");
        ws.write("src/pkg/__init__.py", &format!("ONE = {yours}\n"));
        ws.write(
            "check.py",
            "import pkg\nassert pkg.ONE == 1, pkg.__file__\n",
        );
        ws.commit("initial");
        let made = std::process::Command::new(&python)
            .args(["-m", "venv", "--without-pip", ".venv"])
            .current_dir(&ws.repo)
            .status();
        assert!(made.unwrap().success());
        let venv = ws.repo.join(".venv");
        let (programs, packages) = if cfg!(windows) {
            (venv.join("Scripts"), venv.join("Lib/site-packages"))
        } else {
            let lib = std::fs::read_dir(venv.join("lib"))
                .unwrap()
                .flatten()
                .next()
                .unwrap();
            // Debian's has only `python3` when made by `python3`; the check says `python`.
            (venv.join("bin"), lib.path().join("site-packages"))
        };
        std::fs::write(
            packages.join("pkg.pth"),
            ws.repo.join("src").display().to_string(),
        )
        .unwrap();
        let paths =
            std::env::split_paths(ws.env.get("PATH").unwrap_or_default()).collect::<Vec<_>>();
        let path = std::env::join_paths(std::iter::once(programs).chain(paths)).unwrap();
        ws.env = ws.env.clone().with("PATH", path.to_string_lossy());

        let args = [
            "run",
            "--goal",
            "Change it",
            "--scope",
            "src/**",
            "--check",
            "python check.py",
            "--json",
        ];
        let out = run_cli(&args, &ws.repo, ws.env.clone()).await;

        assert_eq!(
            out.code, code,
            "yours {yours}, the job's {the_jobs}: {}",
            out.stdout
        );
    }
}

/// A job that goes on after an answer, a plan that's resumed: the folder has its links already.
#[test]
fn links_that_are_there_already_stay_recorded() {
    let repo = workspace_repo();
    repo.write("web/node_modules/dep/index.js", "dep\n");
    repo.write("web/package.json", "{}\n");
    repo.commit("web");
    let job = job_folder(&repo, "k7f2");
    let file = repo.dir.path().join("links.json");
    let wanted = ["node_modules", "web/node_modules"].map(String::from);
    let skipped = worktree::make_recorded(&repo.path, &job, &wanted, &file).unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    let first = worktree::load(&file);
    assert_eq!(first.len(), 3, "{first:?}");

    let skipped = worktree::make_recorded(&repo.path, &job, &wanted, &file).unwrap();

    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(worktree::load(&file), first);
}

/// The same from the outside: a job asks, is answered, and commits its work.
#[tokio::test]
async fn a_job_that_was_answered_doesnt_commit_the_link() {
    let script = Script::new()
        .tool_call("ask", json!({ "question": "Which?" }))
        .tool_call(
            "write_file",
            json!({ "path": "src/a.js", "content": "1\n" }),
        )
        .tool_call("finish", json!({ "summary": "Done" }));
    let server = FakeModelServer::start(script).await;
    let ws = Workspace::with_config(json!({
        "servers": { "box": { "url": server.base_url() } },
        "roles": { "grunt": { "server": "box", "model": "fake-model" } },
        "allow_commands": ["git --version"],
        "worktree": { "link": ["node_modules"] },
    }));
    // As most projects write it: to git, a link of that name is something else.
    ws.write(".gitignore", "node_modules/\n");
    ws.write("package.json", "{}\n");
    ws.commit("initial");
    ws.write("node_modules/dep/index.js", "dep\n");
    let args = [
        "run",
        "--goal",
        "Write it",
        "--scope",
        "src/**",
        "--check",
        "git --version",
        "--json",
    ];
    let out = run_cli(&args, &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::WAITING, "{}", out.stdout);
    let id = json_lines(&out.stdout)[0]["job"]
        .as_str()
        .unwrap()
        .to_string();

    let out = run_cli(&["answer", &id, "This", "--json"], &ws.repo, ws.env.clone()).await;

    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let out = run_cli(&["wait", &id, "--json"], &ws.repo, ws.env.clone()).await;
    assert_eq!(out.code, exit::OK, "{}", out.stdout);
    let tree = git(
        &ws.repo,
        &["ls-tree", "-r", "--name-only", &format!("ork/{id}")],
    );
    assert_eq!(
        tree, ".gitignore\npackage.json\nsrc/a.js\n",
        "{}",
        out.stdout
    );
    assert_eq!(
        worktree::load(&JobStore::new(&ws.repo).paths(&id).links).len(),
        1
    );
}

/// git asks a submodule for its state by running in its folder, with the settings its `.git` leads to. A job can write
/// there, and ork's git runs outside the sandbox: nothing of the job's may start (from a security review).
#[cfg(unix)]
#[tokio::test]
async fn a_jobs_repository_in_a_submodules_folder_starts_nothing() {
    use std::os::unix::fs::PermissionsExt;
    let lib = TempRepo::with_files(&[("data.txt", "one\n")]);
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let from = lib.path.display().to_string();
    repo.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        &from,
        "data",
    ]);
    repo.git(&["commit", "-q", "-m", "data"]);
    let git = orkestr8r::git::Git::new(ProcessRunner::new(Env::from_process()));
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    let job = repo.path.join(".ork/worktrees/k7f2");
    git.worktree_add(&repo.path, &job, "ork/k7f2", &head)
        .await
        .unwrap();

    // What a sandboxed command could do: a repository of its own, whose settings start a program.
    let its = TempRepo::with_files(&[("data.txt", "one\n")]);
    let (program, ran) = (its.dir.path().join("run.sh"), its.dir.path().join("ran"));
    std::fs::write(
        &program,
        format!("#!/bin/sh\ntouch {}\ncat\n", ran.display()),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    // Not `core.fsmonitor`: ork's git turns that off for the folder's too.
    its.git(&["config", "filter.x.clean", &program.display().to_string()]);
    let place = job.join("data");
    its.git(&["config", "core.worktree", &place.display().to_string()]);
    std::fs::write(
        place.join(".git"),
        format!("gitdir: {}/.git\n", its.path.display()),
    )
    .unwrap();
    // The one setting that would overrule the config's.
    let own = [
        "config",
        "-f",
        ".gitmodules",
        "submodule.data.ignore",
        "none",
    ];
    crate::support::temp_repo::git(&job, &own);
    std::fs::write(place.join(".gitattributes"), "* filter=x\n").unwrap();
    std::fs::write(place.join("data.txt"), "two\n").unwrap();
    let status = ["status", "--porcelain"];
    crate::support::temp_repo::git(&job, &status);
    assert!(ran.exists(), "the trick works on a git that isn't told");
    std::fs::remove_file(&ran).unwrap();

    let in_job = git.in_job(&repo.path, &job).await.unwrap();
    // As long as what's committed there: only then does git read it, through the filter.
    for (a, data) in [("b\n", "two\n"), ("c\n", "six\n")] {
        std::fs::write(job.join("a.txt"), a).unwrap();
        std::fs::write(place.join("data.txt"), data).unwrap();
        let dirty = in_job.dirty_paths(&job).await.unwrap();
        assert!(dirty.contains(&"a.txt".to_string()), "{dirty:?}");
        assert!(!in_job.is_clean(&job).await.unwrap());
        in_job.commit_all(&job, "work", &[]).await.unwrap().unwrap();
        in_job.undo_all(&job, "HEAD", &[]).await.unwrap();
    }

    assert!(!ran.exists(), "ork's git started a program of the job's");
    let changed = repo.git(&["diff", "--name-only", &head, "ork/k7f2"]);
    assert_eq!(changed, ".gitmodules\na.txt\n");
}

/// A repository that a job makes in its folder isn't committed as a submodule: git would look into it from then on, and
/// where the name isn't UTF-8 nobody could tell git to leave it out.
#[cfg(unix)]
#[tokio::test]
async fn a_repository_that_a_job_makes_is_never_committed() {
    use std::os::unix::ffi::OsStrExt;
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    let git = orkestr8r::git::Git::new(ProcessRunner::new(Env::from_process()));
    let head = repo.git(&["rev-parse", "HEAD"]).trim().to_string();
    let job = repo.path.join(".ork/worktrees/k7f2");
    git.worktree_add(&repo.path, &job, "ork/k7f2", &head)
        .await
        .unwrap();
    let in_job = git.in_job(&repo.path, &job).await.unwrap();
    let make = |place: &Path| {
        std::fs::create_dir_all(place).unwrap();
        for args in [
            &["init", "-q"][..],
            &[
                "-c",
                "user.name=x",
                "-c",
                "user.email=x",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "x",
            ],
        ] {
            crate::support::temp_repo::git(place, args);
        }
    };
    make(&job.join("nested"));
    std::fs::write(job.join("a.txt"), "b\n").unwrap();

    in_job.commit_all(&job, "work", &[]).await.unwrap().unwrap();

    let tree = repo.git(&["ls-tree", "-r", "--name-only", "ork/k7f2"]);
    assert_eq!(tree, "a.txt\n");

    let odd = job.join(std::ffi::OsStr::from_bytes(b"odd\xff"));
    // Not every filesystem takes such a name (a Mac's doesn't).
    if std::fs::create_dir_all(&odd).is_err() {
        return;
    }
    make(&odd);
    for _ in 0..2 {
        let committed = in_job.commit_all(&job, "work", &[]).await;
        let why = committed.unwrap_err().to_string();
        assert!(why.contains("isn't UTF-8"), "{why}");
    }
}

/// Which submodules are filled in is your checkout's word, not the commit's: a model may have made it.
#[tokio::test]
async fn a_commit_cant_name_a_repository_to_take_files_from() {
    let repo = TempRepo::with_files(&[("a.txt", "a\n")]);
    // A repository of yours inside the checkout, which git doesn't know.
    let private = repo.path.join("private");
    std::fs::create_dir_all(&private).unwrap();
    crate::support::temp_repo::git(&private, &["init", "-q"]);
    std::fs::write(private.join("notes.txt"), "mine\n").unwrap();
    for args in [
        &["add", "-A"][..],
        &[
            "-c",
            "user.name=x",
            "-c",
            "user.email=x",
            "commit",
            "-q",
            "-m",
            "x",
        ],
    ] {
        crate::support::temp_repo::git(&private, args);
    }
    let commit = crate::support::temp_repo::git(&private, &["rev-parse", "HEAD"]);
    // A commit that names it, made without your index.
    let entry = format!("160000,{},private", commit.trim());
    repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
    let tree = repo.git(&["write-tree"]);
    repo.git(&["reset", "-q"]);
    let made = repo.git(&["commit-tree", "-m", "x", "-p", "HEAD", tree.trim()]);
    let git = orkestr8r::git::Git::new(ProcessRunner::new(Env::from_process()));
    let job = repo.path.join(".ork/worktrees/k7f2");

    git.worktree_add(&repo.path, &job, "ork/k7f2", made.trim())
        .await
        .unwrap();

    let there: Vec<_> = std::fs::read_dir(job.join("private")).unwrap().collect();
    assert!(there.is_empty(), "{there:?}");
}

/// ork takes its links out of a job's folder before that goes, outside any sandbox. A job may have put a link to a folder of
/// yours where its own was: nothing of yours is touched.
#[cfg(unix)]
#[test]
fn what_a_job_linked_to_isnt_cleaned_up() {
    let repo = TempRepo::with_files(&[
        (".gitignore", "node_modules\n"),
        ("package.json", r#"{ "workspaces": ["packages/*"] }"#),
        ("packages/a/package.json", "{}"),
        ("packages/b/package.json", "{}"),
    ]);
    let store = repo.dir.path().join("store");
    std::fs::create_dir_all(&store).unwrap();
    for member in ["a", "b"] {
        let modules = repo.path.join(format!("packages/{member}/node_modules"));
        std::fs::create_dir_all(&modules).unwrap();
        std::os::unix::fs::symlink(&store, modules.join("dep")).unwrap();
    }
    let job = job_folder(&repo, "k7f2");
    for member in ["a", "b"] {
        std::fs::create_dir_all(job.join("packages").join(member)).unwrap();
    }
    let names = ["packages/a/node_modules", "packages/b/node_modules"].map(String::from);
    let (links, skipped) = worktree::make(&repo.path, &job, &names);
    assert_eq!(links.len(), 2, "{skipped:?}");

    // One of its packages is your folder now, the other is as ork made it.
    std::fs::rename(job.join("packages/a"), job.join("away")).unwrap();
    std::os::unix::fs::symlink(repo.path.join("packages/a"), job.join("packages/a")).unwrap();
    worktree::unlink(&job, &links);

    let there = |path: PathBuf| path.symlink_metadata().is_ok();
    assert!(
        there(repo.path.join("packages/a/node_modules/dep")),
        "yours"
    );
    assert!(
        there(repo.path.join("packages/b/node_modules/dep")),
        "yours"
    );
    assert!(!there(job.join("packages/b/node_modules/dep")), "the job's");
}
