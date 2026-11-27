use pithgrid_core::ThinkingEffort;
use ratatui::{
    layout::{Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Clear, Paragraph, Scrollbar, ScrollbarOrientation, ScrollbarState, Wrap,
    },
    Frame,
};

use crate::{
    app::{App, ModelModal, Overlay, SLASH_COMMANDS, approval_preview},
    input::InputEditor,
    providers::ProviderKind,
};

pub fn draw(frame: &mut Frame<'_>, app: &mut App) {
    let area = frame.area();
    let input_height = if area.height >= 10 {
        6
    } else if area.height >= 7 {
        4
    } else if area.height >= 4 {
        3
    } else {
        1
    };
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(input_height),
        ])
        .split(area);

    render_header(frame, chunks[0], app);
    render_chat(frame, chunks[1], app);
    render_input(frame, chunks[2], app);
    if app.slash_menu_visible() {
        render_slash_menu(frame, chunks[2], app);
    }
    if app.overlay.is_some() {
        render_overlay(frame, area, app);
    }
    if let Some(request) = &app.pending_approval {
        render_approval(frame, area, request);
    }
}

fn render_header(frame: &mut Frame<'_>, area: Rect, app: &App) {
    let session = app.session_id.as_deref().unwrap_or("off");
    let session = if area.width < 90 && session.chars().count() > 16 {
        let short: String = session.chars().take(13).collect();
        format!("{short}...")
    } else {
        session.to_string()
    };
    let spinner = if app.busy { app.spinner() } else { "" };
    let thinking = match app.thinking_effort {
        Some(ThinkingEffort::Low) => "low",
        Some(ThinkingEffort::Medium) => "medium",
        Some(ThinkingEffort::High) => "high",
        None => "auto",
    };
    let status = format!("{}{}", app.status(), spinner);
    let status_style = match app.status() {
        "approval" => Style::default().fg(Color::Black).bg(Color::Yellow),
        "working" => Style::default().fg(Color::Black).bg(Color::Cyan),
        "auto" => Style::default().fg(Color::Black).bg(Color::Green),
        _ => Style::default().fg(Color::Black).bg(Color::DarkGray),
    };

    let mut spans = vec![
        Span::styled(
            " PITHGRID ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
        ),
        Span::raw(format!(" {}/{} ", app.provider, app.model)),
    ];
    if area.width >= 70 {
        spans.push(Span::styled(
            format!("repo:{}tok ", app.repo_map_tokens),
            Style::default().fg(Color::Blue),
        ));
        spans.push(Span::raw(format!("session:{} ", session)));
        spans.push(Span::styled(
            format!("think:{thinking} "),
            Style::default().fg(Color::Magenta),
        ));
        if area.width < 100 {
            let (input, output, cached, usd) =
                app.cost.as_ref().map_or((0, 0, 0, 0.0), |cost| {
                    (
                        cost.input_tokens,
                        cost.output_tokens,
                        cost.cache_read_input_tokens
                            .saturating_add(cost.cache_creation_input_tokens),
                        cost.session_usd,
                    )
                });
            spans.push(Span::styled(
                format!("I:{input} O:{output} C:{cached} ${usd:.4} "),
                Style::default().fg(Color::Green),
            ));
        }
    }
    if area.width >= 100 {
        let (input, output, cached, usd) =
            app.cost.as_ref().map_or((0, 0, 0, 0.0), |cost| {
                (
                    cost.input_tokens,
                    cost.output_tokens,
                    cost.cache_read_input_tokens
                        .saturating_add(cost.cache_creation_input_tokens),
                    cost.session_usd,
                )
            });
        spans.push(Span::styled(
            format!("In:{input} Out:{output} Cached:{cached} ${usd:.6} "),
            Style::default().fg(Color::Green),
        ));
    }
    spans.push(Span::styled(format!(" {} ", status), status_style));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(Style::default().bg(Color::Black)),
        area,
    );
}

