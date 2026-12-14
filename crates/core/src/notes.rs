//! Notes widget text: split a plain notes file into display lines and toggle
//! `- [ ]` / `- [x]` checklist items without touching the rest of the file.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// Index of the source line in the file.
    pub src: usize,
    pub text: String,
    /// `Some(done)` for a checklist item.
    pub check: Option<bool>,
}

pub const SAMPLE: &str = "Notes\n- [ ] Click a box to tick it\n- [x] Click elsewhere to edit in Notepad\nPlain lines show as text\n";

fn split_check(line: &str) -> Option<(bool, &str)> {
    let t = line.trim_start();
    let rest = t.strip_prefix("- [").or_else(|| t.strip_prefix("* ["))?;
    let mut ch = rest.chars();
    let mark = ch.next()?;
    let tail = ch.as_str().strip_prefix(']')?;
    let done = match mark {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    Some((done, tail.trim()))
}

/// Non-empty lines in file order.
pub fn lines(text: &str) -> Vec<Line> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(src, l)| match split_check(l) {
            Some((done, t)) => Line {
                src,
                text: t.to_string(),
                check: Some(done),
            },
            None => Line {
                src,
                text: l.trim().to_string(),
                check: None,
            },
        })
        .collect()
}

/// Flip the checkbox on source line `src`. Returns `None` if it is not a checklist line.
pub fn toggle(text: &str, src: usize) -> Option<String> {
    let bom = text.starts_with('\u{feff}');
    let body = text.trim_start_matches('\u{feff}');
    let crlf = body.contains("\r\n");
    let mut out: Vec<String> = body.lines().map(str::to_string).collect();
    let line = out.get_mut(src)?;
    let (done, _) = split_check(line)?;
    let at = line.find('[')? + 1;
    line.replace_range(at..at + 1, if done { " " } else { "x" });
    let mut s = out.join(if crlf { "\r\n" } else { "\n" });
    if body.ends_with('\n') {
        s.push_str(if crlf { "\r\n" } else { "\n" });
    }
    Some(if bom { format!("\u{feff}{s}") } else { s })
}

/// Count `(done, total)` checklist items in `text`.
pub fn progress(text: &str) -> (usize, usize) {
    let mut done = 0;
    let mut total = 0;
    for line in lines(text) {
        if let Some(is_done) = line.check {
            total += 1;
            if is_done {
                done += 1;
            }
        }
    }
    (done, total)
}

fn sanitize_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_nl = false;
    for ch in s.trim().chars() {
        if ch == '\r' || ch == '\n' {
            if !prev_nl {
                out.push(' ');
                prev_nl = true;
            }
        } else {
            out.push(ch);
            prev_nl = false;
        }
    }
    out
}

/// Append a plain note line, preserving BOM and CRLF/LF.
/// Embedded line breaks are collapsed to spaces; empty or whitespace-only
/// notes leave `text` unchanged.
pub fn append_note(text: &str, note: &str) -> String {
    let item = sanitize_line(note);
    if item.is_empty() {
        return text.to_string();
    }
    let bom = text.starts_with('\u{feff}');
    let body = text.trim_start_matches('\u{feff}');
    let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + item.len() + 4);
    if bom {
        out.push('\u{feff}');
    }
    if body.is_empty() {
        out.push_str(&item);
        out.push_str(eol);
    } else {
        out.push_str(body);
        if !body.ends_with('\n') {
            out.push_str(eol);
        }
        out.push_str(&item);
        out.push_str(eol);
    }
    out
}

/// Append a checklist item `- [ ] <trimmed>`, preserving BOM and CRLF/LF.
/// Embedded line breaks are collapsed to spaces.
pub fn append_todo(text: &str, item: &str) -> String {
    let trimmed = sanitize_line(item);
    if trimmed.is_empty() {
        return text.to_string();
    }
    append_note(text, &format!("- [ ] {trimmed}"))
}

/// Remove all checked (`- [x]` / `* [X]`) lines, preserving BOM, line endings,
/// and all other lines. Returns `None` if no checked lines exist.
pub fn clear_done(text: &str) -> Option<String> {
    let bom = text.starts_with('\u{feff}');
    let body = text.trim_start_matches('\u{feff}');
    let eol = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut removed = false;
    let kept: Vec<&str> = body
        .lines()
        .filter(|line| {
            if matches!(split_check(line), Some((true, _))) {
                removed = true;
                false
            } else {
                true
            }
        })
        .collect();
    if !removed {
        return None;
    }
    let mut s = kept.join(eol);
    if !s.is_empty() && body.ends_with('\n') {
        s.push_str(eol);
    }
    Some(if bom { format!("\u{feff}{s}") } else { s })
}

