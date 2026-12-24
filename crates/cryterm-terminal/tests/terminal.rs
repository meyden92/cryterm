use cryterm_terminal::{Terminal, TerminalEvent, TerminalSettings, TerminalSize};
use cryterm_ui::terminal_themes;

fn size(columns: u16, rows: u16) -> TerminalSize {
    TerminalSize {
        columns,
        rows,
        pixel_width: columns.saturating_mul(8),
        pixel_height: rows.saturating_mul(16),
    }
}

fn terminal(columns: u16, rows: u16) -> Terminal {
    Terminal::new(size(columns, rows))
}

/// All replies to `request`, joined.
fn reply(terminal: &mut Terminal, request: &str) -> String {
    let replies: Vec<u8> = terminal
        .feed(request.as_bytes())
        .into_iter()
        .flat_map(|event| match event {
            TerminalEvent::Reply(bytes) => bytes,
            other => panic!("expected a reply, got {other:?}"),
        })
        .collect();
    String::from_utf8(replies).expect("replies are ASCII")
}

#[test]
fn shows_the_visible_lines_without_trailing_spaces() {
    let mut terminal = terminal(10, 3);
    terminal.feed(b"one  \r\n  two\r\nthree\r\nfour");
    assert_eq!(terminal.screen_text(), "  two\nthree\nfour");
}

#[test]
fn restores_the_screen_when_a_full_screen_program_ends() {
    let mut terminal = terminal(20, 2);
    terminal.feed(b"$ vim");
    terminal.feed(b"\x1b[?1049h\x1b[Heditor");
    assert_eq!(terminal.screen_text(), "editor\n");
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.screen_text(), "$ vim\n");
}

#[test]
fn joins_a_character_split_across_two_chunks() {
    let mut terminal = terminal(10, 1);
    let crab = "🦀".as_bytes();
    terminal.feed(&crab[..2]);
    terminal.feed(&crab[2..]);
    terminal.feed(&"ü".as_bytes()[..1]);
    terminal.feed(&"ü".as_bytes()[1..]);
    assert_eq!(terminal.screen_text(), "🦀ü");
}

#[test]
fn shows_replacement_characters_for_invalid_utf_8() {
    let mut terminal = terminal(10, 1);
    terminal.feed(b"a\xffb\xe2\x82c");
    assert_eq!(terminal.screen_text(), "a\u{fffd}b\u{fffd}c");
}

#[test]
fn survives_binary_data_and_random_sequences_at_any_size() {
    // A fixed linear congruential generator, so that a failure is repeatable.
    let mut state = 7u32;
    let mut random = move |limit: usize| {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as usize % limit
    };
    let fragments: [&[u8]; 12] = [
        b"\x1b[",
        b"\x1b]0;",
        b"\x1b]52;c;",
        b"9999999",
        b";",
        b"hHlLmABCDJKLMPSTXrnbt@",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?6h",
        "🦀e\u{301}漢".as_bytes(),
        b"\x07\x08\t\r\n\x0b\x0c",
        b"\x1b#8\x1bD\x1bM\x1b7\x1b8\x1bc",
    ];
    let mut terminal = terminal(80, 24);
    for step in 0..20_000 {
        if random(2) == 0 {
            terminal.feed(fragments[random(fragments.len())]);
        } else {
            terminal.feed(&[random(256) as u8]);
        }
        if step % 50 == 0 {
            terminal.resize(size(random(90) as u16, random(30) as u16));
            terminal.screen_text();
        }
    }
    terminal.resize(size(80, 24));
    terminal.feed(b"\x18\x1bcalive");
    assert!(terminal.screen_text().starts_with("alive\n"));
}

#[test]
fn keeps_the_columns_aligned_after_wide_characters_and_emojis() {
    let mut terminal = terminal(20, 1);
    for (text, column) in [("漢字", 5), ("🦀", 3), ("e\u{301}", 2), ("a", 2)] {
        terminal.feed(b"\x1b[2K\r");
        terminal.feed(text.as_bytes());
        assert_eq!(
            reply(&mut terminal, "\x1b[6n"),
            format!("\x1b[1;{column}R"),
            "the cursor column after {text}"
        );
        terminal.feed(b"|");
        assert_eq!(terminal.screen_text(), format!("{text}|"));
    }
}

