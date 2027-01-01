//! Puts two changed versions of a text together, line by line.
use similar::{capture_diff_slices, Algorithm, DiffOp};

/// Text only: nothing for pictures and other bytes.
fn lines(bytes: &[u8]) -> Option<Vec<&str>> {
    let text = std::str::from_utf8(bytes).ok().filter(|text| !text.contains('\0'))?;
    Some(text.split_inclusive('\n').collect())
}

struct Edit<'a> {
    /// The lines of the old text that go.
    from: usize,
    to: usize,
    new: &'a [&'a str],
}

fn edits<'a>(old: &[&str], new: &'a [&'a str]) -> Vec<Edit<'a>> {
    let mut all: Vec<Edit> = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, old, new) {
        if matches!(op, DiffOp::Equal { .. }) {
            continue;
        }
        let (gone, came) = (op.old_range(), op.new_range());
        match all.last_mut() {
            // A deletion and an insertion at the same place are one edit.
            Some(last) if last.to == gone.start => {
                let start = came.start - last.new.len();
                (last.to, last.new) = (gone.end, &new[start..came.end]);
            }
            _ => all.push(Edit { from: gone.start, to: gone.end, new: &new[came] }),
        }
    }
    all
}

/// Both changes in one text. Nothing when both changed the same lines, or put something at the same place.
pub fn three(old: &[u8], a: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    let (old, a, b) = (lines(old)?, lines(a)?, lines(b)?);
    let (ours, theirs) = (edits(&old, &a), edits(&old, &b));
    let (mut ours, mut theirs) = (ours.iter().peekable(), theirs.iter().peekable());
    let (mut out, mut at) = (Vec::new(), 0);
    loop {
        let next = match (ours.peek(), theirs.peek()) {
            (None, None) => break,
            (Some(_), None) => ours.next(),
            (None, Some(_)) => theirs.next(),
            (Some(x), Some(y)) if (x.from, x.to, x.new) == (y.from, y.to, y.new) => {
                theirs.next();
                ours.next()
            }
            (Some(x), Some(y)) => {
                if x.from == y.from || (x.from < y.to && y.from < x.to) {
                    return None;
                }
                if x.from < y.from { ours.next() } else { theirs.next() }
            }
        }?;
        push(&mut out, &old[at..next.from]);
        push(&mut out, next.new);
        at = next.to;
    }
    push(&mut out, &old[at..]);
    Some(out)
}

/// Everything from both: equal lines once, different ones below each other.
pub fn both(a: &[u8], b: &[u8]) -> Option<Vec<u8>> {
    let (a, b) = (lines(a)?, lines(b)?);
    let mut out = Vec::new();
    for op in capture_diff_slices(Algorithm::Myers, &a, &b) {
        push(&mut out, &a[op.old_range()]);
        if !matches!(op, DiffOp::Equal { .. }) {
            push(&mut out, &b[op.new_range()]);
        }
    }
    Some(out)
}

/// The last line of a file may have no line end; what follows must still start on its own line.
fn push(out: &mut Vec<u8>, lines: &[&str]) {
    for line in lines {
        if out.last().is_some_and(|last| *last != b'\n') {
            out.push(b'\n');
        }
        out.extend(line.as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn merged(old: &str, a: &str, b: &str) -> Option<String> {
        three(old.as_bytes(), a.as_bytes(), b.as_bytes()).map(|text| String::from_utf8(text).unwrap())
    }

    #[test]
    fn different_lines_go_together() {
        assert_eq!(merged("1\n2\n3\n4\n", "one\n2\n3\n4\n", "1\n2\n3\nfour\n5\n").unwrap(), "one\n2\n3\nfour\n5\n");
        assert_eq!(merged("1\n2\n3\n", "1\nzwei\n3\n", "1\n2\n").unwrap(), "1\nzwei\n");
        // Neighbours are different lines too.
        assert_eq!(merged("1\n2\n", "one\n2\n", "1\ntwo\n").unwrap(), "one\ntwo\n");
        // The same change on both sides counts once.
        assert_eq!(merged("1\n2\n3\n", "1\nx\n3\n", "1\nx\n3\n4\n").unwrap(), "1\nx\n3\n4\n");
        assert_eq!(merged("a", "a", "b\na").unwrap(), "b\na");
    }

    #[test]
    fn the_same_lines_do_not() {
        assert!(merged("1\n2\n3\n", "1\nx\n3\n", "1\ny\n3\n").is_none());
        assert!(merged("1\n", "1\nmine\n", "1\nyours\n").is_none());
        assert!(merged("", "mine\n", "yours\n").is_none());
        assert!(merged("1\n2\n3\n", "3\n", "1\ntwo\n3\n").is_none());
        assert!(three(b"\0", b"\0a", b"\0").is_none());
    }

    #[test]
    fn both_keeps_every_line() {
        assert_eq!(both(b"same\nmine", b"same\nyours\n").unwrap(), b"same\nmine\nyours\n");
        assert_eq!(both(b"", b"x\n").unwrap(), b"x\n");
    }
}