fn render_chat(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let text_width = area.width.saturating_sub(1).max(1);
    let rendered = app.render_chat(text_width);
    let total = rendered.lines.len();
    app.chat_width = text_width;
    app.chat_viewport = area.height as u16;
    let scroll = app.current_scroll(total) as usize;
    let text_area = Rect {
        width: text_width,
        ..area
    };
    frame.render_widget(
        Paragraph::new(rendered.lines).scroll((scroll as u16, 0)),
        text_area,
    );

    app.click_targets.clear();
    for block in rendered.blocks {
        let start = block.start.saturating_sub(scroll);
        let end = block.end.saturating_sub(scroll).min(area.height as usize);
        if start < area.height as usize && end > start {
            app.click_targets.push(crate::app::ClickTarget {
                rect: Rect {
                    x: area.x,
                    y: area.y + start as u16,
                    width: text_width,
                    height: (end - start) as u16,
                },
                block_id: block.id,
            });
        }
    }

    if total > area.height as usize {
        let mut state =
            ScrollbarState::new(total.saturating_sub(area.height as usize)).position(scroll);
        frame.render_stateful_widget(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(None)
                .end_symbol(None),
            Rect {
                x: area.right().saturating_sub(1),
                width: 1,
                ..area
            },
            &mut state,
        );
    }
}

