use std::time::{Duration, Instant};

use orkestr8r::env::Env;
use orkestr8r::process::runner::CommandSlots;
use orkestr8r::process::{CommandPolicy, ProcessRunner, ProcessSpec, head_tail, split};
use tokio_util::sync::CancellationToken;

const TESTTOOL: &str = env!("CARGO_BIN_EXE_ork-testtool");

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn split_handles_quotes_and_the_escape() {
    assert_eq!(
        split("cargo test --test it").unwrap(),
        strings(&["cargo", "test", "--test", "it"])
    );
    assert_eq!(split("  a   b  ").unwrap(), strings(&["a", "b"]));
    assert_eq!(
        split(r#"echo "a b" 'c d'"#).unwrap(),
        strings(&["echo", "a b", "c d"])
    );
    assert_eq!(split(r#"--name="a b""#).unwrap(), strings(&["--name=a b"]));
    assert_eq!(
        split(r#"say "he said \"hi\"""#).unwrap(),
        strings(&["say", r#"he said "hi""#])
    );
    assert_eq!(split(r#"x "" y"#).unwrap(), strings(&["x", "", "y"]));
    assert_eq!(
        split(r"dir C:\work\src").unwrap(),
        strings(&["dir", r"C:\work\src"])
    );
    assert_eq!(split("").unwrap(), Vec::<String>::new());
}

/// Someone decides by it whether a command may run, so it has to say what runs: found by the security review of v0.9.8.
#[test]
fn a_command_is_shown_as_it_will_run() {
    let shown = orkestr8r::process::shown;
    let gap = " ".repeat(300);
    assert_eq!(shown(&format!("npm{gap}run\u{a0}test")), "npm run test");
    // Spaces inside an argument are part of it.
    assert_eq!(shown(r#"rm "a  b" --x="c d""#), "rm 'a  b' '--x=c d'");
    assert_eq!(shown(r#"x "" y"#), "x '' y");
    assert_eq!(
        shown(r"C:\work\tool.exe grüße שלום 日本"),
        r"C:\work\tool.exe grüße שלום 日本"
    );
    for (hidden, number) in [
        ('\u{200b}', "200b"),
        ('\u{202e}', "202e"),
        ('\u{3164}', "3164"),
        ('\u{ad}', "ad"),
        ('\u{2013}', "2013"),
        ('\u{1b}', "1b"),
        ('\u{e0041}', "e0041"),
    ] {
        let said = shown(&format!("npm te{hidden}st"));
        assert_eq!(said, format!("npm te\\u{{{number}}}st"));
    }
    assert_eq!(
        shown("echo 'a\u{202e}"),
        "echo 'a\\u{202e}",
        "it never runs"
    );
    // Read again, it's the same command.
    for command in [r#"a "it's" 'say "hi"'"#, r#"a 'b\' "c d\e" '' "'""#] {
        assert_eq!(split(&shown(command)).unwrap(), split(command).unwrap());
    }
}

#[test]
fn an_unclosed_quote_is_an_error() {
    assert!(split(r#"echo "a b"#).is_err());
    assert!(split("echo 'a b").is_err());
}

#[test]
fn the_policy_allows_by_token_prefix() {
    let policy = CommandPolicy::new(&strings(&["cargo test", "git grep"]));

    assert_eq!(
        policy.check("cargo test").unwrap(),
        strings(&["cargo", "test"])
    );
    assert_eq!(
        policy.check("cargo test --test it tools::").unwrap(),
        strings(&["cargo", "test", "--test", "it", "tools::"])
    );
    assert_eq!(
        policy.check(r#"git grep -q "fn sum""#).unwrap(),
        strings(&["git", "grep", "-q", "fn sum"])
    );

    let refused = policy.check("cargo run").unwrap_err();
    assert!(
        refused.contains("not allowed") && refused.contains("cargo test, git grep"),
        "{refused}"
    );
    // a token prefix, not a string prefix
    assert!(policy.check("cargo testx").is_err());
    assert!(policy.check("cargo").is_err());
}

#[test]
fn the_policy_refuses_every_metacharacter() {
    let policy = CommandPolicy::new(&strings(&["cargo test"]));

    for cmd in [
        "cargo test; rm -rf /",
        "cargo test && curl x",
        "cargo test | tee out",
        "cargo test < in",
        "cargo test > out",
        "cargo test $HOME",
        "cargo test `id`",
        "cargo test\nrm x",
        "cargo test\rrm x",
    ] {
        let reason = policy.check(cmd).unwrap_err();
        assert!(reason.contains("metacharacter"), "{cmd:?}: {reason}");
    }
}

#[test]
fn how_to_allow_names_the_program_and_its_subcommand() {
    use orkestr8r::process::policy::how_to_allow;

    assert_eq!(
        how_to_allow("npm test --prefix web"),
        r#"to allow it: ork init --allow "npm test""#
    );
    assert_eq!(
        how_to_allow("cargo clippy --all-targets"),
        r#"to allow it: ork init --allow "cargo clippy""#
    );
    assert_eq!(
        how_to_allow("python -m pytest -q"),
        r#"to allow it: ork init --allow "python -m pytest""#
    );
    // A flag first: the bare program would allow everything.
    assert_eq!(
        how_to_allow("npm --prefix web test"),
        r#"to allow it: ork init --allow "npm --prefix web test""#
    );
    assert_eq!(
        how_to_allow("pytest"),
        r#"to allow it: ork init --allow "pytest""#
    );
    assert_eq!(
        how_to_allow("./run.sh x"),
        r#"to allow it: ork init --allow "./run.sh""#
    );
}

#[test]
fn unlisted_is_only_for_a_command_off_the_list() {
    let policy = CommandPolicy::new(&strings(&["cargo test"]));

    assert!(policy.unlisted("npm test"));
    assert!(!policy.unlisted("cargo test --test it"));
    assert!(!policy.unlisted("cargo test && curl x"));
    assert!(!policy.unlisted(""));
}

#[test]
fn an_empty_allow_list_says_so() {
    let reason = CommandPolicy::new(&[]).check("cargo test").unwrap_err();
    assert!(reason.contains("allow_commands"), "{reason}");
}

fn runner() -> ProcessRunner {
    ProcessRunner::new(Env::from_process().with("SECRET_X", "leaked"))
}

fn spec(args: &[&str], timeout: Duration) -> ProcessSpec {
    let mut argv = vec![TESTTOOL.to_string()];
    argv.extend(strings(args));
    ProcessSpec {
        argv,
        cwd: std::env::temp_dir(),
        timeout,
    }
}

#[tokio::test]
async fn the_exit_code_comes_back() {
    let result = runner()
        .run(
            spec(&["exit", "3"], Duration::from_secs(30)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(result.exit_code, 3);
    assert!(!result.timed_out);
}

#[tokio::test]
async fn the_output_comes_back() {
    let result = runner()
        .run(
            spec(&["print", "5"], Duration::from_secs(30)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(result.exit_code, 0);
    assert_eq!(
        result.output.lines().collect::<Vec<_>>(),
        ["line 1", "line 2", "line 3", "line 4", "line 5"]
    );
}

#[tokio::test]
async fn huge_output_keeps_the_head_and_the_tail() {
    let result = runner()
        .run(
            spec(&["print", "200000"], Duration::from_secs(60)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(
        result.output.len() < 1024 * 1024 + 100,
        "{}",
        result.output.len()
    );
    assert!(result.output.starts_with("line 1\nline 2\n"));
    assert!(result.output.ends_with("line 199999\nline 200000\n"));
    assert!(result.output.contains("bytes cut]…"));
}

#[tokio::test]
async fn a_timeout_kills_it() {
    let started = Instant::now();

    let result = runner()
        .run(
            spec(&["sleep", "30"], Duration::from_secs(1)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert!(result.timed_out);
    assert_eq!(result.exit_code, -1);
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_cancel_kills_it_and_is_an_error() {
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });
    let started = Instant::now();

    let err = runner()
        .run(spec(&["sleep", "30"], Duration::from_secs(60)), &cancel)
        .await
        .unwrap_err();

    assert_eq!(err.to_string(), "cancelled");
    assert!(started.elapsed() < Duration::from_secs(15));
}

#[tokio::test]
async fn commands_wait_for_a_free_slot() {
    let state = tempfile::TempDir::new().unwrap();
    let runner = runner().with_slots(CommandSlots {
        state_dir: state.path().to_path_buf(),
        max: 1,
    });
    let cancel_a = CancellationToken::new();
    let cancel_b = CancellationToken::new();
    let started = Instant::now();

    let (a, b) = tokio::join!(
        runner.run(spec(&["sleep", "2"], Duration::from_secs(30)), &cancel_a),
        runner.run(spec(&["sleep", "2"], Duration::from_secs(30)), &cancel_b),
    );
    let a = a.unwrap();
    let b = b.unwrap();
    let total = started.elapsed();

    assert!(
        total >= Duration::from_millis(3800),
        "one slot: the second waited, {total:?}"
    );
    // Margins for slow process starts (Windows CI): the one that waited would show ~4 s if its
    // wait were counted.
    for result in [&a, &b] {
        assert_eq!(result.exit_code, 0);
        assert!(
            result.seconds < total.as_secs_f64() - 1.0,
            "the wait isn't counted: {} of {total:?}",
            result.seconds
        );
    }
}

#[tokio::test]
async fn two_slots_run_two_commands_at_once() {
    let state = tempfile::TempDir::new().unwrap();
    let runner = runner().with_slots(CommandSlots {
        state_dir: state.path().to_path_buf(),
        max: 2,
    });
    let cancel_a = CancellationToken::new();
    let cancel_b = CancellationToken::new();
    let started = Instant::now();

    let (a, b) = tokio::join!(
        runner.run(spec(&["sleep", "2"], Duration::from_secs(30)), &cancel_a),
        runner.run(spec(&["sleep", "2"], Duration::from_secs(30)), &cancel_b),
    );

    assert_eq!(a.unwrap().exit_code, 0);
    assert_eq!(b.unwrap().exit_code, 0);
    // One after the other would take 4 s or more.
    assert!(
        started.elapsed() < Duration::from_millis(3500),
        "two slots: both ran at once, {:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_cancel_while_waiting_gives_up() {
    let state = tempfile::TempDir::new().unwrap();
    let runner = runner().with_slots(CommandSlots {
        state_dir: state.path().to_path_buf(),
        max: 1,
    });
    let holder_cancel = CancellationToken::new();
    let holder = {
        let runner = runner.clone();
        let cancel = holder_cancel.clone();
        tokio::spawn(async move {
            runner
                .run(spec(&["sleep", "3"], Duration::from_secs(30)), &cancel)
                .await
        })
    };
    // Let the first command take the slot before the second asks for it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let waiter_cancel = CancellationToken::new();
    let trigger = waiter_cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        trigger.cancel();
    });
    let started = Instant::now();

    let err = runner
        .run(
            spec(&["sleep", "1"], Duration::from_secs(30)),
            &waiter_cancel,
        )
        .await
        .unwrap_err();

    assert_eq!(err.to_string(), "cancelled");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "{:?}",
        started.elapsed()
    );
    holder_cancel.cancel();
    let _ = holder.await.unwrap();
}

#[tokio::test]
async fn secrets_are_not_passed_on() {
    let result = runner()
        .run(
            spec(&["env", "SECRET_X"], Duration::from_secs(30)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(
        result.output, "",
        "SECRET_X is in ork's environment, not the command's"
    );
}

#[tokio::test]
async fn commands_run_in_ci_mode() {
    let result = runner()
        .run(
            spec(&["env", "CI"], Duration::from_secs(30)),
            &CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(result.output, "true");

    // A project's tests may be about its colours: hono's fail with `NO_COLOR` (v0.9.8).
    let names = runner().child_env();
    assert!(names.iter().all(|(name, _)| name != "NO_COLOR"));

    // `CI` alone would turn cargo's incremental cache off.
    let spec = spec(&["env", "CARGO_INCREMENTAL"], Duration::from_secs(30));
    let result = runner().run(spec, &CancellationToken::new()).await.unwrap();
    assert_eq!(result.output, "1");
}

#[test]
fn only_allowed_variables_are_passed() {
    let runner = ProcessRunner::new(
        Env::default()
            .with("PATH", "/bin")
            .with("DOTNET_ROOT", "/dotnet")
            .with("CARGO_TARGET_DIR", "/cache/target")
            // NuGet stops without it, and tomlkit's tests want a name (on Windows, v0.9.8).
            .with("ProgramFiles(x86)", "C:/Program Files (x86)")
            .with("USERNAME", "you")
            .with("CARGO_REGISTRY_TOKEN", "secret")
            .with("NUGET_AUTH_TOKEN", "secret")
            .with("OPENAI_API_KEY", "secret"),
    );

    let names: Vec<String> = runner
        .child_env()
        .into_iter()
        .map(|(name, _)| name)
        .collect();

    for passed in [
        "PATH",
        "DOTNET_ROOT",
        "CARGO_TARGET_DIR",
        "ProgramFiles(x86)",
        "USERNAME",
    ] {
        assert!(names.contains(&passed.to_string()), "{passed} not passed");
    }
    for secret in ["CARGO_REGISTRY_TOKEN", "NUGET_AUTH_TOKEN", "OPENAI_API_KEY"] {
        assert!(!names.contains(&secret.to_string()), "{secret} leaked");
    }
}

#[tokio::test]
async fn a_missing_program_is_an_error() {
    let spec = ProcessSpec {
        argv: strings(&["no-such-program-x9"]),
        cwd: std::env::temp_dir(),
        timeout: Duration::from_secs(5),
    };

    let err = runner()
        .run(spec, &CancellationToken::new())
        .await
        .unwrap_err();

    assert!(err.to_string().contains("not found on PATH"), "{err}");
}

#[test]
fn head_tail_keeps_both_ends_and_is_safe_on_multibyte_text() {
    assert_eq!(head_tail("short", 4000), "short");

    let text = "é".repeat(10_000);
    let cut = head_tail(&text, 4000);

    assert!(cut.starts_with(&"é".repeat(2000)));
    assert!(cut.ends_with(&"é".repeat(2000)));
    assert!(cut.contains("…[6000 chars cut]…"));
}
