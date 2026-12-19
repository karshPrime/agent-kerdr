//! Pinned prompt: a shell pane drawn with its prompt on the top line and each
//! command's output below it, newest first.
//!
//! The terminal itself is untouched: the shell, its line editor and every
//! program see an ordinary terminal. Only presentation changes. Shell
//! integration marks (OSC 133) tell us where each prompt and each command's
//! output start; those rows are tracked through scrolling and reflow, and the
//! pane is drawn by reordering them.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};

use super::osc::CommandMark;

/// Commands remembered per pane; older ones lose their header but keep their output.
pub(super) const COMMAND_HISTORY_LIMIT: usize = 1000;

// Off until the app applies its configuration, so bare panes in tests draw as plain terminals.
static PINNED_PROMPT_ENABLED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_enabled(enabled: bool) {
    PINNED_PROMPT_ENABLED.store(enabled, Ordering::Relaxed);
}

pub(crate) fn is_enabled() -> bool {
    PINNED_PROMPT_ENABLED.load(Ordering::Relaxed)
}

/// One prompt and the command typed at it, if any.
#[derive(Debug)]
pub(super) struct CommandRecord {
    pub(super) prompt_row: crate::ghostty::TrackedRow,
    pub(super) output_row: Option<crate::ghostty::TrackedRow>,
    pub(super) command: Option<String>,
    pub(super) outcome: Option<CommandOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CommandOutcome {
    pub(super) exit_code: Option<i32>,
    pub(super) finished_at: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct CommandHistory {
    records: VecDeque<CommandRecord>,
}

impl CommandHistory {
    pub(super) fn records(&self) -> &VecDeque<CommandRecord> {
        &self.records
    }

    /// True while the newest command has started and not yet finished.
    pub(super) fn command_running(&self) -> bool {
        self.records
            .back()
            .is_some_and(|record| record.output_row.is_some() && record.outcome.is_none())
    }

    pub(super) fn is_active(&self) -> bool {
        !self.records.is_empty()
    }

    /// Applies a mark once the terminal has processed every byte before it, so
    /// the cursor is where the mark was written.
    pub(super) fn apply(&mut self, mark: CommandMark, terminal: &mut crate::ghostty::Terminal) {
        match mark {
            CommandMark::PromptStart => {
                let Ok(prompt_row) = terminal.track_cursor_row() else {
                    return;
                };
                self.records.push_back(CommandRecord {
                    prompt_row,
                    output_row: None,
                    command: None,
                    outcome: None,
                });
                while self.records.len() > COMMAND_HISTORY_LIMIT {
                    self.records.pop_front();
                }
            }
            CommandMark::CommandLine(command) => {
                if let Some(record) = self.records.back_mut() {
                    record.command = (!command.is_empty()).then_some(command);
                }
            }
            CommandMark::CommandStart => {
                let Some(record) = self.records.back_mut() else {
                    return;
                };
                if record.output_row.is_none() {
                    record.output_row = terminal.track_cursor_row().ok();
                }
            }
            CommandMark::ScreenCleared => {
                // Full-screen programs such as vim clear their own screen, not the shell's.
                if matches!(
                    terminal.active_screen(),
                    Ok(crate::ghostty::ActiveScreen::Alternate)
                ) {
                    return;
                }
                // Cleared at a prompt (Ctrl+L), the prompt is redrawn where the cursor now is.
                let at_prompt = self
                    .records
                    .back()
                    .is_some_and(|record| record.output_row.is_none());
                self.records.clear();
                if at_prompt {
                    self.apply(CommandMark::PromptStart, terminal);
                }
            }
            CommandMark::CommandFinished { exit_code } => {
                let Some(record) = self
                    .records
                    .back_mut()
                    .filter(|record| record.output_row.is_some() && record.outcome.is_none())
                else {
                    return;
                };
                record.outcome = Some(CommandOutcome {
                    exit_code,
                    finished_at: crate::platform::local_datetime().and_then(format_clock),
                });
            }
        }
    }
}

fn format_clock(datetime: time::PrimitiveDateTime) -> Option<String> {
    let (hour, minute, second) = datetime.as_hms();
    Some(format!("{hour:02}:{minute:02}:{second:02}"))
}

/// Where one command's rows sit in the terminal, resolved for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct BlockRows {
    /// Index into the command history.
    pub(super) record: usize,
    pub(super) prompt_row: usize,
    pub(super) output_row: Option<usize>,
}

/// One row of the pinned view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PinnedLine {
    /// A terminal screen row, drawn as it is.
    Row(usize),
    /// The summary line above a finished command's output.
    Header(usize),
    /// The empty line that sets each header apart from what is above it.
    Gap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PinnedView {
    pub(super) lines: Vec<PinnedLine>,
    pub(super) cursor_line: Option<usize>,
    /// Lines below the prompt that scrolling can reach.
    pub(super) scrollable_lines: usize,
}

pub(super) struct PinnedLayoutInput<'a> {
    /// Commands whose prompt row is still on screen, oldest first.
    pub(super) blocks: &'a [BlockRows],
    pub(super) total_rows: usize,
    pub(super) cursor_row: usize,
    pub(super) height: usize,
    /// Lines scrolled back from the newest output.
    pub(super) scroll: usize,
    pub(super) running: bool,
}