fn render_input(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let border_style = if app.stop_warning() {
        Style::default().fg(Color::Yellow)
    } else if app.pending_approval.is_some() {
        Style::default().fg(Color::Yellow)
    } else {
        Style::default().fg(Color::DarkGray)
    };
    let title = if app.stop_armed {
        Line::from(vec![
            Span::styled(
                " STOP ",
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Press ESC again to stop the model",
                Style::default().fg(Color::Yellow),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled(
                " Input ",
                Style::default().fg(Color::Cyan).add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "Enter send | Shift+Enter newline | PgUp/PgDn scroll | click tool/thinking to expand ",
                Style::default().fg(Color::DarkGray),
            ),
        ])
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    let viewport = app
        .input
        .viewport(inner.height as usize, inner.width as usize);
    let paragraph = if app.input.is_empty() {
        Paragraph::new(Span::styled(
            "Message PithGrid, or type / for commands",
            Style::default().fg(Color::DarkGray),
        ))
    } else {
        Paragraph::new(viewport.lines.join("\n"))
    };
    frame.render_widget(paragraph, inner);
    if app.overlay.is_none() && app.pending_approval.is_none() {
        frame.set_cursor_position((
            inner.x + viewport.cursor.0,
            inner.y + viewport.cursor.1,
        ));
    }
}

fn render_slash_menu(frame: &mut Frame<'_>, input_area: Rect, app: &App) {
    let matches = app.slash_matches();
    if matches.is_empty() {
        return;
    }
    let height = (matches.len() as u16 + 2).min(10).min(input_area.y.saturating_add(input_area.height));
    if height < 3 {
        return;
    }
    let width = input_area.width.min(72);
    if width < 10 {
        return;
    }
    let menu_area = Rect {
        x: input_area.x,
        y: input_area.y.saturating_sub(height),
        width,
        height,
    };
    frame.render_widget(Clear, menu_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan))
        .title(" / commands ");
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
            let style = if index == selected {
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Cyan)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(Color::Gray)
            };
            Line::from(vec![
                Span::styled(format!(" {command:<12}"), style),
                Span::styled(description, style),
            ])
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_overlay(frame: &mut Frame<'_>, area: Rect, app: &mut App) {
    let modal = centered_rect(82, 84, area);
    frame.render_widget(Clear, modal);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Cyan));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);

    match app.overlay.as_ref() {
        Some(Overlay::Models(ModelModal::Providers { selected })) => {
            let lines: Vec<Line<'_>> = ProviderKind::ALL
                .iter()
                .enumerate()
                .map(|(index, kind)| {
                    let style = if index == *selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Cyan)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    Line::from(vec![
                        Span::styled(format!(" {}. ", index + 1), style),
                        Span::styled(kind.label(), style),
                    ])
                })
                .collect();
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .title(" Provider / Model "),
                ),
                inner,
            );
            if inner.height > 6 {
                frame.render_widget(
                    Paragraph::new("Up/Down select | Enter continue | Esc close")
                        .style(Style::default().fg(Color::DarkGray)),
                    Rect {
                        y: inner.bottom().saturating_sub(1),
                        height: 1,
                        ..inner
                    },
                );
            }
        }
        Some(Overlay::Models(ModelModal::BaseUrl { kind, input })) => {
            render_form(
                frame,
                inner,
                &format!("{} base URL", kind.label()),
                input,
                false,
                None,
            );
        }
        Some(Overlay::Models(ModelModal::ApiKey {
            kind,
            base_url,
            input,
            error,
        })) => {
            render_form(
                frame,
                inner,
                &format!("{} API key", kind.label()),
                input,
                true,
                error.as_deref(),
            );
            if inner.height > 3 {
                frame.render_widget(
                    Paragraph::new(format!("Base URL: {base_url}"))
                        .style(Style::default().fg(Color::DarkGray)),
                    Rect {
                        y: inner.bottom().saturating_sub(1),
                        height: 1,
                        ..inner
                    },
                );
            }
        }
        Some(Overlay::Models(ModelModal::Loading { connection })) => {
            let text = format!(
                "{} modelleri çekiliyor {}",
                connection.kind.label(),
                app.spinner()
            );
            frame.render_widget(
                Paragraph::new(text)
                    .style(Style::default().fg(Color::Yellow))
                    .alignment(ratatui::layout::Alignment::Center),
                inner,
            );
        }
        Some(Overlay::Models(ModelModal::Models {
            connection,
            models,
            selected,
            manual,
            manual_input,
            error,
        })) => {
            if *manual {
                render_form(
                    frame,
                    inner,
                    "Model adı",
                    manual_input,
                    false,
                    error.as_deref(),
                );
            } else {
                let title = format!(
                    " {} modelleri — {} ",
                    connection.kind.label(),
                    connection.base_url
                );
                let list_height = inner.height.saturating_sub(2) as usize;
                let start = (*selected).saturating_sub(list_height.saturating_sub(1) / 2);
                let lines: Vec<Line<'_>> = models
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(list_height.max(1))
                    .map(|(index, model)| {
                        let style = if index == *selected {
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::Green)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        Line::from(Span::styled(format!(" {model}"), style))
                    })
                    .collect();
                frame.render_widget(
                    Paragraph::new(lines).block(Block::default().borders(Borders::BOTTOM).title(title)),
                    inner,
                );
                if let Some(error) = error {
                    frame.render_widget(
                        Paragraph::new(format!("Hata: {error}"))
                            .style(Style::default().fg(Color::Red)),
                        Rect {
                            y: inner.bottom().saturating_sub(2),
                            height: 1,
                            ..inner
                        },
                    );
                }
                frame.render_widget(
                    Paragraph::new("Enter connect | m manual model | Esc close")
                        .style(Style::default().fg(Color::DarkGray)),
                    Rect {
                        y: inner.bottom().saturating_sub(1),
                        height: 1,
                        ..inner
                    },
                );
            }
        }
        Some(Overlay::Sessions(modal)) => {
            let title = " Sessions ";
            let list_height = inner.height.saturating_sub(2) as usize;
            let start = modal
                .selected
                .saturating_sub(list_height.saturating_sub(1) / 2);
            let lines: Vec<Line<'_>> = if modal.ids.is_empty() {
                vec![Line::from(" Kayıtlı oturum yok.")]
            } else {
                modal
                    .ids
                    .iter()
                    .enumerate()
                    .skip(start)
                    .take(list_height.max(1))
                    .map(|(index, id)| {
                        let style = if index == modal.selected {
                            Style::default()
                                .fg(Color::Black)
                                .bg(Color::Cyan)
                                .add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        Line::from(Span::styled(format!(" {id}"), style))
                    })
                    .collect()
            };
            frame.render_widget(
                Paragraph::new(lines).block(Block::default().borders(Borders::BOTTOM).title(title)),
                inner,
            );
            frame.render_widget(
                Paragraph::new("Enter resume | Esc close")
                    .style(Style::default().fg(Color::DarkGray)),
                Rect {
                    y: inner.bottom().saturating_sub(1),
                    height: 1,
                    ..inner
                },
            );
        }
        Some(Overlay::Thinking(modal)) => {
            let options = [
                ("Auto (provider default)", "Sağlayıcının varsayılanı korunur"),
                ("Low", "Düşük reasoning/thinking bütçesi"),
                ("Medium", "Dengeli reasoning/thinking bütçesi"),
                ("High", "Yüksek reasoning/thinking bütçesi"),
            ];
            let lines: Vec<Line<'_>> = options
                .iter()
                .enumerate()
                .map(|(index, (name, description))| {
                    let style = if index == modal.selected {
                        Style::default()
                            .fg(Color::Black)
                            .bg(Color::Magenta)
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default()
                    };
                    Line::from(vec![
                        Span::styled(format!(" {name:<26}"), style),
                        Span::styled(*description, style),
                    ])
                })
                .collect();
            frame.render_widget(
                Paragraph::new(lines).block(
                    Block::default()
                        .borders(Borders::BOTTOM)
                        .title(" Thinking effort "),
                ),
                inner,
            );
            frame.render_widget(
                Paragraph::new("Up/Down select | Enter apply | Esc close")
                    .style(Style::default().fg(Color::DarkGray)),
                Rect {
                    y: inner.bottom().saturating_sub(1),
                    height: 1,
                    ..inner
                },
            );
        }
        None => {}
    }
}

