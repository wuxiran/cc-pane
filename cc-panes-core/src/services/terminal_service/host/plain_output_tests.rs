use super::*;

#[test]
fn issue64_plain_keeps_normal_text_and_unicode_cursor_cells() {
    let mut b = OutputBuffer::new(64, 65536);
    b.push("Working on a real report\r\n中文e\u{301}\x1b[2D好");
    assert_eq!(b.get_recent(0), ["Working on a real report", "中 好"]);
}

#[test]
fn issue64_plain_bounds_history_and_unterminated_osc() {
    let mut b = OutputBuffer::with_size(3, 12, 20, 2);
    for _ in 0..100 {
        b.push("abcd\r\n");
    }
    b.push("\x1b]52;c;");
    b.push(&"x".repeat(100_000));
    b.push("\x07tail");
    assert!(b.get_recent(0).len() <= 3);
    assert!(b.get_recent(0).join("").len() <= 12);
    assert_eq!(b.get_recent(1), ["tail"]);
}

#[test]
fn issue64_plain_screen_clear_and_alternate_restore() {
    let mut b = OutputBuffer::new(64, 65536);
    b.push("original\x1b[?1049hspinner\r\x1b[2Kdone");
    assert_eq!(b.get_recent(0), ["done"]);
    b.push("\x1b[?1049l");
    assert_eq!(b.get_recent(0), ["original"]);
    b.push("\x1b[2J\x1b[Hfinal");
    assert_eq!(b.get_recent(0), ["final"]);
}

#[test]
fn issue64_plain_wrap_resize_sgr_and_wide_overwrite() {
    let mut b = OutputBuffer::with_size(64, 65536, 4, 3);
    b.push("abcd\x1b[31m\x1b[0mef");
    assert_eq!(b.get_recent(0), ["abcd", "ef"]);
    b.resize(8, 4);
    b.push("\x1b[2J\x1b[H中文\rA");
    assert_eq!(b.get_recent(0), ["A 文"]);
    b.push("\r\x1b[2Kdone\r\nnext");
    assert_eq!(b.get_recent(0), ["done", "next"]);
}

#[test]
fn issue64_plain_height_shrink_preserves_latest_output_and_history() {
    let mut b = OutputBuffer::with_size(64, 65536, 80, 3);
    b.push("old\r\nmiddle\r\nFINAL");
    b.resize(80, 2);
    assert_eq!(b.get_recent(0), ["old", "middle", "FINAL"]);
    assert_eq!(b.screen.history.front().map(String::as_str), Some("old"));
    b.push("!");
    assert_eq!(b.get_recent(1), ["FINAL!"]);

    let mut b = OutputBuffer::with_size(64, 65536, 80, 10);
    b.push("first\r\nlast");
    b.resize(80, 2);
    assert!(
        b.screen.history.is_empty(),
        "discard unused bottom rows first"
    );
    assert_eq!(b.get_recent(0), ["first", "last"]);
}

#[test]
fn issue64_plain_width_shrink_keeps_unicode_and_cursor_append() {
    for text in ["abcdefgh", "a中文e\u{301}z", "中文"] {
        for width in [1, 2, 3, 4] {
            let mut b = OutputBuffer::with_size(64, 65536, 8, 8);
            b.push(text);
            b.resize(width, 8);
            assert_eq!(b.get_recent(0).concat(), text);
            assert!(b
                .screen
                .cells
                .iter()
                .all(|row| row.len() <= usize::from(width)));
            b.resize(16, 8);
            assert_eq!(b.get_recent(0).concat(), text);
            b.push("!");
            assert_eq!(b.get_recent(0).concat(), format!("{text}!"));
        }
    }
}

#[test]
fn issue64_plain_resize_keeps_pending_wrap_on_last_character() {
    let mut b = OutputBuffer::with_size(64, 65536, 4, 3);
    b.push("abcd");
    b.resize(4, 2);
    b.push("e");
    assert_eq!(b.get_recent(0), ["abcd", "e"]);
}

#[test]
fn issue64_plain_resize_alternate_does_not_pollute_main_history() {
    let mut b = OutputBuffer::with_size(64, 65536, 8, 4);
    b.push("old\r\n中文e\u{301}\x1b[?1049hALTERNATE\r\nnoise");
    b.resize(2, 2);
    assert!(b.screen.history.iter().all(|line| !line.contains("ALT")));
    b.push("\x1b[?1049l!");
    assert_eq!(b.get_recent(0).concat(), "old中文e\u{301}!");
    b.resize(8, 4);
    assert_eq!(b.get_recent(0).concat(), "old中文e\u{301}!");
    assert!(b.screen.cells.iter().all(|row| row.len() <= 8));
}

#[test]
fn issue64_plain_resize_stays_bounded() {
    let mut b = OutputBuffer::with_size(4, 16, 80, 24);
    for _ in 0..100 {
        b.push("abcdefghijklmnop\r\n");
        b.resize(1, 1);
        b.resize(80, 24);
    }
    assert!(b.screen.history.len() <= 4);
    assert!(b.screen.history_bytes <= 16);
    assert!(b.get_recent(0).concat().len() <= 16);
    assert!(b.screen.cells.len() <= 24);
}

#[test]
fn issue64_plain_survives_split_utf8_and_escape_at_every_byte() {
    let data = "before\r\n中文\x1b[1A\r\x1b[J最终答案".as_bytes();
    let mut b = OutputBuffer::new(64, 65536);
    for byte in data {
        b.parser.advance(&mut b.screen, std::slice::from_ref(byte));
    }
    assert_eq!(b.get_recent(0), ["最终答案"]);
}

#[test]
fn issue64_plain_redraw_flood_has_bounded_history_and_current_screen() {
    let mut b = OutputBuffer::with_size(100, 4096, 80, 24);
    for i in 0..20_000 {
        b.push(&format!("\r\x1b[2Kframe {i} 中文\x1b[32m\x1b[0m"));
    }
    assert_eq!(b.get_recent(0), ["frame 19999 中文"]);
    for _ in 0..20_000 {
        b.push("log line with content\r\n");
    }
    assert!(b.screen.history.len() <= 100);
    assert!(b.screen.history_bytes <= 4096);
    assert!(b.screen.cells.len() <= 24);
    assert!(b.get_recent(0).len() <= 100);
    assert!(b.get_recent(0).iter().map(String::len).sum::<usize>() <= 4096);
}
