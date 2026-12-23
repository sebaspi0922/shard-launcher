//! Maven's version order (`ComparableVersion` of maven-artifact 3.8.5, the one that Forge
//! brings), which decides the ranges of a `mods.toml`. It differs from [`super::Version`] in what
//! follows a `-`: only `alpha`, `beta`, `milestone`, `rc` and `snapshot` come before the release.
//! A number or any other word comes after it, so `1.20.1-1.5.2-neoforge` is newer than `1.20.1`.

use std::cmp::Ordering;

/// The known qualifiers, in order. `""` is the release; an unknown one goes after all of them.
const QUALIFIERS: [&str; 7] = ["alpha", "beta", "milestone", "rc", "snapshot", "", "sp"];
const RELEASE: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq)]
enum Item {
    /// Digits without leading zeros (empty is zero), of any length.
    Number(String),
    /// Its place in [`QUALIFIERS`] and, if it is not there, the text.
    Text(usize, String),
}

impl Item {
    fn number(digits: &str) -> Self {
        Item::Number(digits.trim_start_matches('0').to_owned())
    }

    /// `a1`, `b1` and `m1` are short for alpha, beta and milestone.
    fn text(s: &str, before_digit: bool) -> Self {
        let s = match s {
            "a" if before_digit => "alpha",
            "b" if before_digit => "beta",
            "m" if before_digit => "milestone",
            "ga" | "final" | "release" => "",
            "cr" => "rc",
            _ => s,
        };
        match QUALIFIERS.iter().position(|q| *q == s) {
            Some(i) => Item::Text(i, String::new()),
            None => Item::Text(QUALIFIERS.len(), s.to_owned()),
        }
    }

    /// Against nothing (`1.0` against `1`).
    fn cmp_nothing(&self) -> Ordering {
        match self {
            Item::Number(n) => n.len().cmp(&0),
            Item::Text(i, _) => i.cmp(&RELEASE),
        }
    }

    fn cmp_item(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Item::Number(a), Item::Number(b)) => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
            (Item::Number(_), Item::Text(..)) => Ordering::Greater,
            (Item::Text(..), Item::Number(_)) => Ordering::Less,
            (Item::Text(i, a), Item::Text(j, b)) => i.cmp(j).then_with(|| a.cmp(b)),
        }
    }
}

/// A version as Maven splits it. Each `-`, and each change between digits and letters, opens a
/// sublist inside the current one and nothing is added to the outer one again: a list of levels
/// is enough.
#[derive(Debug, Clone)]
pub(super) struct MavenVersion(Vec<Vec<Item>>);

impl MavenVersion {
    pub(super) fn parse(version: &str) -> Self {
        let version = version.trim().to_lowercase();
        let item = |digits: bool, s: &str| {
            if digits {
                Item::number(s)
            } else {
                Item::text(s, false)
            }
        };
        let mut levels = Vec::new();
        let mut level = Vec::new();
        let mut digits = false;
        let mut start = 0;
        for (i, c) in version.char_indices() {
            if c == '.' || c == '-' {
                level.push(if i == start {
                    Item::number("")
                } else {
                    item(digits, &version[start..i])
                });
                start = i + 1;
                if c == '-' {
                    levels.push(std::mem::take(&mut level));
                }
            } else {
                if digits != c.is_ascii_digit() && i > start {
                    level.push(if digits {
                        Item::number(&version[start..i])
                    } else {
                        Item::text(&version[start..i], true)
                    });
                    levels.push(std::mem::take(&mut level));
                    start = i;
                }
                digits = c.is_ascii_digit();
            }
        }
        if start < version.len() {
            level.push(item(digits, &version[start..]));
        }
        levels.push(level);
        // `1.0` is `1`, also before a sublist: `1.0-2` is `1-2`.
        for level in &mut levels {
            while level.last().is_some_and(|i| i.cmp_nothing().is_eq()) {
                level.pop();
            }
        }
        while levels.last().is_some_and(Vec::is_empty) {
            levels.pop();
        }
        MavenVersion(levels)
    }

    /// The sublists from `level` on, against nothing: the first item that is not equal decides.
    fn rest_cmp_nothing(&self, level: usize) -> Ordering {
        self.0[level..]
            .iter()
            .flatten()
            .map(Item::cmp_nothing)
            .find(|o| o.is_ne())
            .unwrap_or(Ordering::Equal)
    }

    /// Not a total order, neither in Maven (see [`super::maven_cmp`]).
    pub(super) fn compare(&self, other: &Self) -> Ordering {
        for level in 0.. {
            let (a, b) = (self.0.get(level), other.0.get(level));
            let (a, b) = match (a, b) {
                (None, None) => break,
                (Some(_), None) => return self.rest_cmp_nothing(level),
                (None, Some(_)) => return other.rest_cmp_nothing(level).reverse(),
                (Some(a), Some(b)) => (a, b),
            };
            let common = a.len().min(b.len());
            if let Some(o) = a
                .iter()
                .zip(b)
                .map(|(x, y)| x.cmp_item(y))
                .find(|o| o.is_ne())
            {
                return o;
            }
            // One has more items here: they are compared with the sublist of the other, or with
            // nothing if it has none.
            let o = match a.len().cmp(&b.len()) {
                Ordering::Equal => Ordering::Equal,
                Ordering::Greater => self.longer(level, common, other),
                Ordering::Less => other.longer(level, common, self).reverse(),
            };
            if o.is_ne() {
                return o;
            }
        }
        Ordering::Equal
    }

    /// `self`, with more items than `short` in this level, against it.
    fn longer(&self, level: usize, from: usize, short: &Self) -> Ordering {
        if short.0.len() > level + 1 {
            // 1.1 > 1-1 and 1.sp < 1-1.
            return match self.0[level][from] {
                Item::Number(_) => Ordering::Greater,
                Item::Text(..) => Ordering::Less,
            };
        }
        self.0[level][from..]
            .iter()
            .map(Item::cmp_nothing)
            .find(|o| o.is_ne())
            .unwrap_or_else(|| self.rest_cmp_nothing(level + 1))
    }
}

#[cfg(test)]
mod tests;
