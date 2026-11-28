//! Small dependency-free markdown renderer for assistant replies.
//!
//! It covers the constructs coding models actually emit: fenced code,
//! headings, lists, quotes, rules and inline code/emphasis/links. Anything it
//! does not understand is rendered as plain text, and an unterminated fence is
//! treated as code so streaming replies never panic or lose content.

use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

const TEXT: Color = Color::Reset;
const ACCENT: Color = Color::Rgb(52, 211, 153);
const CODE: Color = Color::Rgb(210, 153, 34);
const LINK: Color = Color::Rgb(88, 166, 255);
const DIM: Color = Color::DarkGray;

pub fn render(text: &str, width: usize) -> Vec<Line<'static>> {
    let width = width.max(8);
    let mut lines = Vec::new();
    let mut fence: Option<char> = None;

    for raw in text.split('\n') {
        let trimmed = raw.trim_start();

        if let Some(marker) = fence {
            if is_fence(trimmed, marker) {
                fence = None;
                lines.push(Line::from(Span::styled("╰────", Style::default().fg(DIM))));
            } else {
                push_code_line(&mut lines, raw, width);
            }
            continue;
        }

        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            let marker = trimmed.chars().next().unwrap_or('`');
            fence = Some(marker);
            let language = trimmed.trim_start_matches(marker).trim();
            let label = if language.is_empty() {
                "code".to_string()
            } else {
                language.to_string()
            };
            lines.push(Line::from(Span::styled(
                format!("╭─ {label}"),
                Style::default().fg(DIM),
            )));
            continue;
        }

        if trimmed.is_empty() {
            lines.push(Line::from(""));
            continue;
        }

        let hashes = trimmed.chars().take_while(|character| *character == '#').count();
        if (1..=6).contains(&hashes) && trimmed.chars().nth(hashes) == Some(' ') {
            let content = trimmed[hashes..].trim();
            lines.extend(wrap_spans(
                vec![Span::styled(
                    content.to_string(),
                    Style::default()
                        .fg(ACCENT)
                        .add_modifier(Modifier::BOLD),
                )],
                width,
            ));
            continue;
        }

        if is_rule(trimmed) {
            lines.push(Line::from(Span::styled(
                "─".repeat(width.min(48)),
                Style::default().fg(DIM),
            )));
            continue;
        }

        if let Some(rest) = trimmed.strip_prefix('>') {
            let content = rest.strip_prefix(' ').unwrap_or(rest);
            let spans = inline_spans(content, Style::default().fg(DIM));
            for line in wrap_spans(spans, width.saturating_sub(2)) {
                lines.push(prepend(line, "│ ", Style::default().fg(DIM)));
            }
            continue;
        }

        if let Some((marker, rest)) = list_item(trimmed) {
            let indent = marker.width();
            let spans = inline_spans(rest, Style::default().fg(TEXT));
            for (index, line) in wrap_spans(spans, width.saturating_sub(indent + 2))
                .into_iter()
                .enumerate()
            {
                let prefix = if index == 0 {
                    format!("{marker} ")
                } else {
                    " ".repeat(indent + 1)
                };
                lines.push(prepend(line, &prefix, Style::default().fg(ACCENT)));
            }
            continue;
        }

        let spans = inline_spans(trimmed, Style::default().fg(TEXT));
        lines.extend(wrap_spans(spans, width));
    }

    lines
}

fn is_fence(trimmed: &str, marker: char) -> bool {
    let fence: String = std::iter::repeat(marker).take(3).collect();
    trimmed.starts_with(&fence)
        && trimmed
            .trim_end()
            .chars()
            .all(|character| character == marker)
}

fn is_rule(trimmed: &str) -> bool {
    let mut characters = trimmed.chars().filter(|character| !character.is_whitespace());
    let Some(first) = characters.next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    characters.all(|character| character == first) && trimmed.chars().filter(|c| *c == first).count() >= 3
}

fn list_item(line: &str) -> Option<(String, &str)> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(("•".to_string(), rest));
        }
    }
    let digits: String = line.chars().take_while(|character| character.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let rest = line[digits.len()..].strip_prefix(". ")?;
    Some((format!("{digits}."), rest))
}

