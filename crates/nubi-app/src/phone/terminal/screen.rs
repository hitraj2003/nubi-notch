//! Turns what a Windows pseudo console draws into plain text that is only ever added at the end.
//!
//! The console draws lines again and moves around, so the letters cannot be passed on as they come. This keeps the
//! screen, and gives out each line once: a finished line as a whole, the line with the cursor as far as it is written.

pub const COLUMNS: usize = 120;
pub const ROWS: usize = 30;

#[derive(Clone)]
struct Row {
    /// One text per column. Empty: the second half of a wide letter.
    cells: Vec<String>,
    /// It goes on in the next row.
    wrapped: bool,
}

impl Row {
    fn new() -> Self {
        Self { cells: vec![" ".into(); COLUMNS], wrapped: false }
    }
    fn text(&self) -> String {
        self.cells.concat().trim_end().into()
    }
    fn blank(&self) -> bool {
        self.cells.iter().all(|cell| cell.trim().is_empty())
    }
}

/// Where the reading of a control sequence stands. It can go on in the next piece.
#[derive(Default)]
enum Reading {
    #[default]
    Text,
    Escape,
    /// One more letter belongs to it, such as in `ESC ( B`.
    Skip,
    Sequence(String),
    /// A title or link, until BEL or `ESC \`. True: the last letter was ESC.
    Title(bool),
}

/// The screen, and what of it was given out.
#[derive(Clone)]
struct Page {
    rows: Vec<Row>,
    row: usize,
    /// `COLUMNS` after the last letter of a full row.
    column: usize,
    /// The finished rows from the top, as they were given out.
    sent: Vec<String>,
    /// What was given out of the row after those.
    part: String,
}

impl Page {
    fn new() -> Self {
        Self { rows: vec![Row::new(); ROWS], row: 0, column: 0, sent: vec![], part: String::new() }
    }
}

pub struct Screen {
    page: Page,
    /// The page below a full-screen program.
    below: Option<Page>,
    saved: (usize, usize),
    hidden: bool,
    reading: Reading,
    /// The start of a letter whose other bytes are still to come.
    bytes: Vec<u8>,
    out: String,
    reply: String,
}

