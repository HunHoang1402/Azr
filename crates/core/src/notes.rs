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
}
