use crate::input::{Chord, Key};

/// Which keys do what in a widget.
#[derive(Clone, Debug)]
pub struct Bindings<A> {
    keys: Vec<(Chord, A)>,
}

impl<A: Copy + PartialEq> Bindings<A> {
    pub(crate) fn from_table(table: &[(A, &[&str])]) -> Self {
        let read = |key: &&str| key.parse().unwrap_or_else(|error| panic!("{error}"));
        let keys = table.iter().flat_map(|(action, keys)| keys.iter().map(move |key| (read(key), *action)));
        Self { keys: keys.collect() }
    }

    pub fn get(&self, key: &Key) -> Option<A> {
        self.keys.iter().find(|(chord, _)| key.is(*chord)).map(|(_, action)| *action)
    }

    /// Gives a key an action, instead of the one it had.
    pub fn bind(&mut self, key: Chord, action: A) {
        self.unbind(key);
        self.keys.push((key, action));
    }

    pub fn unbind(&mut self, key: Chord) {
        self.keys.retain(|(chord, _)| *chord != key);
    }

    /// The keys for an action, for help texts.
    pub fn keys(&self, action: A) -> impl Iterator<Item = Chord> {
        self.keys.iter().filter(move |(_, known)| *known == action).map(|(chord, _)| *chord)
    }
}