fn push_code_line(lines: &mut Vec<Line<'static>>, raw: &str, width: usize) {
    let content_width = width.saturating_sub(2).max(1);
    let expanded = raw.replace('\t', "    ");
    for chunk in hard_wrap(&expanded, content_width) {
        lines.push(Line::from(vec![
            Span::styled("│ ", Style::default().fg(DIM)),
            Span::styled(chunk, Style::default().fg(CODE)),
        ]));
    }
    if expanded.is_empty() {
        lines.push(Line::from(Span::styled("│", Style::default().fg(DIM))));
    }
}

fn prepend(line: Line<'static>, prefix: &str, style: Style) -> Line<'static> {
    let mut spans = Vec::with_capacity(line.spans.len() + 1);
    spans.push(Span::styled(prefix.to_string(), style));
    spans.extend(line.spans);
    Line::from(spans)
}

fn inline_spans(text: &str, base: Style) -> Vec<Span<'static>> {
    let characters: Vec<char> = text.chars().collect();
    let mut spans = Vec::new();
    let mut buffer = String::new();
    let mut index = 0;

    while index < characters.len() {
        if characters[index] == '`' {
            if let Some(end) = find_char(&characters, index + 1, '`') {
                flush(&mut buffer, base, &mut spans);
                let code: String = characters[index + 1..end].iter().collect();
                spans.push(Span::styled(code, Style::default().fg(CODE)));
                index = end + 1;
                continue;
            }
        }

        if index + 1 < characters.len() {
            let marker = characters[index];
            if (marker == '*' || marker == '~') && characters[index + 1] == marker {
                if let Some(end) = find_pair(&characters, index + 2, marker) {
                    flush(&mut buffer, base, &mut spans);
                    let content: String = characters[index + 2..end].iter().collect();
                    let style = if marker == '*' {
                        base.add_modifier(Modifier::BOLD)
                    } else {
                        base.add_modifier(Modifier::CROSSED_OUT)
                    };
                    spans.extend(inline_spans(&content, style));
                    index = end + 2;
                    continue;
                }
            }
        }

        if characters[index] == '*' {
            if let Some(end) = find_char(&characters, index + 1, '*') {
                if end > index + 1 {
                    flush(&mut buffer, base, &mut spans);
                    let content: String = characters[index + 1..end].iter().collect();
                    spans.extend(inline_spans(&content, base.add_modifier(Modifier::ITALIC)));
                    index = end + 1;
                    continue;
                }
            }
        }

        if characters[index] == '[' {
            if let Some((label, url, end)) = parse_link(&characters, index) {
                flush(&mut buffer, base, &mut spans);
                spans.push(Span::styled(
                    label.clone(),
                    Style::default().fg(LINK).add_modifier(Modifier::UNDERLINED),
                ));
                if !url.is_empty() && url != label {
                    spans.push(Span::styled(format!(" ({url})"), Style::default().fg(DIM)));
                }
                index = end;
                continue;
            }
        }

        buffer.push(characters[index]);
        index += 1;
    }

    flush(&mut buffer, base, &mut spans);
    spans
}

fn flush(buffer: &mut String, style: Style, spans: &mut Vec<Span<'static>>) {
    if buffer.is_empty() {
        return;
    }
    spans.push(Span::styled(std::mem::take(buffer), style));
}

fn find_char(characters: &[char], start: usize, target: char) -> Option<usize> {
    (start..characters.len()).find(|index| characters[*index] == target)
}

fn find_pair(characters: &[char], start: usize, marker: char) -> Option<usize> {
    (start..characters.len().saturating_sub(1))
        .find(|index| characters[*index] == marker && characters[*index + 1] == marker)
}

fn parse_link(characters: &[char], start: usize) -> Option<(String, String, usize)> {
    let close = find_char(characters, start + 1, ']')?;
    if characters.get(close + 1) != Some(&'(') {
        return None;
    }
    let end = find_char(characters, close + 2, ')')?;
    let label: String = characters[start + 1..close].iter().collect();
    let url: String = characters[close + 2..end].iter().collect();
    Some((label, url, end + 1))
}

