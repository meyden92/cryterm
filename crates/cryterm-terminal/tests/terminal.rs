use cryterm_terminal::{Terminal, TerminalEvent, TerminalSize};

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