#[test]
fn answers_what_programs_ask() {
    let mut terminal = terminal(80, 24);
    for (request, answer) in [
        ("\x1b[c", "\x1b[?6c"),
        ("\x1b[5n", "\x1b[0n"),
        ("\x1b[3;7H\x1b[6n", "\x1b[3;7R"),
        // vim: is this mode supported?
        ("\x1b[?2004$p", "\x1b[?2004;2$y"),
        ("\x1b[18t", "\x1b[8;24;80t"),
        ("\x1b[14t", "\x1b[4;384;640t"),
        // A color the program has set, then the 256 color cube.
        (
            "\x1b]4;1;rgb:12/34/56\x07\x1b]4;1;?\x07",
            "\x1b]4;1;rgb:1212/3434/5656\x07",
        ),
        ("\x1b]4;196;?\x07", "\x1b]4;196;rgb:ffff/0000/0000\x07"),
        (
            "\x1b]11;#102030\x1b\\\x1b]11;?\x1b\\",
            "\x1b]11;rgb:1010/2020/3030\x1b\\",
        ),
    ] {
        assert_eq!(reply(&mut terminal, request), answer, "to {request:?}");
    }
}

#[test]
fn answers_with_the_colors_of_the_theme_and_those_a_program_has_set() {
    let mut terminal = terminal(80, 24);
    terminal.feed(b"\x1b]4;1;#010203\x07");
    terminal.set_settings(TerminalSettings {
        colors: &terminal_themes::ONE_DARK,
        ..Default::default()
    });
    for (request, color) in [
        ("4;1", "0101/0202/0303"),
        ("4;2", "9898/c3c3/7979"),
        ("10", "abab/b2b2/bfbf"),
        ("11", "2828/2c2c/3434"),
        ("12", "5252/8b8b/ffff"),
    ] {
        assert_eq!(
            reply(&mut terminal, &format!("\x1b]{request};?\x07")),
            format!("\x1b]{request};rgb:{color}\x07")
        );
    }
}

#[test]
fn reports_titles_without_control_characters_and_at_most_256_characters_long() {
    let mut terminal = terminal(80, 24);
    let titles = |events: Vec<TerminalEvent>| match events.as_slice() {
        [TerminalEvent::TitleChanged(title)] => title.clone(),
        other => panic!("expected one title, got {other:?}"),
    };
    assert_eq!(
        titles(terminal.feed("\x1b]0;~/größe\x07".as_bytes())),
        Some("~/größe".into())
    );
    // U+009B is the 8 bit form of the sequence that starts with ESC [.
    assert_eq!(
        titles(terminal.feed("\x1b]2;a\u{9b}31mb\u{7f}c\x07".as_bytes())),
        Some("a31mbc".into())
    );
    let long = format!("\x1b]2;{}\x07", "ü".repeat(100_000));
    assert_eq!(
        titles(terminal.feed(long.as_bytes())),
        Some("ü".repeat(256))
    );
    assert_eq!(titles(terminal.feed(b"\x1b]2;\x07")), None);
}

#[test]
fn stores_only_the_part_of_a_title_it_reports() {
    let mut terminal = terminal(80, 24);
    // The program can push the stored title thousands of times.
    let title = format!("\x1b]2;{}\x07\x1b[22t", "ü".repeat(1_000));
    terminal.feed(title.as_bytes());
    terminal.feed(b"\x1b]2;other\x07");
    assert_eq!(
        terminal.feed(b"\x1b[23t"),
        [TerminalEvent::TitleChanged(Some("ü".repeat(256)))]
    );
}

#[test]
fn reports_the_bell() {
    assert_eq!(terminal(80, 24).feed(b"\x07"), [TerminalEvent::Bell]);
}

#[test]
fn ignores_sequences_that_read_or_write_the_clipboard() {
    let mut terminal = terminal(80, 24);
    for sequence in ["\x1b]52;c;aGk=\x07", "\x1b]52;c;?\x07", "\x1b]52;p;?\x1b\\"] {
        assert_eq!(terminal.feed(sequence.as_bytes()), [], "{sequence:?}");
    }
}

#[test]
fn shows_a_synchronized_update_that_the_program_never_finishes() {
    let mut terminal = terminal(10, 1);
    terminal.feed(b"\x1b[?2026hhello");
    assert_eq!(terminal.screen_text(), "hello");
}

