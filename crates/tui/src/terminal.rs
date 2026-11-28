use std::{
    io::{self, Stdout},
    sync::atomic::{AtomicU16, Ordering},
};

use crossterm::{
    cursor, execute,
    style::Print,
    terminal::{disable_raw_mode, enable_raw_mode},
};

/// Screen row just below the inline viewport. The shell prompt must resume
/// there, even after a panic, instead of landing on top of the last frame.
static VIEWPORT_BOTTOM: AtomicU16 = AtomicU16::new(0);

pub fn record_viewport_bottom(row: u16) {
    VIEWPORT_BOTTOM.store(row, Ordering::Relaxed);
}

pub struct TerminalGuard;

impl TerminalGuard {
    /// Takes over the terminal in place: no alternate screen, so everything
    /// scrolled above the viewport stays in the terminal history.
    pub fn enter() -> io::Result<Self> {
        enable_raw_mode()?;
        let setup = (|| -> io::Result<()> {
            // Drop to a fresh line so the command that launched us stays visible.
            execute!(
                io::stdout(),
                crossterm::event::EnableMouseCapture,
                crossterm::event::EnableBracketedPaste,
                Print("\r\n")
            )?;
            Ok(())
        })();
        if let Err(error) = setup {
            let _ = restore_terminal();
            return Err(error);
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = restore_terminal();
    }
}

pub fn install_panic_hook() {
    let _ = ctrlc::set_handler(|| {
        let _ = restore_terminal();
        std::process::exit(130);
    });
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = restore_terminal();
        previous(info);
    }));
}

/// Hands the terminal back without clearing it. The last frame stays on
/// screen and the cursor moves to the line beneath it.
pub fn restore_terminal() -> io::Result<()> {
    let mut stdout: Stdout = io::stdout();
    let _ = execute!(
        stdout,
        crossterm::event::DisableMouseCapture,
        crossterm::event::DisableBracketedPaste
    );
    let bottom = VIEWPORT_BOTTOM.swap(0, Ordering::Relaxed);
    if bottom > 0 {
        let _ = execute!(stdout, cursor::MoveTo(0, bottom.saturating_sub(1)));
    }
    let _ = disable_raw_mode();
    let _ = execute!(stdout, cursor::Show, Print("\r\n"));
    Ok(())
}
