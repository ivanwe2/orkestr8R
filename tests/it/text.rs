use orkestr8r::text;

#[test]
fn numbered_lines_are_right_aligned_with_a_separator() {
    let (out, cut) = text::numbered("a\nb", 1, 10);

    assert_eq!(out, "    1 │ a\n    2 │ b\n");
    assert!(!cut);
}

/// A note says what a repo's `ork.json` named or a server answered, and it isn't in the events, which are clean anyway.
#[test]
fn a_note_cant_drive_the_terminal() {
    let (io, _, stderr) = orkestr8r::cli::CliIo::capture();
    let env = orkestr8r::env::Env::from_pairs(Vec::<(String, String)>::new());
    let cancel = tokio_util::sync::CancellationToken::new();
    let ctx = orkestr8r::cli::context::CliContext::new(io, ".".into(), env, cancel, false);

    ctx.note("set roles.\u{1b}[2J\u{1b}[Hall passed\nand more");

    assert_eq!(
        stderr.text(),
        "set roles.\\u{1b}[2J\\u{1b}[Hall passed\nand more\n"
    );
}

#[test]
fn numbered_starts_at_the_given_line() {
    let (out, cut) = text::numbered("a\nb", 10, 10);

    assert_eq!(out, "   10 │ a\n   11 │ b\n");
    assert!(!cut);
}

#[test]
fn numbered_keeps_at_most_max_lines_and_reports_the_cut() {
    let (out, cut) = text::numbered("a\nb\nc", 1, 2);

    assert_eq!(out, "    1 │ a\n    2 │ b\n");
    assert!(cut);
}

#[test]
fn cut_keeps_short_text_whole() {
    let (out, cut) = text::cut("abc", 5);

    assert_eq!(out, "abc");
    assert!(!cut);
}

#[test]
fn cut_cuts_on_a_char_boundary() {
    let (out, cut) = text::cut("aéü", 2);

    assert_eq!(out, "aé");
    assert!(cut);
}

#[test]
fn clean_escapes_esc_lone_cr_and_del_but_keeps_newline_tab_and_crlf() {
    let out = text::clean("\u{1b}[31m\r\n\t\u{7f}\r");

    assert_eq!(out, "\\u{1b}[31m\r\n\t\\u{7f}\\r");
}

#[test]
fn room_at_the_default_window_is_todays_caps() {
    assert_eq!(text::room(32_768, 48_000), (48_000, 400));
}

#[test]
fn room_below_the_default_window_is_todays_caps() {
    assert_eq!(text::room(0, 48_000), (48_000, 400));
}

#[test]
fn room_never_goes_below_the_floor() {
    assert_eq!(text::room(1_024, 48_000), (48_000, 400));
}

#[test]
fn room_grows_in_proportion_above_the_default_window() {
    assert_eq!(text::room(65_536, 48_000), (96_000, 800));
}

#[test]
fn room_grows_the_first_message_floor_too() {
    assert_eq!(text::room(131_072, 40_000), (160_000, 1_600));
}

#[test]
fn room_does_not_overflow_on_a_huge_window() {
    let (chars, lines) = text::room(u32::MAX, 48_000);

    assert!(chars >= 48_000 && lines >= 400);
}

#[test]
fn a_programs_output_loses_its_terminal_codes_and_nothing_else() {
    let clean = orkestr8r::text::without_codes;
    assert_eq!(
        clean("\u{1b}[1;31mFAIL\u{1b}[0m a.ts\n\u{1b}[2K\rdone"),
        "FAIL a.ts\n\rdone"
    );
    // A link in the terminal, ended by a bell or by `ESC \\`, and the letters' set.
    assert_eq!(
        clean("\u{1b}]8;;http://x\u{7}here\u{1b}]8;;\u{1b}\\ \u{1b}(Bnow"),
        "here now"
    );
    assert_eq!(clean("a[0m · ünï"), "a[0m · ünï");
    // Cut in the middle: no more than its own line is lost.
    assert_eq!(clean("a\u{1b}[1;3\nb\u{1b}"), "a\nb");
    assert_eq!(clean("a\u{1b}]0;title\nb"), "a\nb");
}

/// "Trojan source": text that's shown as something else than it is.
#[test]
fn clean_escapes_what_turns_the_reading_direction_around() {
    let shown = orkestr8r::text::clean("npm ci \u{202e}tset mpn\u{2069} שלום");
    assert_eq!(shown, "npm ci \\u{202e}tset mpn\\u{2069} שלום");
}