#[test]
fn is_never_smaller_than_two_columns_and_one_row() {
    let mut terminal = terminal(0, 0);
    terminal.feed("🦀".as_bytes());
    assert_eq!(terminal.screen_text(), "🦀");
    terminal.resize(size(10, 2));
    terminal.resize(size(1, 0));
    assert_eq!(reply(&mut terminal, "\x1b[18t"), "\x1b[8;1;2t");
}

#[test]
fn keeps_ten_thousand_lines_that_scrolled_away() {
    let mut terminal = terminal(10, 1);
    for line in 0..=10_001 {
        terminal.feed(format!("\r\n{line}").as_bytes());
    }
    // A taller screen pulls lines back out of the history.
    terminal.resize(size(10, 20_000));
    let text = terminal.screen_text();
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    assert_eq!(lines.len(), 10_001);
    assert_eq!(lines.first(), Some(&"1"));
}

#[test]
fn ignores_what_a_control_sequence_holds_beyond_4_kib() {
    // Titles lose their control characters, so only the end can be left over.
    let filler = "\u{80}".repeat(3_000);
    // The parser lets these bytes stand between ESC and what follows it.
    for start in [
        "\x1b]",
        "\x1b\x1b]",
        "\x1b\0\x7f]",
        "\x1b\u{ff}]",
        "\x1bPq\x1b]",
    ] {
        for end in ["\x07", "\x1b\\", "\x18", "\x1a"] {
            let mut terminal = terminal(20, 1);
            let sequence = format!("{start}2;{filler}title{end}");
            let mut events = Vec::new();
            for chunk in sequence.as_bytes().chunks(7) {
                events.extend(terminal.feed(chunk));
            }
            assert_eq!(
                events,
                [TerminalEvent::TitleChanged(None)],
                "{start:?} to {end:?}"
            );
            // What follows is ordinary output again, however long it is.
            terminal.feed(format!("{}\r]2;done", "x".repeat(5_000)).as_bytes());
            assert!(terminal.screen_text().starts_with("]2;done"));
        }
    }
}

#[test]
fn keeps_the_start_of_a_title_wherever_it_is_cut() {
    for offset in 0..4 {
        let mut terminal = terminal(80, 24);
        let title = format!("{}{}", "x".repeat(offset), "🦀".repeat(2_000));
        let start: String = title.chars().take(256).collect();
        assert_eq!(
            terminal.feed(format!("\x1b]2;{title}\x07").as_bytes()),
            [TerminalEvent::TitleChanged(Some(start))]
        );
    }
}

#[test]
fn keeps_at_most_16_combining_characters_per_cell() {
    let accent = "\u{301}";
    for (setup, base) in [
        ("\x1b[1;4H", "e"),
        ("\x1b[1;4H", "漢"),
        // At the end of the line, where the next character wraps.
        ("\x1b[1;10H", "e"),
        ("\x1b[1;9H", "漢"),
    ] {
        let mut terminal = terminal(10, 1);
        terminal.feed(format!("{setup}{base}").as_bytes());
        for _ in 0..5 {
            // Directly, repeated, and after the cursor has left and returned.
            let output = format!("{}\x1b[50b\x1b7\x1b[1;1Hx\x1b8", accent.repeat(10));
            terminal.feed(output.as_bytes());
        }
        let text = terminal.screen_text();
        assert_eq!(text.matches(accent).count(), 16, "{setup:?} {base}");
    }
    let mut terminal = terminal(10, 1);
    let flag = "🏴\u{e0067}\u{e0062}\u{e0065}\u{e006e}\u{e0067}\u{e007f}";
    terminal.feed(flag.as_bytes());
    assert_eq!(terminal.screen_text(), flag);
}

/// Numbered lines, each on a line of its own.
fn numbered(numbers: std::ops::RangeInclusive<usize>) -> String {
    numbers.map(|number| format!("\r\n{number}")).collect()
}