fn render_form(
    frame: &mut Frame<'_>,
    area: Rect,
    label: &str,
    input: &InputEditor,
    masked: bool,
    error: Option<&str>,
) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(1),
            Constraint::Length(3),
            Constraint::Min(1),
            Constraint::Length(1),
        ])
        .split(area);
    frame.render_widget(
        Paragraph::new(label).style(Style::default().fg(Color::Yellow)),
        chunks[0],
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::DarkGray));
    let inner = block.inner(chunks[1]);
    frame.render_widget(block, chunks[1]);
    let mut viewport = input.clone().viewport(inner.height as usize, inner.width as usize);
    if masked {
        viewport.lines = viewport
            .lines
            .into_iter()
            .map(|line| {
                line.chars()
                    .map(|character| if character == '\n' { '\n' } else { '*' })
                    .collect()
            })
            .collect();
    }
    frame.render_widget(Paragraph::new(viewport.lines.join("\n")), inner);
    if inner.width > 0 && inner.height > 0 {
        frame.set_cursor_position((
            inner.x + viewport.cursor.0,
            inner.y + viewport.cursor.1,
        ));
    }
    if let Some(error) = error {
        frame.render_widget(
            Paragraph::new(error).style(Style::default().fg(Color::Red)),
            chunks[2],
        );
    }
    frame.render_widget(
        Paragraph::new("Enter continue | Esc back").style(Style::default().fg(Color::DarkGray)),
        chunks[3],
    );
}

fn render_approval(frame: &mut Frame<'_>, area: Rect, request: &crate::app::ApprovalRequest) {
    let modal = centered_rect(76, 78, area);
    frame.render_widget(Clear, modal);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(Color::Yellow))
        .title(Line::from(vec![Span::styled(
            format!(" Approval required: {} ", request.tool),
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )]));
    let inner = block.inner(modal);
    frame.render_widget(block, modal);
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(1), Constraint::Min(1), Constraint::Length(1)])
        .split(inner);

    let preview = approval_preview(request);
    let max_lines = chunks[1].height as usize;
    let lines: Vec<Line<'_>> = preview
        .iter()
        .take(max_lines)
        .map(|line| {
            let style = if line.starts_with('+') {
                Style::default().fg(Color::Green)
            } else if line.starts_with('-') {
                Style::default().fg(Color::Red)
            } else if line.starts_with('$') {
                Style::default().fg(Color::Cyan)
            } else {
                Style::default()
            };
            Line::from(Span::styled(line.clone(), style))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), chunks[1]);
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                "Y/E",
                Style::default().fg(Color::Green).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" allow  "),
            Span::styled(
                "N/H",
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" deny  "),
            Span::styled(
                "A",
                Style::default().fg(Color::Yellow).add_modifier(Modifier::BOLD),
            ),
            Span::raw(" auto-approve this session"),
        ])),
        chunks[2],
    );
}

fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let width = if area.width >= 40 {
        (area.width as u32 * percent_x as u32 / 100) as u16
    } else {
        area.width
    };
    let height = if area.height >= 12 {
        (area.height as u32 * percent_y as u32 / 100) as u16
    } else {
        area.height
    };
    Rect {
        x: area.x + (area.width.saturating_sub(width)) / 2,
        y: area.y + (area.height.saturating_sub(height)) / 2,
        width,
        height,
    }
}
