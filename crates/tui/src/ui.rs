use std::path::Path;

use ratatui::{
    layout::{Alignment, Constraint, Direction, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{block::Padding, Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap},
    Frame,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{
    app::{App, ClickAction, ClickTarget, ModelModal, Overlay, PRODUCT_NAME, SLASH_COMMANDS, approval_preview},
    input::InputEditor,
    providers::ProviderKind,
};

const CANVAS: Color = Color::Rgb(13, 14, 18);
const SURFACE: Color = Color::Rgb(20, 22, 28);
const INPUT: Color = Color::Rgb(25, 27, 34);
const DIVIDER: Color = Color::Rgb(43, 47, 55);
const TEXT: Color = Color::Rgb(230, 237, 243);
const MUTED: Color = Color::Rgb(139, 148, 158);
const ACCENT: Color = Color::Rgb(63, 185, 80);
const BLUE: Color = Color::Rgb(88, 166, 255);
const YELLOW: Color = Color::Rgb(210, 153, 34);
const RED: Color = Color::Rgb(248, 81, 73);
const MODAL_INPUT: Color = Color::Rgb(16, 18, 23);

pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    app.click_targets.clear();
    app.inspector_persistent = false;
    app.inspector_area = Rect::default();
    app.modal_area = Rect::default();
    let area = frame.area();
    if area.width < 10 || area.height < 5 {
        return;
    }
    frame.render_widget(Block::default().style(Style::default().bg(CANVAS)), area);

    let compact = area.height < 18;
    let header_height = if compact { 1 } else { 4 };
    let input_height = if area.height >= 12 { 4 } else { 3 };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(header_height),
            Constraint::Min(1),
            Constraint::Length(input_height),
            Constraint::Length(1),
        ])
        .split(area);

    render_header(frame, chunks[0], app, compact);
    render_chat(frame, chunks[1], app);
    render_input(frame, chunks[2], app);
    render_footer(frame, chunks[3], app);

    if app.overlay.is_some() || app.pending_approval.is_some() {
        dim_backdrop(frame);
    }
    if app.slash_menu_visible() {
        render_slash_menu(frame, chunks[2], app);
    }
    if app.overlay.is_some() {
        render_overlay(frame, area, app);
    }
    if let Some(request) = app.pending_approval.clone() {
        render_approval(frame, area, &request, app);
    }
}

fn dim_backdrop(frame: &mut Frame<'_>) {
    let area = frame.area();
    frame.buffer_mut().set_style(
        area,
        Style::default()
            .bg(Color::Rgb(9, 10, 13))
            .fg(Color::Rgb(75, 80, 95))
            .add_modifier(Modifier::DIM),
    );
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &App, compact: bool) {
    let block = Block::default()
        .borders(Borders::BOTTOM)
        .border_style(Style::default().fg(DIVIDER))
        .style(Style::default().bg(CANVAS));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    if compact {
        let spans = vec![
            Span::styled("▌", Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {PRODUCT_NAME} "), Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
            Span::styled(format!("v{}  ", env!("CARGO_PKG_VERSION")), Style::default().fg(MUTED)),
            Span::styled(app.model.as_str(), Style::default().fg(MUTED)),
        ];
        frame.render_widget(Paragraph::new(Line::from(spans)), inner);
        return;
    }

    let logo_width = 5;
    render_logo(frame, Rect { width: logo_width, ..inner }, false);
    let title_x = inner.x + logo_width + 1;
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(PRODUCT_NAME, Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
            Span::styled(format!("  CLI v{}", env!("CARGO_PKG_VERSION")), Style::default().fg(MUTED)),
        ])),
        Rect { x: title_x, width: inner.width.saturating_sub(logo_width + 1), height: 1, ..inner },
    );
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("● ", Style::default().fg(ACCENT)),
            Span::styled("Local session", Style::default().fg(MUTED)),
            Span::styled(format!("  ·  {}", app.model), Style::default().fg(MUTED)),
        ])),
        Rect { x: title_x, y: inner.y + 1, width: inner.width.saturating_sub(logo_width + 1), height: 1, ..inner },
    );

    if inner.width >= 60 {
        let right = format!("{}  ·  {}", app.provider, short_path(&app.workspace, (inner.width / 3) as usize));
        let width = right.width().min(inner.width as usize) as u16;
        frame.render_widget(
            Paragraph::new(right).style(Style::default().fg(MUTED)).alignment(Alignment::Right),
            Rect { x: inner.right().saturating_sub(width), width, height: 1, ..inner },
        );
    }
}