#[test]
fn scrolls_through_ten_thousand_earlier_lines() {
    let mut terminal = terminal(10, 2);
    terminal.feed(numbered(1..=10_005).as_bytes());
    assert_eq!(terminal.screen_text(), "10004\n10005");
    terminal.scroll(1);
    assert_eq!(terminal.screen_text(), "10003\n10004");
    terminal.scroll(9_998);
    assert_eq!(terminal.screen_text(), "5\n6");
    terminal.scroll(i32::MAX);
    assert_eq!(terminal.screen_text(), "4\n5");
    terminal.scroll(-2);
    assert_eq!(terminal.screen_text(), "6\n7");
    terminal.scroll(i32::MIN);
    assert_eq!(terminal.screen_text(), "10004\n10005");

    terminal.scroll(500);
    terminal.scroll_to_end();
    assert_eq!(terminal.screen_text(), "10004\n10005");
}

#[test]
fn keeps_the_view_in_place_when_output_arrives() {
    // Before and after the history is full.
    for earlier in [100, 20_000] {
        let mut terminal = terminal(10, 5);
        terminal.feed(numbered(1..=earlier).as_bytes());
        terminal.scroll(20);
        let view = terminal.screen_text();
        assert!(view.starts_with(&format!("{}\n", earlier - 24)), "{view}");
        for output in [
            numbered(1..=50),
            // Lines that wrap.
            "x".repeat(200),
            // Scrolling below a fixed first line adds nothing to the history.
            format!("\x1b[2;5r\x1b[5;1H{}", numbered(1..=500)),
            format!("\x1b[5;1H{}", "x".repeat(200)),
            "\x1b[3S\x1b[3;1H\x1b[2M\x1b[2L\x1b[2T".into(),
            "\x1b[r\x1b[3;1H\x1b[2M".into(),
            // The history grows again.
            format!("\x1b[5;1H{}\x1b[3S\x1b[2J", numbered(1..=50)),
        ] {
            terminal.feed(output.as_bytes());
            assert_eq!(terminal.screen_text(), view, "{earlier}, {output:?}");
        }
        terminal.scroll_to_end();
        assert_ne!(terminal.screen_text(), view);
    }
}

#[test]
fn has_no_history_on_the_alternate_screen() {
    let mut terminal = terminal(10, 2);
    terminal.feed(numbered(1..=50).as_bytes());
    terminal.feed(b"\x1b[?1049h\x1b[Hone\r\ntwo\r\nthree");
    terminal.scroll(5);
    assert_eq!(terminal.screen_text(), "two\nthree");
}

/// What the terminal sends for a pasted `text`, without and with bracketed paste.
fn pasted(text: &str) -> [String; 2] {
    ["", "\x1b[?2004h"].map(|mode| {
        let mut terminal = terminal(10, 2);
        terminal.feed(mode.as_bytes());
        String::from_utf8(terminal.paste_bytes(text)).expect("the bytes are UTF-8")
    })
}

#[test]
fn pastes_line_breaks_as_the_enter_key_sends_them() {
    assert_eq!(
        pasted("a\r\nb\nc\rd\n\n\te ü🦀"),
        [
            "a\rb\rc\rd\r\r\te ü🦀",
            "\x1b[200~a\rb\rc\rd\r\r\te ü🦀\x1b[201~",
        ]
    );
}

#[test]
fn pasted_text_cannot_leave_the_bracketed_paste() {
    // The end marker with both spellings of its start, also nested.
    let hostile = "a\x1b[201~b\u{9b}201~c\x1b\x1b[201~[201~\x1b";
    let [_, bracketed] = pasted(hostile);
    assert_eq!(bracketed, "\x1b[200~a[201~b201~c[201~[201~\x1b[201~");
}

#[test]
fn removes_control_characters_from_pasted_text() {
    let controls: String = ('\0'..='\u{9f}')
        .filter(|character| !(' '..='~').contains(character))
        .collect();
    // Of all of them only the tab and the line breaks are left.
    assert_eq!(pasted(&format!("a{controls}b"))[0], "a\t\r\rb");
    assert_eq!(pasted("\x1b\x07"), ["", ""]);
}

