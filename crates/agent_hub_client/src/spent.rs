//! What agents use of the user's limits.

use std::iter::Sum;
use std::ops::{Add, AddAssign};

use serde::{Deserialize, Serialize};

/// The tokens that somebody used, as their CLI counted them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Spent {
    /// Read for the first time and not kept.
    pub input: u64,
    /// Read for the first time and kept for the next turns.
    pub kept: u64,
    /// Read again from what was kept.
    pub again: u64,
    pub output: u64,
}

impl Spent {
    /// All of it as one number, in tokens of plain input. The weights are how the
    /// companies price them: reading again is cheap, and writing is not.
    pub fn tokens(&self) -> u64 {
        self.input + self.kept * 5 / 4 + self.again / 10 + self.output * 5
    }

    pub fn is_nothing(&self) -> bool {
        *self == Self::default()
    }
}

impl Add for Spent {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            input: self.input + other.input,
            kept: self.kept + other.kept,
            again: self.again + other.again,
            output: self.output + other.output,
        }
    }
}

impl AddAssign for Spent {
    fn add_assign(&mut self, other: Self) {
        *self = *self + other;
    }
}

impl Sum for Spent {
    fn sum<I: Iterator<Item = Self>>(all: I) -> Self {
        all.fold(Self::default(), Add::add)
    }
}
