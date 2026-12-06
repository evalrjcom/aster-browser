//! In-memory bounded back/forward history. Never performs network requests.
pub struct History<T> {
    entries: Vec<T>,
    cursor: Option<usize>,
    limit: usize,
}
impl<T> History<T> {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            cursor: None,
            limit: limit.max(1),
        }
    }
    pub fn push(&mut self, value: T) {
        self.entries.truncate(self.cursor.map_or(0, |i| i + 1));
        self.entries.push(value);
        if self.entries.len() > self.limit {
            self.entries.remove(0);
        }
        self.cursor = Some(self.entries.len() - 1);
    }
    pub fn can_back(&self) -> bool {
        self.cursor.is_some_and(|i| i > 0)
    }
    pub fn can_forward(&self) -> bool {
        self.cursor.is_some_and(|i| i + 1 < self.entries.len())
    }
    pub fn back(&mut self) -> Option<&T> {
        if !self.can_back() {
            return None;
        }
        let i = self.cursor? - 1;
        self.cursor = Some(i);
        self.entries.get(i)
    }
    pub fn forward(&mut self) -> Option<&T> {
        if !self.can_forward() {
            return None;
        }
        let i = self.cursor? + 1;
        self.cursor = Some(i);
        self.entries.get(i)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn truncates_forward_and_bounds_history() {
        let mut h = History::new(3);
        for n in 1..=4 {
            h.push(n);
        }
        assert_eq!(h.back(), Some(&3));
        assert_eq!(h.back(), Some(&2));
        assert_eq!(h.back(), None);
        assert_eq!(h.forward(), Some(&3));
        h.push(9);
        assert!(!h.can_forward());
        assert_eq!(h.back(), Some(&3));
    }
}