#[test]
fn forgets_the_modes_of_a_program_when_it_restarts() {
    let mut terminal = terminal(10, 4);
    terminal.feed(numbered(1..=20).as_bytes());
    // Title stack, color, tab stops, charset, modes, scroll region, and most of
    // them once more on the alternate screen.
    let leftovers = "\x1b]2;old\x07\x1b[22t\x1b]4;1;#010203\x07\x1b[3g\x1b(0\x1b)0\x0e\x1b7\
                     \x1b[4h\x1b[20h\x1b[?1h\x1b[?6h\x1b[?7l\x1b[?25l\x1b[?1000h\x1b[?1004h\
                     \x1b[?1007h\x1b[?2004h\x1b[2;3r";
    terminal.feed(leftovers.as_bytes());
    terminal.feed(b"\x1b[?1049h");
    terminal.feed(leftovers.as_bytes());
    // Longer than what is kept of it.
    terminal.feed(format!("\x1b]2;{}", "x".repeat(5_000)).as_bytes());
    terminal.restart();

    terminal.feed(b"new");
    assert_eq!(terminal.screen_text(), "18\n19\n20\nnew");
    // The end of the OSC is only the bell now, and the title stack is empty.
    assert_eq!(terminal.feed(b"\x07"), [TerminalEvent::Bell]);
    assert_eq!(terminal.feed(b"\x1b[23t"), []);
    assert_eq!(terminal.paste_bytes("text"), b"text");
    for (mode, state) in [
        ("4", 2),
        ("20", 2),
        ("?1", 2),
        ("?6", 2),
        ("?7", 1),
        ("?25", 1),
        ("?1000", 2),
        ("?1004", 2),
        ("?1007", 2),
        ("?1049", 2),
        ("?2004", 2),
    ] {
        assert_eq!(
            reply(&mut terminal, &format!("\x1b[{mode}$p")),
            format!("\x1b[{mode};{state}$y")
        );
    }
    assert_eq!(
        reply(&mut terminal, "\x1b]4;1;?\x07"),
        "\x1b]4;1;rgb:e5e5/6161/6c6c\x07"
    );
    // The charset, also of the saved cursor and of the second slot.
    terminal.feed(b"\x1b8q\x0eq\x0f");
    assert_eq!(terminal.screen_text(), "qq\n19\n20\nnew");
    terminal.feed(b"\r\tx");
    assert_eq!(terminal.screen_text(), "qq      x\n19\n20\nnew");
    // Without a scroll region everything moves up.
    terminal.feed(b"\x1b[4;1H\r\nend");
    assert_eq!(terminal.screen_text(), "19\n20\nnew\nend");
    terminal.scroll(17);
    assert!(terminal.screen_text().starts_with("2\n3\n"));
}

#[test]
fn drops_half_a_character_when_it_restarts() {
    let mut terminal = terminal(10, 2);
    terminal.feed(&"ü".as_bytes()[..1]);
    terminal.restart();
    terminal.feed(b"a");
    assert_eq!(terminal.screen_text(), "a\n");
}

#[test]
fn copies_a_wrapped_line_apart_from_what_follows_a_restart() {
    // The rest of the line has been deleted again.
    let mut terminal = terminal(4, 3);
    terminal.feed(b"abcde\x08\x1b[K");
    terminal.restart();
    terminal.feed(b"$");
    // A wider screen would join the lines.
    terminal.resize(size(8, 3));
    assert_eq!(terminal.screen_text(), "abcd\n$\n");
}

#[test]
fn restarts_below_everything_on_the_screen() {
    for (output, expected) in [
        ("", "$\n\n"),
        ("one\r\n", "one\n$\n"),
        ("one", "one\n$\n"),
        // The cursor is above the last line.
        ("one\r\ntwo\x1b[H", "one\ntwo\n$"),
        ("one\r\ntwo\r\nthree\x1b[H", "two\nthree\n$"),
        // A program may have left a gap on purpose.
        ("one\r\n\r\n", "one\n\n$"),
    ] {
        let mut terminal = terminal(10, 3);
        terminal.feed(output.as_bytes());
        terminal.restart();
        terminal.feed(b"$");
        assert_eq!(terminal.screen_text(), expected, "{output:?}");
    }
}

#[test]
fn names_the_whole_line_with_the_cursor() {
    let mut terminal = terminal(10, 5);
    terminal.feed("earlier\r\n$ less 漢字漢字漢字 end of it".as_bytes());
    let line = "$ less 漢字漢字漢字 end of it";
    assert_eq!(terminal.screen_text().lines().count(), 4, "it wraps twice");
    assert_eq!(terminal.command_line().as_deref(), Some(line));
    // The cursor may be anywhere in it, and its start beyond the screen.
    terminal.feed(b"\x1b[3;2H");
    assert_eq!(terminal.command_line().as_deref(), Some(line));
    terminal.feed(b"\x1b[5;9H\r\n\r\n$ ls   ");
    assert_eq!(terminal.command_line().as_deref(), Some("$ ls"));
    terminal.feed(b"\r\n");
    assert_eq!(terminal.command_line().as_deref(), Some(""));

    terminal.feed(b"$ vim\x1b[?1049h$ reboot");
    assert_eq!(terminal.command_line(), None);
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.command_line().as_deref(), Some("$ vim"));
}

