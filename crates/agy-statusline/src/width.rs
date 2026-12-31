use unicode_width::UnicodeWidthChar;

pub fn strip_ansi(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() {
            match bytes[i + 1] {
                b'[' => {
                    i += 2;
                    while i < bytes.len() && bytes[i] != b'm' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i += 1;
                    }
                    continue;
                }
                b']' => {
                    i += 2;
                    while i < bytes.len() {
                        if bytes[i] == 0x07 {
                            i += 1;
                            break;
                        }
                        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                            i += 2;
                            break;
                        }
                        i += 1;
                    }
                    continue;
                }
                _ => {}
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn visible_width(input: &str) -> usize {
    strip_ansi(input)
        .chars()
        .map(|c| c.width().unwrap_or(0))
        .sum()
}

pub fn truncate_plain(input: &str, max_cols: usize) -> String {
    if max_cols == 0 {
        return String::new();
    }
    if visible_width(input) <= max_cols {
        return input.to_string();
    }
    if max_cols == 1 {
        return "…".to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    let limit = max_cols - 1;
    for ch in input.chars() {
        let w = ch.width().unwrap_or(0);
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    while out.ends_with(' ') {
        out.pop();
    }
    out.push('…');
    out
}

pub fn adaptive_bar_width(term_width: usize) -> usize {
    if term_width >= 130 {
        8
    } else if term_width >= 90 {
        6
    } else {
        5
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_ansi_and_measures_cjk() {
        let styled = "\x1b[1;38;2;122;162;247m测试abc\x1b[0m";
        assert_eq!(strip_ansi(styled), "测试abc");
        assert_eq!(visible_width(styled), 7);
    }

    #[test]
    fn strips_osc8_hyperlinks_without_adding_width() {
        let linked = "\x1b]8;;http://192.168.1.10:3845\x1b\\\x1b[1;38;2;158;206;106m●\x1b[0m \x1b[38;2;125;207;255m:3845\x1b[0m\x1b]8;;\x1b\\";
        assert_eq!(strip_ansi(linked), "● :3845");
        assert_eq!(visible_width(linked), 7);
    }

    #[test]
    fn truncates_respecting_cjk_width() {
        assert_eq!(truncate_plain("中文测试标题", 7), "中文测…");
        assert_eq!(truncate_plain("short", 10), "short");
    }
}