fn render_logo(frame: &mut Frame<'_>, area: Rect, large: bool) {
    let logo: &[&str] = if large {
        &["█▀▀▄ ", "█▄▄▀▄", "█  ▀ ", "█    "]
    } else {
        &["▄█▀", "█▀▀", "█  "]
    };
    let lines: Vec<Line<'_>> = logo
        .iter()
        .take(area.height as usize)
        .map(|line| Line::from(Span::styled(*line, Style::default().fg(ACCENT).add_modifier(Modifier::BOLD))))
        .collect();
    frame.render_widget(Paragraph::new(lines), area);
}

fn render_chat(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    if app.is_empty() {
        render_empty_state(frame, area, app);
        return;
    }
    let text_width = area.width.saturating_sub(1).max(1);
    let rendered = app.render_chat(text_width);
    let total = rendered.lines.len();
    app.chat_width = text_width;
    app.chat_viewport = area.height as u16;
    let scroll = app.current_scroll(total) as usize;
    frame.render_widget(
        Paragraph::new(rendered.lines)
            .style(Style::default().bg(CANVAS))
            .scroll((scroll as u16, 0)),
        Rect { width: text_width, ..area },
    );
    for block in rendered.blocks {
        let start = block.start.saturating_sub(scroll);
        let end = block.end.saturating_sub(scroll).min(area.height as usize);
        if start < area.height as usize && end > start {
            app.click_targets.push(ClickTarget {
                rect: Rect { x: area.x, y: area.y + start as u16, width: text_width, height: (end - start) as u16 },
                action: ClickAction::ToggleBlock(block.id),
            });
        }
    }
    if total > area.height as usize {
        let mut state = ScrollbarState::new(total.saturating_sub(area.height as usize)).position(scroll);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None)
                .track_style(Style::default().fg(DIVIDER))
                .thumb_style(Style::default().fg(MUTED)),
            Rect { x: area.right().saturating_sub(1), width: 1, ..area },
            &mut state,
        );
    }
}

fn render_empty_state(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let card_width = area.width.saturating_sub(4).min(76).max(1);
    let card_height = area.height.saturating_sub(2).min(10).max(1);
    let card = Rect {
        x: area.x + (area.width.saturating_sub(card_width) / 2),
        y: area.y + (area.height.saturating_sub(card_height) / 2),
        width: card_width,
        height: card_height,
    };
    let block = Block::default()
        .borders(Borders::LEFT)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(SURFACE))
        .padding(Padding::new(2, 1, 0, 0));
    let inner = block.inner(card);
    frame.render_widget(block, card);
    let tips = [
        ("1", "Ask for an implementation, review, or explanation."),
        ("2", "Type / to browse commands."),
        ("3", "Use /model to choose a provider and model."),
        ("4", "Press Esc twice to stop a running response."),
    ];
    let mut lines = vec![Line::from(Span::styled(
        "Tips for getting started",
        Style::default().fg(ACCENT).add_modifier(Modifier::BOLD),
    ))];
    for (number, tip) in tips.iter().take(inner.height.saturating_sub(1) as usize) {
        lines.push(Line::from(vec![
            Span::styled(format!("{number}. "), Style::default().fg(MUTED)),
            Span::styled(*tip, Style::default().fg(TEXT)),
        ]));
    }
    frame.render_widget(Paragraph::new(lines), inner);

    let notice_y = card.bottom().saturating_add(1);
    if notice_y < area.bottom() {
        let rendered = app.render_chat(area.width.saturating_sub(2));
        frame.render_widget(
            Paragraph::new(rendered.lines).style(Style::default().fg(MUTED)),
            Rect { x: area.x + 2, y: notice_y, width: area.width.saturating_sub(2), height: area.bottom().saturating_sub(notice_y) },
        );
    }
}

