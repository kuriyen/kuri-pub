//! The recipe, `kuri-pub.build` at the root of a source tree (builder.md,
//! "The recipe"). The build sandbox reads `build` and `test` itself; the
//! builder needs `out`, and checks the whole recipe before it builds, so a
//! tree whose recipe is broken fails with a reason before anything runs.

use serde::Deserialize;

use kuri_pub::names::check_path;

/// Its path, at the root of a source tree.
pub const RECIPE: &str = "kuri-pub.build";

/// The largest recipe read, as the build sandbox bounds it.
pub const MAX_RECIPE: usize = 64 * 1024;

/// A recipe, as checked.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Recipe {
    /// Run at the root of the tree, given to `bash -c`.
    pub build: String,
    /// The acceptance test, run only if `build` succeeded; exit 0 passes.
    pub test: String,
    /// A path inside the tree; every file under it becomes a file of the
    /// version, at its path below `out`.
    pub out: String,
}

impl Recipe {
    /// Reads a recipe from its bytes. Keys it does not know are ignored, as
    /// the sandbox ignores them.
    pub fn parse(bytes: &[u8]) -> Result<Recipe, String> {
        if bytes.len() > MAX_RECIPE {
            return Err(format!("{RECIPE} is over {MAX_RECIPE} bytes"));
        }
        let text = std::str::from_utf8(bytes).map_err(|_| format!("{RECIPE} is not UTF-8"))?;
        let recipe: Recipe = toml::from_str(text).map_err(|e| format!("{RECIPE}: {e}"))?;
        for (key, command) in [("build", &recipe.build), ("test", &recipe.test)] {
            if command.trim().is_empty() || command.contains('\0') {
                return Err(format!("{RECIPE}: {key} must be a command, without NUL"));
            }
        }
        check_path(&recipe.out).map_err(|e| format!("{RECIPE}: out {e}"))?;
        Ok(recipe)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OURS: &str = "build = \"bash front/build.sh\"\ntest = \"cd front && flutter test --no-pub\"\nout = \"front/build/web\"\n";

    #[test]
    fn this_repositorys_recipe_reads() {
        let r = Recipe::parse(OURS.as_bytes()).unwrap();
        assert_eq!(r.out, "front/build/web");
        let mine = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../../kuri-pub.build"));
        if let Ok(mine) = mine {
            Recipe::parse(&mine).unwrap();
        }
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let text = format!("{OURS}note = \"hi\"\n");
        Recipe::parse(text.as_bytes()).unwrap();
    }

    #[test]
    fn a_broken_recipe_says_why() {
        for (text, why) in [
            ("build = \"b\"\ntest = \"t\"\n", "out"),
            ("build = \"\"\ntest = \"t\"\nout = \"o\"\n", "build"),
            ("build = \"b\"\ntest = \" \"\nout = \"o\"\n", "test"),
            ("build = \"b\\u0000\"\ntest = \"t\"\nout = \"o\"\n", "NUL"),
            ("build = \"b\"\ntest = \"t\"\nout = \"../o\"\n", "out"),
            ("build = \"b\"\ntest = \"t\"\nout = \"/o\"\n", "out"),
            ("build = 1\ntest = \"t\"\nout = \"o\"\n", "build"),
            ("build = \"b\"", "test"),
        ] {
            let e = Recipe::parse(text.as_bytes()).unwrap_err();
            assert!(e.contains(why), "{text:?}: {e}");
        }
        assert!(Recipe::parse(&[0xff]).unwrap_err().contains("UTF-8"));
        let big = format!("{OURS}#{}\n", "x".repeat(MAX_RECIPE));
        assert!(Recipe::parse(big.as_bytes()).unwrap_err().contains("over"));
    }
}