/// Parse a Spotlight quick-capture query:
/// - `todo <text>` or `t: <text>` -> `Some((true, trimmed))`
/// - `note <text>` or `n: <text>` -> `Some((false, trimmed))`
pub fn parse_quick_capture(query: &str) -> Option<(bool, &str)> {
    let q = query.trim();
    let (is_todo, rest) = if q.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("todo"))
        && q.as_bytes().get(4).is_some_and(u8::is_ascii_whitespace)
    {
        (true, &q[5..])
    } else if q.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("t:")) {
        (true, &q[2..])
    } else if q.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("note"))
        && q.as_bytes().get(4).is_some_and(u8::is_ascii_whitespace)
    {
        (false, &q[5..])
    } else if q.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("n:")) {
        (false, &q[2..])
    } else {
        return None;
    };
    let body = rest.trim();
    if body.is_empty() {
        None
    } else {
        Some((is_todo, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_plain_and_checklist_lines() {
        let l = lines("\u{feff}Title\n\n- [ ] buy milk\n  * [X] done\n- [?] odd\n");
        assert_eq!(l.len(), 4);
        assert_eq!(
            (l[0].src, l[0].check, l[0].text.as_str()),
            (0, None, "Title")
        );
        assert_eq!(
            (l[1].src, l[1].check, l[1].text.as_str()),
            (2, Some(false), "buy milk")
        );
        assert_eq!(
            (l[2].src, l[2].check, l[2].text.as_str()),
            (3, Some(true), "done")
        );
        assert_eq!(l[3].check, None);
    }

    #[test]
    fn toggle_flips_only_that_line_and_keeps_format() {
        let t = "\u{feff}a\r\n- [ ] b\r\n  - [x] c\r\n";
        assert_eq!(
            toggle(t, 1).unwrap(),
            "\u{feff}a\r\n- [x] b\r\n  - [x] c\r\n"
        );
        assert_eq!(
            toggle(t, 2).unwrap(),
            "\u{feff}a\r\n- [ ] b\r\n  - [ ] c\r\n"
        );
        assert_eq!(toggle("- [ ] z", 0).unwrap(), "- [x] z");
        assert_eq!(toggle(t, 0), None);
        assert_eq!(toggle(t, 9), None);
    }

    #[test]
    fn sample_round_trips() {
        let l = lines(SAMPLE);
        assert_eq!(l.iter().filter(|l| l.check.is_some()).count(), 2);
    }

    #[test]
    fn progress_counts_checked_and_total() {
        assert_eq!(progress(""), (0, 0));
        assert_eq!(progress("Plain line\nAnother"), (0, 0));
        assert_eq!(progress(SAMPLE), (1, 2));
        assert_eq!(
            progress("\u{feff}Header\r\n- [x] a\r\n* [X] b\r\n- [ ] c\r\n"),
            (2, 3)
        );
    }

    #[test]
    fn append_note_preserves_bom_and_line_endings() {
        assert_eq!(append_note("", "hello"), "hello\n");
        assert_eq!(append_note("\u{feff}", "  hello  "), "\u{feff}hello\n");
        assert_eq!(append_note("a\n", "b"), "a\nb\n");
        assert_eq!(append_note("a", "b"), "a\nb\n");
        assert_eq!(append_note("\u{feff}a\r\nb\r\n", "c"), "\u{feff}a\r\nb\r\nc\r\n");
        assert_eq!(append_note("a\r\nb", "c"), "a\r\nb\r\nc\r\n");
        assert_eq!(append_note("a\n", "   \t "), "a\n");
    }

    #[test]
    fn append_todo_formats_unchecked_item() {
        assert_eq!(append_todo("", "  buy milk "), "- [ ] buy milk\n");
        assert_eq!(
            append_todo("\u{feff}Notes\r\n", "ship fix"),
            "\u{feff}Notes\r\n- [ ] ship fix\r\n"
        );
        assert_eq!(append_todo("Notes\n", "   "), "Notes\n");
    }

    #[test]
    fn append_collapses_embedded_newlines() {
        assert_eq!(append_note("a\n", "line 1\nline 2"), "a\nline 1 line 2\n");
        assert_eq!(
            append_note("a\r\n", "  line 1\r\n\r\nline 2  "),
            "a\r\nline 1 line 2\r\n"
        );
        assert_eq!(append_note("a\n", "\r\n  \n"), "a\n");
        assert_eq!(
            append_todo("", "first\r\nsecond\nthird"),
            "- [ ] first second third\n"
        );
        assert_eq!(append_todo("a\n", "\n\r\n"), "a\n");
    }

    #[test]
    fn clear_done_removes_only_checked_lines() {
        assert_eq!(clear_done("Plain\n- [ ] open\n"), None);
        assert_eq!(
            clear_done("\u{feff}Title\r\n- [x] done\r\n\r\n- [ ] keep\r\n  * [X] also done\r\n"),
            Some("\u{feff}Title\r\n\r\n- [ ] keep\r\n".to_string())
        );
        assert_eq!(clear_done("- [x] only one"), Some(String::new()));
        assert_eq!(clear_done("\u{feff}- [x] only one\n"), Some("\u{feff}".to_string()));
        assert_eq!(
            clear_done("keep\n- [x] drop"),
            Some("keep".to_string())
        );
    }

    #[test]
    fn parse_quick_capture_handles_prefixes_and_utf8() {
        assert_eq!(parse_quick_capture("todo buy milk"), Some((true, "buy milk")));
        assert_eq!(parse_quick_capture("  TODO   ship v2  "), Some((true, "ship v2")));
        assert_eq!(parse_quick_capture("t: call mom"), Some((true, "call mom")));
        assert_eq!(parse_quick_capture("T:mua sữa"), Some((true, "mua sữa")));
        assert_eq!(parse_quick_capture("note meeting at 3"), Some((false, "meeting at 3")));
        assert_eq!(parse_quick_capture("NOTE\tidea"), Some((false, "idea")));
        assert_eq!(parse_quick_capture("n: remember key"), Some((false, "remember key")));
        assert_eq!(parse_quick_capture("N:ghi chú"), Some((false, "ghi chú")));

        assert_eq!(parse_quick_capture("todo"), None);
        assert_eq!(parse_quick_capture("todo   "), None);
        assert_eq!(parse_quick_capture("t:"), None);
        assert_eq!(parse_quick_capture("t:   "), None);
        assert_eq!(parse_quick_capture("note"), None);
        assert_eq!(parse_quick_capture("n: "), None);
        assert_eq!(parse_quick_capture("notepad"), None);
        assert_eq!(parse_quick_capture("today"), None);
        assert_eq!(parse_quick_capture("tiếng Việt"), None);
    }
}