fn render_input(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(DIVIDER))
        .style(Style::default().bg(INPUT));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let prompt_width = 2;
    let prompt_style = if app.stop_warning() { Style::default().fg(YELLOW) } else { Style::default().fg(ACCENT) };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled("› ", prompt_style.add_modifier(Modifier::BOLD)))),
        Rect { width: prompt_width, ..inner },
    );
    let text_area = Rect { x: inner.x + prompt_width, width: inner.width.saturating_sub(prompt_width), ..inner };
    let viewport = app.input.viewport(inner.height as usize, text_area.width as usize);
    let paragraph = if app.input.is_empty() {
        Paragraph::new(Span::styled("Type a message or / for commands", Style::default().fg(MUTED)))
    } else {
        Paragraph::new(viewport.lines.join("\n")).style(Style::default().fg(TEXT))
    };
    frame.render_widget(paragraph, text_area);
    if app.overlay.is_none() && app.pending_approval.is_none() {
        frame.set_cursor_position((text_area.x + viewport.cursor.0, text_area.y + viewport.cursor.1));
    }
}

fn render_footer(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let left = if app.stop_warning() {
        "Esc again to stop"
    } else {
        "Enter send · Shift+Enter newline · / commands · Esc×2 stop"
    };
    let status = if app.busy {
        format!("{} {}", app.status(), app.spinner())
    } else {
        app.status().to_string()
    };
    let right = format!("{status} · {} · repo {} tok · {}", app.model, app.repo_map_tokens, short_path(&app.workspace, 28));
    let right_width = right.width().min(area.width as usize) as u16;
    let left_width = area.width.saturating_sub(right_width);
    frame.render_widget(
        Paragraph::new(left).style(Style::default().fg(if app.stop_warning() { YELLOW } else { MUTED })),
        Rect { width: left_width, ..area },
    );
    frame.render_widget(
        Paragraph::new(right).style(Style::default().fg(MUTED)).alignment(Alignment::Right),
        Rect { x: area.right().saturating_sub(right_width), width: right_width, ..area },
    );
}