#[test]
fn names_a_line_that_starts_above_the_screen() {
    let mut terminal = terminal(10, 2);
    let line = "0123456789".repeat(5);
    terminal.feed(line.as_bytes());
    terminal.scroll(1);
    assert_eq!(terminal.command_line(), Some(line));
}

/// A new terminal of that many columns with the history of `terminal`.
fn restored(terminal: &mut Terminal, columns: u16) -> Terminal {
    let mut restored = self::terminal(columns, 24);
    restored.show_history(&terminal.history());
    restored
}

#[test]
fn wraps_an_earlier_history_for_the_columns_there_are_now() {
    let mut old = terminal(80, 3);
    let long = "0123456789".repeat(10);
    // A wide character does not fit into the last column.
    let wide = format!("{}漢字", "x".repeat(79));
    // As long as the line, but the next one is another.
    let full = "f".repeat(80);
    let text = format!("one  \r\n\r\n  {long}\r\n{wide}\r\n{full}\r\na\tb\r\ne\u{301}🦀");
    old.feed(format!("{text}\r\n\r\n\r\n").as_bytes());
    assert_eq!(
        restored(&mut old, 200).screen_text().trim_end(),
        format!("one\n\n  {long}\n{wide}\n{full}\na       b\ne\u{301}🦀")
    );
    let expected = [
        "one",
        "",
        &format!("  {}", &long[..38]),
        &long[38..78],
        &long[78..],
        &"x".repeat(40),
        &"x".repeat(39),
        "漢字",
        &"f".repeat(40),
        &"f".repeat(40),
        "a       b",
        "e\u{301}🦀",
    ];
    assert_eq!(
        restored(&mut old, 40).screen_text().trim_end(),
        expected.join("\n")
    );
}

#[test]
fn continues_below_an_earlier_history() {
    let mut old = terminal(80, 3);
    old.feed(b"\x1b[31mone\r\ntwo\x1b[?2004h\r\n");
    let mut new = restored(&mut old, 80);
    new.feed(b"$");
    assert_eq!(new.screen_text().trim_end(), "one\ntwo\n$");
    assert_eq!(new.paste_bytes("text"), b"text");
    // Nothing is left of a terminal that showed nothing.
    assert_eq!(terminal(80, 3).history(), b"");
}

#[test]
fn keeps_the_main_screen_in_the_history_while_a_full_screen_program_runs() {
    let mut terminal = terminal(20, 2);
    terminal.feed(b"one\r\ntwo\r\n$ vim\x1b[?1049h\x1b[H\x1b[31meditor\x1b[2;3Hx");
    let screen = terminal.screen_text();
    assert_eq!(terminal.history(), b"one\r\ntwo\r\n$ vim");
    // The program does not notice it.
    assert_eq!(terminal.screen_text(), screen);
    assert_eq!(reply(&mut terminal, "\x1b[6n"), "\x1b[2;4R");
    terminal.feed(b"\x1b[?1049l");
    assert_eq!(terminal.screen_text(), "two\n$ vim");
}

#[test]
fn cuts_the_oldest_lines_of_a_history_beyond_4_mib() {
    let mut terminal = terminal(200, 24);
    for line in 0..11_000 {
        // A color of its own for each cell makes the most of it.
        let cells: String = (0..40)
            .map(|cell| format!("\x1b[38;2;{};{cell};1m{:05}", line % 256, line))
            .collect();
        terminal.feed(format!("{cells}\r\n").as_bytes());
    }
    let history = terminal.history();
    assert!(history.len() <= 4 * 1024 * 1024, "{}", history.len());
    assert!(history.len() > 4 * 1024 * 1024 - 2_000, "{}", history.len());
    let mut restored = self::terminal(200, 24);
    restored.show_history(&history);
    let newest = "10999".repeat(40);
    assert!(restored.screen_text().trim_end().ends_with(&newest));
}
