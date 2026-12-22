use std::ops::Range;
use std::sync::Arc;

use crate::text::Line;

/// Rendered lines in shared pieces.
///
/// A container is the pieces of its children behind each other, so a long conversation can be put together and
/// compared with the previous frame without touching the lines that stayed the same.
#[derive(Clone, Debug, Default)]
pub struct Lines {
    chunks: Vec<Arc<[Line]>>,
    len: usize,
}

impl Lines {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn push(&mut self, chunk: Arc<[Line]>) {
        if !chunk.is_empty() {
            self.len += chunk.len();
            self.chunks.push(chunk);
        }
    }

    pub fn extend(&mut self, other: &Self) {
        self.chunks.extend(other.chunks.iter().cloned());
        self.len += other.len;
    }

    pub fn iter(&self) -> impl Iterator<Item = &Line> {
        self.chunks.iter().flat_map(|chunk| chunk.iter())
    }

    /// The lines from `start` on.
    pub fn from(&self, mut start: usize) -> impl Iterator<Item = &Line> {
        let mut first = 0;
        while let Some(chunk) = self.chunks.get(first).filter(|chunk| chunk.len() <= start) {
            start -= chunk.len();
            first += 1;
        }
        self.chunks[first..].iter().flat_map(|chunk| chunk.iter()).skip(start)
    }

    /// The lines in `range`, sharing whole pieces.
    pub fn take(&self, range: Range<usize>) -> Self {
        let mut out = Self::new();
        let mut start = 0;
        for chunk in &self.chunks {
            let end = start + chunk.len();
            let (from, to) = (range.start.max(start), range.end.min(end));
            if (from, to) == (start, end) {
                out.push(chunk.clone());
            } else if from < to {
                out.push(chunk[from - start..to - start].into());
            }
            start = end;
        }
        out
    }

    pub fn into_vec(self) -> Vec<Line> {
        self.iter().cloned().collect()
    }

    /// The first line that differs from `other`, counting a line only one of them has.
    pub fn first_difference(&self, other: &Self) -> Option<usize> {
        let (mut index, mut a, mut b) = (0, 0, 0);
        while let (Some(left), Some(right)) = (self.chunks.get(a), other.chunks.get(b)) {
            if !Arc::ptr_eq(left, right) && left != right {
                // From here on pieces may be cut differently, so compare line by line.
                let differs = self.from(index).zip(other.from(index)).position(|(x, y)| x != y);
                return match differs {
                    Some(offset) => Some(index + offset),
                    None => (self.len != other.len).then(|| self.len.min(other.len)),
                };
            }
            index += left.len();
            a += 1;
            b += 1;
        }
        (self.len != other.len).then_some(index)
    }
}

impl From<Vec<Line>> for Lines {
    fn from(lines: Vec<Line>) -> Self {
        let mut out = Self::new();
        out.push(lines.into());
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(chunks: &[&[&str]]) -> Lines {
        let mut lines = Lines::new();
        for chunk in chunks {
            lines.push(chunk.iter().map(|text| Line::plain(*text)).collect());
        }
        lines
    }

    #[test]
    fn finds_the_first_difference_however_the_pieces_are_cut() {
        let base = lines(&[&["a", "b"], &["c"], &["d", "e"]]);
        assert_eq!(base.first_difference(&base.clone()), None);
        assert_eq!(base.first_difference(&lines(&[&["a"], &["b", "c", "d", "e"]])), None);
        assert_eq!(base.first_difference(&lines(&[&["a", "b"], &["x"], &["d", "e"]])), Some(2));
        assert_eq!(base.first_difference(&lines(&[&["a", "b", "c", "d", "x"]])), Some(4));
        assert_eq!(base.first_difference(&lines(&[&["a", "b"], &["c"]])), Some(3));
        assert_eq!(lines(&[&["a"]]).first_difference(&lines(&[&["a", "b"]])), Some(1));
        assert_eq!(lines(&[]).first_difference(&base), Some(0));
    }

    #[test]
    fn starts_anywhere() {
        let base = lines(&[&["a", "b"], &["c"], &["d", "e"]]);
        let from = |start| base.from(start).map(Line::text).collect::<String>();
        assert_eq!((from(0), from(1), from(3), from(5)), ("abcde".into(), "bcde".into(), "de".into(), String::new()));
    }
}