fn render_slash_menu(frame: &mut Frame<'_>, input_area: Rect, app: &mut App) {
    let matches = app.slash_matches();
    if matches.is_empty() {
        return;
    }
    let height = (matches.len() as u16 + 1).min(input_area.y + input_area.height);
    if height < 2 {
        return;
    }
    let width = input_area.width.min(96);
    if width < 10 {
        return;
    }
    let menu_area = Rect { x: input_area.x, y: input_area.y.saturating_sub(height), width, height };
    app.modal_area = menu_area;
    frame.render_widget(Clear, menu_area);
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(SURFACE))
        .padding(Padding::new(1, 1, 0, 0));
    let inner = block.inner(menu_area);
    frame.render_widget(block, menu_area);
    let selected = app.slash_selected();
    let lines: Vec<Line<'_>> = matches
        .iter()
        .enumerate()
        .map(|(index, command)| {
            let description = SLASH_COMMANDS
                .iter()
                .find(|(name, _)| name == command)
                .map(|(_, description)| *description)
                .unwrap_or("");
            let selected = index == selected;
            Line::from(vec![
                Span::styled(if selected { "› " } else { "  " }, Style::default().fg(ACCENT)),
                Span::styled(format!("{command:<12}"), Style::default().fg(if selected { ACCENT } else { TEXT }).add_modifier(Modifier::BOLD)),
                Span::styled(description, Style::default().fg(MUTED)),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
    for (index, command) in matches.iter().enumerate() {
        app.click_targets.push(ClickTarget {
            rect: Rect { x: inner.x, y: inner.y + index as u16, width: inner.width, height: 1 },
            action: ClickAction::Command(command),
        });
    }
}

fn render_overlay(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let overlay = app.overlay.clone();
    let model_picker = matches!(overlay, Some(Overlay::Models(ModelModal::Models { manual: false, .. })));
    let modal = if model_picker {
        Rect { x: area.x + 1, y: area.y + 1, width: area.width.saturating_sub(2), height: area.height.saturating_sub(2) }
    } else {
        let inner_lines = match overlay.as_ref() {
            Some(Overlay::Models(ModelModal::Providers { .. })) => 16,
            Some(Overlay::Models(ModelModal::ProviderName { .. })) => 8,
            Some(Overlay::Models(ModelModal::BaseUrl { .. })) => 8,
            Some(Overlay::Models(ModelModal::ApiKey { error, .. })) => if error.is_some() { 9 } else { 8 },
            Some(Overlay::Models(ModelModal::Loading { .. })) => 8,
            Some(Overlay::Models(ModelModal::Models { manual: false, .. })) => 5,
            Some(Overlay::Models(ModelModal::Models { manual: true, error, .. })) => if error.is_some() { 9 } else { 8 },
            Some(Overlay::Sessions(modal)) => modal.ids.len().min(12).max(1) as u16 + 4,
            Some(Overlay::Thinking(_)) => 9,
            Some(Overlay::Inspector(_)) => app.render_inspector(60).len().min(18).max(1) as u16 + 4,
            None => 5,
        };
        centered_rect(area, 76, inner_lines)
    };
    app.modal_area = modal;
    frame.render_widget(Clear, modal);
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(SURFACE))
        .padding(Padding::new(2, 2, 1, 1));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    match overlay.as_ref() {
        Some(Overlay::Models(ModelModal::Models { manual: false, .. })) => {
            if let Some(overlay) = overlay.as_ref() {
                render_model_picker(frame, inner, app, overlay);
            }
        }
        Some(Overlay::Models(ModelModal::Providers { selected })) => render_provider_picker(frame, inner, app, *selected),
        Some(Overlay::Models(ModelModal::ProviderName { kind, input })) => {
            render_form(frame, inner, &format!("{} provider name", kind.label()), input, false, None);
        }
        Some(Overlay::Models(ModelModal::BaseUrl { name, input, .. })) => {
            render_form(frame, inner, &format!("{name} base URL"), input, false, None);
        }
        Some(Overlay::Models(ModelModal::ApiKey { name, base_url, input, error, .. })) => {
            render_form(frame, inner, &format!("{name} API key"), input, true, error.as_deref());
            if inner.height > 3 {
                frame.render_widget(
                    Paragraph::new(format!("Base URL: {base_url}")).style(Style::default().fg(MUTED)),
                    Rect { y: inner.bottom().saturating_sub(1), height: 1, ..inner },
                );
            }
        }
        Some(Overlay::Models(ModelModal::Loading { connection })) => {
            render_title(frame, inner, "Select Model");
            frame.render_widget(
                Paragraph::new(format!("Fetching {} models {}", connection.name, app.spinner()))
                    .style(Style::default().fg(MUTED))
                    .alignment(Alignment::Center),
                inner,
            );
        }
        Some(Overlay::Models(ModelModal::Models { manual: true, manual_input, error, .. })) => {
            render_form(frame, inner, "Custom model", manual_input, false, error.as_deref());
        }
        Some(Overlay::Sessions(modal)) => render_sessions(frame, inner, app, modal),
        Some(Overlay::Thinking(modal)) => render_thinking(frame, inner, app, modal.selected),
        Some(Overlay::Inspector(_)) => render_inspector(frame, inner, app),
        None => {}
    }
}

fn render_provider_picker(frame: &mut Frame<'_>, area: Rect, app: &mut App, selected: usize) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Length(5), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], "Select Model");
    render_tabs(frame, chunks[1], &["Providers", "Available", "Custom"], 0);
    render_overview(frame, chunks[2], app);
    let descriptions = [
        "Anthropic Claude API",
        "OpenAI ChatGPT API",
        "Google Gemini API",
        "Custom OpenAI-compatible endpoint",
    ];
    let lines: Vec<Line<'_>> = ProviderKind::ALL
        .iter()
        .enumerate()
        .map(|(index, kind)| {
            let active = index == selected;
            Line::from(vec![
                Span::styled(if active { "› " } else { "  " }, Style::default().fg(ACCENT)),
                Span::styled(format!("{:<22}", kind.label()), Style::default().fg(if active { ACCENT } else { TEXT }).add_modifier(Modifier::BOLD)),
                Span::styled(descriptions[index], Style::default().fg(MUTED)),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), chunks[3]);
    push_list_targets(app, chunks[3], 0, ProviderKind::ALL.len(), ClickAction::Provider);
    render_footer_line(frame, chunks[4], "↑/↓ select · Enter continue · Esc close");
}

fn render_model_picker(frame: &mut Frame<'_>, area: Rect, app: &mut App, overlay: &Overlay) {
    let Overlay::Models(ModelModal::Models { connection, models, selected, error, .. }) = overlay else {
        return;
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Length(5), Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], "Select Model");
    render_tabs(frame, chunks[1], &["Connected", "Available", "Custom"], 1);
    render_overview(frame, chunks[2], app);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(format!("{} models  ", connection.name), Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
            Span::styled(format!("({})", models.len()), Style::default().fg(MUTED)),
        ])),
        chunks[3],
    );

    let list_height = chunks[4].height as usize;
    let start = (*selected).saturating_sub(list_height.saturating_sub(1) / 2);
    let lines: Vec<Line<'_>> = if models.is_empty() {
        vec![Line::from(Span::styled("No models returned. Press m to enter one manually.", Style::default().fg(MUTED)))]
    } else {
        models
            .iter()
            .enumerate()
            .skip(start)
            .take(list_height.max(1))
            .map(|(index, model)| {
                let active = index == *selected;
                Line::from(vec![
                    Span::styled(if active { "› " } else { "  " }, Style::default().fg(ACCENT)),
                    Span::styled(model.as_str(), Style::default().fg(if active { ACCENT } else { TEXT }).add_modifier(Modifier::BOLD)),
                    if model == &app.model {
                        Span::styled("  current", Style::default().fg(ACCENT))
                    } else {
                        Span::styled("", Style::default())
                    },
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), chunks[4]);
    push_list_targets(app, chunks[4], start, models.len(), ClickAction::Model);
    let footer = if let Some(error) = error {
        format!("↑/↓ select · Enter connect · p providers · m manual  ·  {error}")
    } else {
        "↑/↓ select · Enter connect · p providers · m manual · Esc close".to_string()
    };
    render_footer_line(frame, chunks[5], &footer);
}

fn render_overview(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let block = Block::default().style(Style::default().bg(INPUT));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let lines = vec![
        Line::from(vec![Span::styled("Current Model  ", Style::default().fg(MUTED)), Span::styled(app.model.as_str(), Style::default().fg(TEXT))]),
        Line::from(vec![Span::styled("Provider       ", Style::default().fg(MUTED)), Span::styled(app.provider.as_str(), Style::default().fg(TEXT))]),
        Line::from(vec![Span::styled("Workspace      ", Style::default().fg(MUTED)), Span::styled(short_path(&app.workspace, 48), Style::default().fg(TEXT))]),
        Line::from(vec![Span::styled("Status         ", Style::default().fg(MUTED)), Span::styled("Connected", Style::default().fg(ACCENT))]),
    ];
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_tabs(frame: &mut Frame<'_>, area: Rect, tabs: &[&str], active: usize) {
    let mut spans = Vec::new();
    for (index, tab) in tabs.iter().enumerate() {
        if index > 0 {
            spans.push(Span::styled("  ·  ", Style::default().fg(DIVIDER)));
        }
        spans.push(Span::styled(
            *tab,
            Style::default().fg(if index == active { ACCENT } else { MUTED }).add_modifier(if index == active { Modifier::BOLD } else { Modifier::empty() }),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn render_sessions(frame: &mut Frame<'_>, area: Rect, app: &mut App, modal: &crate::app::SessionsModal) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], "Sessions");
    let list_height = chunks[1].height as usize;
    let start = modal.selected.saturating_sub(list_height.saturating_sub(1) / 2);
    let lines: Vec<Line<'_>> = if modal.ids.is_empty() {
        vec![Line::from(Span::styled("No saved sessions.", Style::default().fg(MUTED)))]
    } else {
        modal.ids.iter().enumerate().skip(start).take(list_height.max(1))
            .map(|(index, id)| Line::from(vec![
                Span::styled(if index == modal.selected { "› " } else { "  " }, Style::default().fg(ACCENT)),
                Span::styled(id.as_str(), Style::default().fg(if index == modal.selected { ACCENT } else { TEXT })),
            ]))
            .collect()
    };
    frame.render_widget(Paragraph::new(lines), chunks[1]);
    push_list_targets(app, chunks[1], start, modal.ids.len(), ClickAction::Session);
    render_footer_line(frame, chunks[2], "↑/↓ select · Enter resume · Esc close");
}

fn render_thinking(frame: &mut Frame<'_>, area: Rect, app: &mut App, selected: usize) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], "Thinking effort");
    render_tabs(frame, chunks[1], &["Auto", "Low", "Medium", "High"], selected.min(3));
    let options = [
        ("Auto", "Keep the provider default"),
        ("Low", "Low reasoning budget"),
        ("Medium", "Balanced reasoning budget"),
        ("High", "High reasoning budget"),
    ];
    let lines: Vec<Line<'_>> = options.iter().enumerate()
        .map(|(index, (name, description))| Line::from(vec![
            Span::styled(if index == selected { "› " } else { "  " }, Style::default().fg(ACCENT)),
            Span::styled(format!("{name:<10}"), Style::default().fg(if index == selected { ACCENT } else { TEXT })),
            Span::styled(*description, Style::default().fg(MUTED)),
        ]))
        .collect();
    frame.render_widget(Paragraph::new(lines), chunks[2]);
    push_list_targets(app, chunks[2], 0, options.len(), ClickAction::Thinking);
    render_footer_line(frame, chunks[3], "↑/↓ select · Enter apply · Esc close");
}

fn render_inspector(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], "Inspector");
    let lines = app.render_inspector(chunks[1].width);
    let total = lines.len();
    app.inspector_width = chunks[1].width;
    app.inspector_viewport = chunks[1].height;
    let maximum = total.saturating_sub(chunks[1].height as usize) as u16;
    app.inspector_scroll = app.inspector_scroll.min(maximum);
    frame.render_widget(Paragraph::new(lines).scroll((app.inspector_scroll, 0)), chunks[1]);
    render_footer_line(frame, chunks[2], "↑/↓ scroll · Esc close");
    app.click_targets.push(ClickTarget { rect: chunks[2], action: ClickAction::CloseOverlay });
}

fn render_form(frame: &mut Frame<'_>, area: Rect, label: &str, input: &InputEditor, masked: bool, error: Option<&str>) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Length(1), Constraint::Length(3), Constraint::Min(1), Constraint::Length(1)])
        .split(area);
    render_title(frame, chunks[0], label);
    frame.render_widget(Paragraph::new(""), chunks[1]);
    let block = Block::default()
        .borders(Borders::LEFT)
        .border_style(Style::default().fg(ACCENT))
        .style(Style::default().bg(MODAL_INPUT));
    let inner = block.inner(chunks[2]);
    frame.render_widget(block, chunks[2]);
    let mut viewport = input.clone().viewport(inner.height as usize, inner.width as usize);
    if masked {
        viewport.lines = viewport.lines.into_iter()
            .map(|line| line.chars().map(|c| if c == '\n' { '\n' } else { '*' }).collect())
            .collect();
    }
    frame.render_widget(Paragraph::new(viewport.lines.join("\n")).style(Style::default().fg(TEXT)), inner);
    if inner.width > 0 && inner.height > 0 {
        frame.set_cursor_position((inner.x + viewport.cursor.0, inner.y + viewport.cursor.1));
    }
    if let Some(error) = error {
        frame.render_widget(Paragraph::new(error).style(Style::default().fg(RED)), chunks[3]);
    }
    render_footer_line(frame, chunks[4], "Enter continue · Esc back");
}

fn render_title(frame: &mut Frame<'_>, area: Rect, title: &str) {
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(title, Style::default().fg(TEXT).add_modifier(Modifier::BOLD)),
            Span::styled("  Esc close", Style::default().fg(MUTED)),
        ])),
        area,
    );
}

