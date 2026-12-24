//! Helps to choose a good password: says how strong one is, and makes one.

use anyhow::Result;
use zeroize::Zeroizing;

/// Letters and digits that nobody confuses with another one.
const LETTERS: &[u8] = b"abcdefghijkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const GROUPS: usize = 4;
const GROUP: usize = 5;

/// Makes a password that nobody can guess: four groups of five letters.
pub fn generate() -> Result<Zeroizing<String>> {
    // Numbers from here on would make some letters more likely than others.
    let limit = 256 - 256 % LETTERS.len();
    let mut password = Zeroizing::new(String::with_capacity(GROUPS * (GROUP + 1)));
    let mut count = 0;
    while count < GROUPS * GROUP {
        let numbers = Zeroizing::new(crate::crypto::random::<32>()?);
        for number in numbers.iter().map(|&number| usize::from(number)) {
            if number >= limit || count == GROUPS * GROUP {
                continue;
            }
            if count > 0 && count.is_multiple_of(GROUP) {
                password.push('-');
            }
            password.push(char::from(LETTERS[number % LETTERS.len()]));
            count += 1;
        }
    }
    Ok(password)
}

/// How hard it is to guess a password.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum Strength {
    VeryWeak,
    Weak,
    Fair,
    Good,
    Strong,
}

impl Strength {
    pub fn of(password: &str) -> Self {
        use zxcvbn::Score;
        // The rest hardly matters, and would take long.
        let end = password
            .char_indices()
            .nth(100)
            .map_or(password.len(), |(end, _)| end);
        match zxcvbn::zxcvbn(&password[..end], &["file2video"]).score() {
            Score::Zero => Self::VeryWeak,
            Score::One => Self::Weak,
            Score::Two => Self::Fair,
            Score::Three => Self::Good,
            _ => Self::Strong,
        }
    }

    /// A word for it, and how full a bar is.
    pub fn show(self) -> (&'static str, f32) {
        match self {
            Self::VeryWeak => ("Very weak: guessed at once", 0.1),
            Self::Weak => ("Weak: easy to guess", 0.3),
            Self::Fair => ("Fair: a determined attacker can guess it", 0.55),
            Self::Good => ("Good", 0.8),
            Self::Strong => ("Strong", 1.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn made_passwords_are_strong_and_different() -> Result<()> {
        let (one, two) = (generate()?, generate()?);
        assert_ne!(*one, *two);
        for password in [one, two] {
            assert_eq!(password.len(), 23);
            assert!(crate::crypto::password_bytes(&password).is_ok());
            assert_eq!(Strength::of(&password), Strength::Strong);
        }
        Ok(())
    }

    #[test]
    fn a_password_that_looks_difficult_can_still_be_weak() {
        assert_eq!(Strength::of("password"), Strength::VeryWeak);
        assert!(Strength::of("P@ssw0rd1") < Strength::Good);
        assert!(Strength::of("correct horse battery staple") >= Strength::Good);
        assert!(Strength::of(&"é".repeat(5000)) <= Strength::Strong);
    }
}