impl Screen {
    pub fn new() -> Self {
        Self { page: Page::new(), below: None, saved: (0, 0), hidden: false, reading: Reading::Text, bytes: vec![], out: String::new(), reply: String::new() }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
        let bytes = std::mem::take(&mut self.bytes);
        let mut rest = bytes.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => return text.chars().for_each(|c| self.letter(c)),
                Err(error) => {
                    let (good, bad) = rest.split_at(error.valid_up_to());
                    std::str::from_utf8(good).unwrap_or_default().chars().for_each(|c| self.letter(c));
                    let Some(wrong) = error.error_len() else {
                        self.bytes = bad.to_vec();
                        return;
                    };
                    self.letter('\u{fffd}');
                    rest = &bad[wrong..];
                }
            }
        }
    }

    /// What the console asked for, such as the place of the cursor. It waits for these answers.
    pub fn reply(&mut self) -> String {
        std::mem::take(&mut self.reply)
    }

    /// The text that came since the last time. `quiet`: nothing changes any more, so a line that was drawn
    /// over is given out again; while it changes, such as a percentage, that waits.
    pub fn take(&mut self, quiet: bool) -> String {
        // The cursor is hidden while the console draws.
        if self.hidden && !quiet {
            return std::mem::take(&mut self.out);
        }
        self.look_above(quiet);
        while self.page.sent.len() < self.page.row {
            self.finish();
        }
        if self.page.sent.len() == self.page.row {
            let page = &mut self.page;
            let now = page.rows[page.row].cells[..page.column.min(COLUMNS)].concat();
            if let Some(more) = now.strip_prefix(page.part.as_str()) {
                self.out += more;
                page.part = now;
            } else if quiet && !page.part.starts_with(&now) {
                self.out += "\n";
                self.out += &now;
                page.part = now;
            }
        }
        std::mem::take(&mut self.out)
    }

    /// The last text, when the shell has ended.
    pub fn end(&mut self) -> String {
        self.hidden = false;
        let text = self.take(true);
        if self.page.part.is_empty() { text } else { text + "\n" }
    }

    /// Rows that were given out and are different now.
    fn look_above(&mut self, quiet: bool) {
        let page = &mut self.page;
        let differs = |page: &Page, at: usize| page.sent.get(at).is_none_or(|sent| *sent != page.rows[at].text());
        if page.row < page.sent.len() && page.rows[page.row + 1..].iter().all(Row::blank) {
            // The screen was cleared from here on and is written anew.
            let from = (0..page.row).find(|at| differs(page, *at)).unwrap_or(page.row);
            page.sent.truncate(from);
            if !std::mem::take(&mut page.part).is_empty() {
                self.out += "\n";
            }
        } else if quiet {
            for at in 0..page.sent.len() {
                if differs(page, at) && !page.rows[at].blank() {
                    if !std::mem::take(&mut page.part).is_empty() {
                        self.out += "\n";
                    }
                    page.sent[at] = page.rows[at].text();
                    self.out += &page.sent[at];
                    self.out += "\n";
                }
            }
        }
    }

    /// Gives out the next row as a whole.
    fn finish(&mut self) {
        let page = &mut self.page;
        let row = &page.rows[page.sent.len()];
        let text = row.text();
        let part = std::mem::take(&mut page.part);
        if let Some(more) = text.strip_prefix(part.as_str()) {
            self.out += more;
        } else if part.trim_end() != text {
            self.out += "\n";
            self.out += &text;
        }
        if !row.wrapped {
            self.out += "\n";
        }
        page.sent.push(text);
    }

    fn letter(&mut self, c: char) {
        match std::mem::take(&mut self.reading) {
            Reading::Text => self.text(c),
            Reading::Skip => {}
            Reading::Escape => match c {
                '[' => self.reading = Reading::Sequence(String::new()),
                ']' | 'P' | '_' | '^' | 'X' => self.reading = Reading::Title(false),
                '(' | ')' | '*' | '+' | '#' | '%' | ' ' => self.reading = Reading::Skip,
                '7' => self.saved = (self.page.row, self.page.column),
                '8' => (self.page.row, self.page.column) = self.saved,
                'M' if self.page.row > 0 => self.page.row -= 1,
                'c' => self.clear(),
                '\u{1b}' => self.reading = Reading::Escape,
                _ => {}
            },
            Reading::Sequence(mut text) => match c {
                '\u{40}'..='\u{7e}' => self.sequence(&text, c),
                '\u{1b}' => self.reading = Reading::Escape,
                _ => {
                    // Longer ones are nonsense. They end the same way, but take no memory.
                    if text.len() < 64 {
                        text.push(c);
                    }
                    self.reading = Reading::Sequence(text);
                }
            },
            Reading::Title(escape) => match c {
                '\u{7}' => {}
                '\\' if escape => {}
                _ => self.reading = Reading::Title(c == '\u{1b}'),
            },
        }
    }

    fn text(&mut self, c: char) {
        let page = &mut self.page;
        match c {
            '\u{1b}' => self.reading = Reading::Escape,
            '\r' => page.column = 0,
            '\n' | '\u{b}' | '\u{c}' => {
                page.rows[page.row].wrapped = false;
                self.down();
            }
            '\u{8}' => page.column = page.column.min(COLUMNS - 1).saturating_sub(1),
            '\t' => page.column = (page.column / 8 * 8 + 8).min(COLUMNS - 1),
            _ if c.is_control() => {}
            _ => self.put(c),
        }
    }

    fn put(&mut self, c: char) {
        let width = width(c);
        if width == 0 {
            let page = &mut self.page;
            let mut at = page.column.saturating_sub(1);
            while at > 0 && page.rows[page.row].cells[at].is_empty() {
                at -= 1;
            }
            // Accents belong to the letter before. A pile of them is a joke.
            let cell = &mut page.rows[page.row].cells[at];
            if cell.len() < 32 {
                cell.push(c);
            }
            return;
        }
        if self.page.column + width > COLUMNS {
            self.page.rows[self.page.row].wrapped = true;
            self.down();
            self.page.column = 0;
        }
        let page = &mut self.page;
        let row = &mut page.rows[page.row];
        row.cells[page.column] = c.into();
        if width == 2 {
            row.cells[page.column + 1].clear();
        }
        page.column += width;
        if page.column < COLUMNS && row.cells[page.column].is_empty() {
            row.cells[page.column] = " ".into();
        }
    }

    /// The next row. At the bottom everything moves up, and the top row is given out before it is gone.
    fn down(&mut self) {
        if self.page.row + 1 < ROWS {
            self.page.row += 1;
            return;
        }
        if self.page.sent.is_empty() {
            self.finish();
        }
        self.page.sent.remove(0);
        self.page.rows.remove(0);
        self.page.rows.push(Row::new());
    }

    /// An empty screen. What was on it is given out first.
    fn clear(&mut self) {
        let last = self.page.rows.iter().rposition(|row| !row.blank()).map_or(0, |last| last + 1);
        while self.page.sent.len() < last {
            self.finish();
        }
        if !self.page.part.is_empty() {
            self.out += "\n";
        }
        self.page = Page { row: self.page.row, column: self.page.column, ..Page::new() };
        // Empty rows above the cursor are not worth a line.
        self.page.sent = vec![String::new(); self.page.row];
    }

    fn sequence(&mut self, text: &str, end: char) {
        let plain = text.trim_start_matches(['?', '>', '=', '<', '!']);
        let marked = plain.len() < text.len();
        let numbers: Vec<usize> = plain.split(';').map(|number| number.parse().unwrap_or(0)).collect();
        let first = numbers[0];
        let many = first.clamp(1, 1000);
        if marked {
            match (end, first) {
                ('h', 25) => self.hidden = false,
                ('l', 25) => self.hidden = true,
                ('h', 1049 | 1047 | 47) if self.below.is_none() => {
                    let page = Page { row: self.page.row, column: self.page.column, ..Page::new() };
                    self.below = Some(std::mem::replace(&mut self.page, page));
                    self.page.sent = vec![String::new(); self.page.row];
                    if self.below.as_ref().is_some_and(|below| !below.part.is_empty()) {
                        self.out += "\n";
                    }
                }
                ('l', 1049 | 1047 | 47) => {
                    if let Some(below) = self.below.take() {
                        self.clear();
                        self.page = below;
                        // That row was ended when the program opened.
                        self.page.part.clear();
                    }
                }
                _ => {}
            }
            return;
        }
        if end == 'J' && (first >= 2 || (first == 0 && (self.page.row, self.page.column) == (0, 0))) {
            if first != 3 {
                self.clear();
            }
            return;
        }
        let page = &mut self.page;
        let (row, column) = (page.row, page.column.min(COLUMNS - 1));
        match end {
            'H' | 'f' => {
                page.row = many.min(ROWS) - 1;
                page.column = numbers.get(1).copied().unwrap_or(1).clamp(1, COLUMNS) - 1;
            }
            'A' => page.row = row.saturating_sub(many),
            'B' => page.row = (row + many).min(ROWS - 1),
            'C' => page.column = (column + many).min(COLUMNS - 1),
            'D' => page.column = column.saturating_sub(many),
            'E' => (page.row, page.column) = ((row + many).min(ROWS - 1), 0),
            'F' => (page.row, page.column) = (row.saturating_sub(many), 0),
            'G' | '`' => page.column = many.min(COLUMNS) - 1,
            'd' => page.row = many.min(ROWS) - 1,
            'J' => {
                let (rows, cells) = if first == 0 { (row + 1..ROWS, column..COLUMNS) } else { (0..row, 0..column + 1) };
                page.rows[rows].fill(Row::new());
                page.rows[row].cells[cells].fill(" ".into());
            }
            // Behind a full row there is nothing to erase.
            'K' if first == 0 && page.column >= COLUMNS => {}
            'K' => {
                let cells = match first { 0 => column..COLUMNS, 1 => 0..column + 1, _ => 0..COLUMNS };
                page.rows[row].cells[cells].fill(" ".into());
                if first != 1 {
                    page.rows[row].wrapped = false;
                }
            }
            'X' => page.rows[row].cells[column..(column + many).min(COLUMNS)].fill(" ".into()),
            'P' => {
                let cells = &mut page.rows[row].cells;
                cells.drain(column..(column + many).min(COLUMNS));
                cells.resize(COLUMNS, " ".into());
            }
            '@' => {
                let cells = &mut page.rows[row].cells;
                cells.splice(column..column, std::iter::repeat_n(" ".to_string(), many.min(COLUMNS)));
                cells.truncate(COLUMNS);
            }
            'L' | 'M' => {
                for _ in 0..many.min(ROWS - row) {
                    let (from, to) = if end == 'L' { (ROWS - 1, row) } else { (row, ROWS - 1) };
                    page.rows.remove(from);
                    page.rows.insert(to, Row::new());
                }
            }
            's' => self.saved = (page.row, page.column),
            'u' => (page.row, page.column) = self.saved,
            'c' if first == 0 => self.reply += "\u{1b}[?1;0c",
            'n' if first == 6 => self.reply += &format!("\u{1b}[{};{}R", row + 1, column + 1),
            'n' if first == 5 => self.reply += "\u{1b}[0n",
            _ => {}
        }
    }
}