fn render_footer_line(frame: &mut Frame<'_>, area: Rect, text: &str) {
    frame.render_widget(Paragraph::new(text).style(Style::default().fg(MUTED)), area);
}

fn push_list_targets(app: &mut App, area: Rect, start: usize, count: usize, action: impl Fn(usize) -> ClickAction) {
    let visible = area.height as usize;
    for index in 0..count.saturating_sub(start).min(visible) {
        app.click_targets.push(ClickTarget {
            rect: Rect { x: area.x, y: area.y + index as u16, width: area.width, height: 1 },
            action: action(start + index),
        });
    }
}

fn render_approval(frame: &mut Frame<'_>, area: Rect, request: &crate::app::ApprovalRequest, app: &mut App) {
    let preview = approval_preview(request);
    let modal = centered_rect(area, 76, preview.len().min(12).max(1) as u16 + 4);
    app.modal_area = modal;
    frame.render_widget(Clear, modal);
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(Style::default().fg(YELLOW))
        .style(Style::default().bg(SURFACE))
        .padding(Padding::new(2, 2, 1, 1));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(inner);
    render_title(frame, chunks[0], &format!("Approval required: {}", request.tool));
    let lines: Vec<Line<'_>> = preview.iter().take(chunks[1].height as usize)
        .map(|line| {
            let style = if line.starts_with('+') {
                Style::default().fg(ACCENT)
            } else if line.starts_with('-') {
                Style::default().fg(RED)
            } else if line.starts_with('$') {
                Style::default().fg(BLUE)
            } else {
                Style::default().fg(TEXT)
            };
            Line::from(Span::styled(line.clone(), style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[1]);
    let buttons = [
        ("Allow (Y)", ACCENT, ClickAction::Approval { allowed: true, auto: false }),
        ("Deny (N)", RED, ClickAction::Approval { allowed: false, auto: false }),
        ("Auto (A)", YELLOW, ClickAction::Approval { allowed: true, auto: true }),
    ];
    let button_width = (chunks[2].width / 3).max(1);
    let mut x = chunks[2].x;
    for (label, color, action) in buttons {
        let width = button_width.min(chunks[2].right().saturating_sub(x));
        if width == 0 {
            break;
        }
        frame.render_widget(
            Paragraph::new(label).style(Style::default().fg(CANVAS).bg(color).add_modifier(Modifier::BOLD)).alignment(Alignment::Center),
            Rect { x, y: chunks[2].y, width, height: 1 },
        );
        app.click_targets.push(ClickTarget { rect: Rect { x, y: chunks[2].y, width, height: 1 }, action });
        x += width + 1;
    }
}

fn centered_rect(area: Rect, percent_x: u16, height: u16) -> Rect {
    let width = ((area.width as u32 * percent_x as u32 / 100) as u16).min(area.width).max(10);
    let height = height.min(area.height).max(3);
    let vertical = Layout::default()
        .direction(Direction::Vertical)
        .flex(Flex::Center)
        .constraints([Constraint::Length(height)])
        .split(area);
    let horizontal = Layout::default()
        .direction(Direction::Horizontal)
        .flex(Flex::Center)
        .constraints([Constraint::Length(width)])
        .split(vertical[0]);
    horizontal[0]
}

fn short_path(path: &str, max_width: usize) -> String {
    let path = Path::new(path);
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or(path.to_str().unwrap_or("workspace"));
    let text = format!("~/{}", name);
    if text.width() <= max_width {
        text
    } else {
        let mut output = String::new();
        let mut used = 0;
        for character in text.chars() {
            let next = used + character.width().unwrap_or(0);
            if next + 1 > max_width {
                break;
            }
            output.push(character);
            used = next;
        }
        output.push('…');
        output
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyModifiers};
    use ratatui::{backend::TestBackend, Terminal};

    use super::*;
    use crate::app::App;

    #[test]
    fn modal_height_fits_content_and_width_is_capped() {
        let area = Rect::new(0, 0, 120, 40);
        let modal = centered_rect(area, 76, 5);
        assert_eq!(modal.width, 91);
        assert_eq!(modal.height, 5);
        assert_eq!(modal.x, 15);
        assert_eq!(modal.y, 18);
    }

    #[test]
    fn arrow_keys_move_modal_selection() {
        let mut app = App::new("mock", "mock", 0, None);
        app.open_models();
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert!(matches!(app.overlay, Some(Overlay::Models(ModelModal::Providers { selected: 1 }))));
        app.handle_key(KeyCode::Up, KeyModifiers::NONE);
        assert!(matches!(app.overlay, Some(Overlay::Models(ModelModal::Providers { selected: 0 }))));

        let connection = crate::providers::Connection {
            kind: ProviderKind::ChatGpt,
            name: ProviderKind::ChatGpt.label().into(),
            api_key: "key".into(),
            base_url: ProviderKind::ChatGpt.default_base_url().into(),
            model: "gpt-4o-mini".into(),
            thinking_effort: None,
        };
        app.start_model_fetch(connection);
        app.finish_model_fetch(Ok(vec!["a".into(), "b".into(), "c".into()]));
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        app.handle_key(KeyCode::Down, KeyModifiers::NONE);
        assert!(matches!(app.overlay, Some(Overlay::Models(ModelModal::Models { selected: 2, .. }))));
    }

    #[test]
    fn provider_mouse_click_opens_api_key_and_esc_returns() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = App::new("mock", "mock", 0, None);
        app.open_models();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let target = app.click_targets.iter().find(|target| matches!(target.action, ClickAction::Provider(1))).unwrap().rect;
        app.handle_mouse_click(target.x, target.y);
        assert!(matches!(app.overlay, Some(Overlay::Models(ModelModal::ApiKey { kind: ProviderKind::ChatGpt, .. }))));
        app.handle_key(KeyCode::Esc, KeyModifiers::NONE);
        assert!(matches!(app.overlay, Some(Overlay::Models(ModelModal::Providers { .. }))));
    }

    #[test]
    fn provider_modal_renders_compact_card() {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = App::new("mock", "mock", 0, None);
        app.open_models();
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Select Model"));
        assert!(text.contains("Enter continue"));
    }

    #[test]
    fn empty_state_shows_pith_identity_and_tips() {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut app = App::new("mock", "mock", 0, None);
        terminal.draw(|frame| draw(frame, &mut app)).unwrap();
        let text: String = terminal.backend().buffer().content.iter().map(|cell| cell.symbol()).collect();
        assert!(text.contains("Pith"));
        assert!(text.contains("Tips for getting started"));
    }
}
