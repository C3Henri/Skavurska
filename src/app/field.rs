#[derive(Default)]
pub(super) struct Field {
    pub(super) text: String,
    pub(super) at: usize,
    pub(super) all: bool,
}

impl Field {
    pub(super) fn insert(&mut self, s: &str, max: usize) {
        if self.all {
            self.text.clear();
            self.at = 0;
            self.all = false;
        }
        for c in s.chars().filter(|c| !c.is_control()) {
            if self.text.chars().count() < max {
                let i = self.byte(self.at);
                self.text.insert(i, c);
                self.at += 1;
            }
        }
    }
    pub(super) fn byte(&self, n: usize) -> usize {
        self.text
            .char_indices()
            .nth(n)
            .map_or(self.text.len(), |(i, _)| i)
    }
    pub(super) fn erase(&mut self, back: bool) {
        if self.all {
            *self = Field::default();
        } else if back && self.at > 0 {
            self.at -= 1;
            self.text.remove(self.byte(self.at));
        } else if !back && self.at < self.text.chars().count() {
            self.text.remove(self.byte(self.at));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Field;

    #[test]
    fn edits_whole_characters() {
        let mut f = Field::default();
        f.insert("olá🎮\n!", 5);
        assert_eq!((f.text.as_str(), f.at), ("olá🎮!", 5));
        f.at = 4;
        f.erase(true);
        assert_eq!((f.text.as_str(), f.at), ("olá!", 3));
        f.all = true;
        f.insert("x", 5);
        assert_eq!(f.text, "x");
    }
}