fn wrap_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let mut characters: Vec<(char, Style)> = Vec::new();
    for span in spans {
        for character in span.content.chars() {
            characters.push((character, span.style));
        }
    }
    if characters.is_empty() {
        return vec![Line::from("")];
    }

    let mut lines: Vec<Vec<(char, Style)>> = Vec::new();
    let mut current: Vec<(char, Style)> = Vec::new();
    let mut current_width = 0usize;
    let mut last_space: Option<usize> = None;

    for (character, style) in characters {
        if character == '\n' {
            lines.push(std::mem::take(&mut current));
            current_width = 0;
            last_space = None;
            continue;
        }
        let character_width = character.width().unwrap_or(0);
        if current_width + character_width > width && !current.is_empty() {
            if let Some(space) = last_space {
                let tail = current.split_off(space + 1);
                lines.push(std::mem::take(&mut current));
                current = tail;
                current_width = current
                    .iter()
                    .map(|(character, _)| character.width().unwrap_or(0))
                    .sum();
            } else {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            last_space = current
                .iter()
                .position(|(character, _)| *character == ' ');
        }
        current.push((character, style));
        current_width += character_width;
        if character == ' ' {
            last_space = Some(current.len() - 1);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }

    lines
        .into_iter()
        .map(|line| {
            let mut spans: Vec<Span<'static>> = Vec::new();
            let mut run = String::new();
            let mut run_style: Option<Style> = None;
            for (character, style) in line {
                if run_style != Some(style) {
                    if !run.is_empty() {
                        spans.push(Span::styled(
                            std::mem::take(&mut run),
                            run_style.unwrap_or_default(),
                        ));
                    }
                    run_style = Some(style);
                }
                run.push(character);
            }
            if !run.is_empty() {
                spans.push(Span::styled(run, run_style.unwrap_or_default()));
            }
            Line::from(spans)
        })
        .collect()
}

fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    for raw in text.split('\n') {
        if raw.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_width = 0usize;
        for character in raw.chars() {
            let character_width = character.width().unwrap_or(0);
            if current_width + character_width > width && !current.is_empty() {
                lines.push(std::mem::take(&mut current));
                current_width = 0;
            }
            current.push(character);
            current_width += character_width;
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(lines: &[Line<'_>]) -> Vec<String> {
        lines
            .iter()
            .map(|line| {
                line.spans
                    .iter()
                    .map(|span| span.content.as_ref())
                    .collect::<String>()
            })
            .collect()
    }

    #[test]
    fn renders_headings_and_lists() {
        let lines = render("# Title\n\n- one\n- two", 40);
        let text = plain(&lines);
        assert_eq!(text[0], "Title");
        assert!(text.contains(&"• one".to_string()));
        assert!(text.contains(&"• two".to_string()));
    }

    #[test]
    fn keeps_fenced_code_verbatim_and_survives_streaming() {
        let lines = render("```rust\nfn main() {}\n", 40);
        let text = plain(&lines);
        assert!(text.iter().any(|line| line.contains("fn main() {}")));
        // An unterminated fence must still render its content.
        assert!(text.iter().any(|line| line.starts_with('│')));
    }

    #[test]
    fn parses_inline_code_and_emphasis() {
        let spans = inline_spans(
            "use `cargo test` and **read** the *docs*",
            Style::default(),
        );
        let joined = spans
            .iter()
            .map(|span| span.content.as_ref())
            .collect::<String>();
        assert_eq!(joined, "use cargo test and read the docs");
        assert!(spans
            .iter()
            .any(|span| span.content.as_ref() == "cargo test"));
        assert!(spans
            .iter()
            .any(|span| span.style.add_modifier.contains(Modifier::BOLD)));
    }

    #[test]
    fn wraps_long_paragraphs() {
        let lines = render("alpha beta gamma delta epsilon zeta eta theta", 12);
        assert!(lines.len() > 1);
        assert!(lines
            .iter()
            .all(|line| line.width() <= 12));
    }
}
