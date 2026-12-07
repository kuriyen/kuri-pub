//! A candidate's version (builder.md, "Candidates"): `<base>+p<n>`, with
//! the first `n` from 1 not yet taken for that base.

use std::collections::BTreeSet;

use kuri_pub::names::{MAX_VERSION, Version};
use kuri_pub::{Code, Fault};

/// The version of the next candidate on `base`, given the versions the
/// name already has. `not_patchable` if it would pass [`MAX_VERSION`]
/// bytes; versions stack as written, so a long chain of patches ends there.
pub fn next_version(base: &Version, taken: &BTreeSet<String>) -> Result<Version, Fault> {
    let mut n: u64 = 1;
    loop {
        let candidate = format!("{base}+p{n}");
        if candidate.len() > MAX_VERSION {
            return Err(Fault::new(
                Code::NotPatchable,
                format!("the next candidate's version, {candidate}, is over {MAX_VERSION} bytes"),
            ));
        }
        if !taken.contains(&candidate) {
            return Version::new(candidate);
        }
        n += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::new(s).unwrap()
    }

    fn set(items: &[&str]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn the_first_free_number() {
        assert_eq!(next_version(&v("1.0"), &set(&[])).unwrap(), v("1.0+p1"));
        let taken = set(&["1.0", "1.0+p1", "1.0+p2", "1.0+p4", "1.0+p3+p1"]);
        assert_eq!(next_version(&v("1.0"), &taken).unwrap(), v("1.0+p3"));
        // Stacked as written.
        assert_eq!(next_version(&v("1.0+p2"), &taken).unwrap(), v("1.0+p2+p1"));
    }

    #[test]
    fn too_long_is_not_patchable() {
        let at = "1".repeat(MAX_VERSION - 3);
        assert_eq!(
            next_version(&v(&at), &set(&[])).unwrap().as_str().len(),
            MAX_VERSION
        );
        // p1 to p9 taken: p10 is a byte longer, and over.
        let taken: BTreeSet<String> = (1..=9).map(|n| format!("{at}+p{n}")).collect();
        let e = next_version(&v(&at), &taken).unwrap_err();
        assert_eq!(e.code, Code::NotPatchable);
        let over = "1".repeat(MAX_VERSION - 2);
        assert_eq!(
            next_version(&v(&over), &set(&[])).unwrap_err().code,
            Code::NotPatchable
        );
    }
}