/// Lays out the pinned view. `row_is_blank` reports rows with no visible text,
/// so trailing blank rows of each command's output are not shown.
pub(super) fn layout(
    input: &PinnedLayoutInput<'_>,
    mut row_is_blank: impl FnMut(usize) -> bool,
) -> Option<PinnedView> {
    let (current, older) = input.blocks.split_last()?;
    if input.height == 0 || current.prompt_row >= input.total_rows {
        return None;
    }

    let mut trimmed_end = |start: usize, end: usize, keep: Option<usize>| {
        let mut end = end;
        while end > start && keep.is_none_or(|row| row + 1 < end) && row_is_blank(end - 1) {
            end -= 1;
        }
        end
    };

    // The top: the current prompt, or the running command's prompt line.
    let (top_end, running_output) = match (input.running, current.output_row) {
        (true, Some(output_row)) if output_row >= current.prompt_row => {
            let output_end = trimmed_end(output_row, input.total_rows, Some(input.cursor_row));
            (output_row, Some(output_row..output_end))
        }
        _ => {
            let end = trimmed_end(current.prompt_row, input.total_rows, Some(input.cursor_row));
            (end.max(current.prompt_row + 1), None)
        }
    };
    let top = (current.prompt_row..top_end).collect::<Vec<_>>();
    let top_shown = top.len().min(input.height);
    let top_skip = top.len() - top_shown;

    let mut below = Vec::new();
    if let Some(rows) = running_output.clone() {
        below.extend(rows.map(PinnedLine::Row));
    }
    let mut next_prompt = current.prompt_row;
    for block in older.iter().rev() {
        let block_end = next_prompt.min(input.total_rows);
        next_prompt = block.prompt_row;
        let Some(output_row) = block.output_row.filter(|row| *row <= block_end) else {
            continue;
        };
        below.extend([PinnedLine::Gap, PinnedLine::Header(block.record)]);
        let output_end = trimmed_end(output_row, block_end, None);
        below.extend((output_row..output_end).map(PinnedLine::Row));
    }

    let available = input.height - top_shown;
    let running_len = running_output.as_ref().map_or(0, ExactSizeIterator::len);
    let follow_running = input.scroll == 0 && running_len > available;
    let scroll = input.scroll.min(below.len().saturating_sub(1));
    let start = if follow_running {
        running_len - available
    } else {
        scroll
    };

    let mut lines = top[top_skip..]
        .iter()
        .copied()
        .map(PinnedLine::Row)
        .collect::<Vec<_>>();
    lines.extend(below.iter().skip(start).take(available).copied());

    let cursor_line = (input.scroll == 0)
        .then(|| {
            lines
                .iter()
                .position(|line| *line == PinnedLine::Row(input.cursor_row))
        })
        .flatten();

    Some(PinnedView {
        lines,
        cursor_line,
        scrollable_lines: below.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(record: usize, prompt_row: usize, output_row: Option<usize>) -> BlockRows {
        BlockRows {
            record,
            prompt_row,
            output_row,
        }
    }

    fn rows(lines: &[PinnedLine]) -> Vec<String> {
        lines
            .iter()
            .map(|line| match line {
                PinnedLine::Row(row) => format!("r{row}"),
                PinnedLine::Header(record) => format!("h{record}"),
                PinnedLine::Gap => "-".to_owned(),
            })
            .collect()
    }

    #[test]
    fn prompt_sits_on_top_with_newest_output_below() {
        // r0 prompt, r1-2 output of command 0; r3 prompt, r4 output of command 1; r5 prompt.
        let blocks = [
            block(0, 0, Some(1)),
            block(1, 3, Some(4)),
            block(2, 5, None),
        ];
        let view = layout(
            &PinnedLayoutInput {
                blocks: &blocks,
                total_rows: 8,
                cursor_row: 5,
                height: 8,
                scroll: 0,
                running: false,
            },
            |row| row >= 6,
        )
        .unwrap();
        assert_eq!(
            rows(&view.lines),
            ["r5", "-", "h1", "r4", "-", "h0", "r1", "r2"]
        );
        assert_eq!(view.cursor_line, Some(0));
    }

    #[test]
    fn old_output_runs_off_the_bottom_and_scrolls_back() {
        let blocks = [
            block(0, 0, Some(1)),
            block(1, 5, Some(6)),
            block(2, 8, None),
        ];
        let input = PinnedLayoutInput {
            blocks: &blocks,
            total_rows: 9,
            cursor_row: 8,
            height: 4,
            scroll: 0,
            running: false,
        };
        let view = layout(&input, |_| false).unwrap();
        assert_eq!(rows(&view.lines), ["r8", "-", "h1", "r6"]);
        let scrolled = layout(&PinnedLayoutInput { scroll: 4, ..input }, |_| false).unwrap();
        assert_eq!(rows(&scrolled.lines), ["r8", "-", "h0", "r1"]);
        assert_eq!(scrolled.cursor_line, None);
    }

    #[test]
    fn running_command_follows_its_newest_output() {
        let blocks = [block(0, 0, Some(1))];
        let view = layout(
            &PinnedLayoutInput {
                blocks: &blocks,
                total_rows: 10,
                cursor_row: 9,
                height: 4,
                scroll: 0,
                running: true,
            },
            |_| false,
        )
        .unwrap();
        assert_eq!(rows(&view.lines), ["r0", "r7", "r8", "r9"]);
        assert_eq!(view.cursor_line, Some(3));
    }

    #[test]
    fn prompts_without_a_command_are_left_out() {
        let blocks = [block(0, 0, Some(1)), block(1, 2, None), block(2, 3, None)];
        let view = layout(
            &PinnedLayoutInput {
                blocks: &blocks,
                total_rows: 4,
                cursor_row: 3,
                height: 5,
                scroll: 0,
                running: false,
            },
            |_| false,
        )
        .unwrap();
        assert_eq!(rows(&view.lines), ["r3", "-", "h0", "r1"]);
    }

    #[test]
    fn trailing_blank_output_is_trimmed() {
        let blocks = [block(0, 0, Some(1)), block(1, 5, None)];
        let view = layout(
            &PinnedLayoutInput {
                blocks: &blocks,
                total_rows: 6,
                cursor_row: 5,
                height: 6,
                scroll: 0,
                running: false,
            },
            |row| row >= 2,
        )
        .unwrap();
        assert_eq!(rows(&view.lines), ["r5", "-", "h0", "r1"]);
    }
}