/// How many columns the console gives a letter.
fn width(c: char) -> usize {
    match c as u32 {
        0x300..=0x36f | 0x200b..=0x200f | 0x20d0..=0x20ff | 0xfe00..=0xfe0f | 0xfeff => 0,
        0x1100..=0x115f | 0x2e80..=0xa4cf | 0xac00..=0xd7a3 | 0xf900..=0xfaff | 0xfe30..=0xfe6f | 0xff00..=0xff60 | 0xffe0..=0xffe6 | 0x1f300..=0x1faff | 0x20000..=0x3fffd => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The pieces arrive one after the other, and the phone looks after each.
    fn shown(pieces: &[&str]) -> String {
        let mut screen = Screen::new();
        pieces.iter().map(|piece| { screen.feed(piece.as_bytes()); screen.take(false) }).collect::<String>() + &screen.take(true)
    }

    #[test]
    fn colors_titles_and_cursor_moves_are_no_text() {
        assert_eq!(shown(&["\x1b[?25l\x1b[2J\x1b[m\x1b[H\x1b]0;C:\\Windows\x07\x1b[?25hPS C:\\> "]), "PS C:\\> ");
        assert_eq!(shown(&["\x1b[93mecho\x1b[m a\x1b]8;;http://x\x1b\\link\x1b(B\r\n"]), "echo alink\n");
    }

    #[test]
    fn sequences_and_letters_cut_in_two_are_put_together() {
        let all = "\x1b[93mé日👍\x1b[m\x1b]0;title\x07!\r\nnext\u{301}".as_bytes();
        for at in 0..all.len() {
            let mut screen = Screen::new();
            screen.feed(&all[..at]);
            let first = screen.take(false);
            screen.feed(&all[at..]);
            assert_eq!(first + &screen.take(true), "é日👍!\nnext\u{301}", "{at}");
        }
        let mut screen = Screen::new();
        screen.feed(b"a\xffb");
        assert_eq!(screen.take(true), "a\u{fffd}b");
    }

    #[test]
    fn a_line_drawn_again_shows_once() {
        assert_eq!(shown(&["PS> ", "\x1b[1;5Hd", "\x1b[1;5H\x1b[93mdir", "\r\nfile\r\nPS> "]), "PS> dir\nfile\nPS> ");
        // The whole screen again.
        assert_eq!(shown(&["one\r\ntwo\r\nPS> ", "\x1b[H\x1b[Kone\r\n\x1b[Ktwo\r\n\x1b[KPS> "]), "one\ntwo\nPS> ");
        // A wrong letter is taken back before anyone looks.
        assert_eq!(shown(&["PS> dix\x08 \x08r\r\n"]), "PS> dir\n");
        // Enter at an empty prompt.
        assert_eq!(shown(&["PS> ", "\r\nPS> "]), "PS> \nPS> ");
    }

    #[test]
    fn a_percentage_shows_its_last_state_only() {
        assert_eq!(shown(&["10%", "\r20%", "\r30%", "\r100%\r\ndone"]), "10%\n100%\ndone");
        assert_eq!(shown(&["10%", "\r20%"]), "10%\n20%");
        // Lines above that change: only the new ones, once it is quiet.
        assert_eq!(shown(&["a: wait\r\nb: wait\r\n", "\x1b[2A\x1b[Ka: done\x1b[2B\r"]), "a: wait\nb: wait\na: done\n");
    }

    #[test]
    fn nothing_is_lost_when_much_comes_at_once() {
        let all: String = (0..500).map(|n| format!("line {n}\r\n")).collect();
        let want = all.replace('\r', "");
        assert_eq!(shown(&[&all]), want);
        let pieces: Vec<&str> = all.as_bytes().chunks(37).map(|piece| std::str::from_utf8(piece).unwrap()).collect();
        assert_eq!(shown(&pieces), want);
    }

    #[test]
    fn a_long_line_stays_one_line() {
        let long = "x".repeat(COLUMNS * 2 + 5);
        assert_eq!(shown(&[&long, "\r\nend"]), format!("{long}\nend"));
        let full = "y".repeat(COLUMNS);
        assert_eq!(shown(&[&full, "\x1b[K\r\nend"]), format!("{full}\nend"));
    }

    #[test]
    fn after_clearing_the_new_text_shows() {
        assert_eq!(shown(&["PS> cls", "\r\n\x1b[2J\x1b[HPS> ", "dir"]), "PS> cls\nPS> dir");
        assert_eq!(shown(&["a\r\nPS> cls\r\n", "\x1b[H\x1b[K\r\n\x1b[K\r\n\x1b[K\x1b[HPS> "]), "a\nPS> cls\nPS> ");
    }

    #[test]
    fn a_full_screen_program_leaves_the_text_below_alone() {
        assert_eq!(shown(&["one\r\nPS> vi\r\n", "\x1b[?1049h\x1b[2J\x1b[Hfile", "\x1b[?1049l\x1b[Hone\r\nPS> vi\r\nPS> "]), "one\nPS> vi\nfile\nPS> ");
    }

    #[test]
    fn questions_of_the_console_are_answered() {
        let mut screen = Screen::new();
        screen.feed(b"ab\x1b[6n\x1b[c");
        assert_eq!((screen.reply().as_str(), screen.reply().as_str()), ("\x1b[1;3R\x1b[?1;0c", ""));
    }

    #[test]
    fn nonsense_does_no_harm() {
        let mut screen = Screen::new();
        for end in ('@'..='~').chain(['\u{1b}', '\u{7}']) {
            for numbers in ["", "0", "99999999999999999999", "999;999", "1;1", "?1049", "?", "30;120"] {
                screen.feed(format!("日x\x1b[{numbers}{end}日\u{301}\t\x08").as_bytes());
                screen.take(false);
            }
        }
        screen.end();
    }
}
