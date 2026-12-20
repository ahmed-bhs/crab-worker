//! Reads the PHP application's `.env` files, as Symfony or Laravel do, so the worker needs no copy
//! of its configuration.
//!
//! ```no_run
//! // First thing in a sync `main`, before the Tokio runtime starts threads.
//! crab_worker::env::load("..").expect("the PHP app's .env files");
//! ```
//!
//! Variables already set in the process (systemd, Docker, Kubernetes) win over the files, as in
//! PHP. Symfony's files, by precedence: `.env.local.php` alone if it exists (from `composer
//! dump-env`), else `.env.$APP_ENV.local`, `.env.$APP_ENV`, `.env.local`, `.env`. Laravel's:
//! `.env.$APP_ENV` if `APP_ENV` is set in the process and the file exists, else `.env`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::{Error, Result};

/// Which application the files came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Framework {
    Symfony,
    Laravel,
    /// A folder with a `.env`, without `bin/console` nor `artisan`.
    Other,
}

/// What [`load`] read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Loaded {
    /// `None` when the folder has no `.env` file: nothing was loaded.
    pub framework: Option<Framework>,
    /// The files read, lowest precedence first.
    pub files: Vec<PathBuf>,
}

/// Loads the `.env` files of the PHP application in `app_dir` into the process environment,
/// without replacing variables already set.
///
/// Call it at the very start of `main`, before any thread starts: changing the environment
/// while other threads read it is not safe.
///
/// # Errors
///
/// [`Error::Config`] if a file cannot be read or parsed.
pub fn load(app_dir: impl AsRef<Path>) -> Result<Loaded> {
    let (loaded, variables) = read(app_dir.as_ref(), |name| std::env::var(name).ok())?;
    if !variables.is_empty() {
        // from_read never replaces a variable already set.
        dotenvy::from_read(dotenv_text(&variables).as_bytes())
            .map_err(|error| Error::Config(format!("cannot load the .env variables: {error}")))?;
    }
    Ok(loaded)
}

/// The variables the files define, merged by precedence, for an environment given by `env`.
fn read(dir: &Path, env: impl Fn(&str) -> Option<String>) -> Result<(Loaded, BTreeMap<String, String>)> {
    let framework = if dir.join("bin/console").is_file() {
        Framework::Symfony
    } else if dir.join("artisan").is_file() {
        Framework::Laravel
    } else if dir.join(".env").is_file() {
        Framework::Other
    } else {
        return Ok((
            Loaded {
                framework: None,
                files: Vec::new(),
            },
            BTreeMap::new(),
        ));
    };

    let mut variables = BTreeMap::new();
    let mut files = Vec::new();
    let mut read_file = |path: PathBuf, variables: &mut BTreeMap<String, String>| -> Result<()> {
        if path.is_file() {
            variables.extend(parse(&path)?);
            files.push(path);
        }
        Ok(())
    };

    match framework {
        Framework::Symfony if dir.join(".env.local.php").is_file() => {
            let path = dir.join(".env.local.php");
            variables = parse_php_array(&path)?;
            files.push(path);
        }
        Framework::Symfony => {
            let base = if dir.join(".env").is_file() {
                ".env"
            } else {
                ".env.dist"
            };
            read_file(dir.join(base), &mut variables)?;
            let app_env = env("APP_ENV")
                .or_else(|| variables.get("APP_ENV").cloned())
                .unwrap_or_else(|| "dev".into());
            if "test" != app_env {
                read_file(dir.join(".env.local"), &mut variables)?;
            }
            let app_env = env("APP_ENV")
                .or_else(|| variables.get("APP_ENV").cloned())
                .unwrap_or_else(|| "dev".into());
            if "local" != app_env {
                read_file(dir.join(format!(".env.{app_env}")), &mut variables)?;
                read_file(dir.join(format!(".env.{app_env}.local")), &mut variables)?;
            }
        }
        Framework::Laravel => {
            let specific = env("APP_ENV")
                .map(|app_env| dir.join(format!(".env.{app_env}")))
                .filter(|path| path.is_file());
            read_file(specific.unwrap_or_else(|| dir.join(".env")), &mut variables)?;
        }
        Framework::Other => read_file(dir.join(".env"), &mut variables)?,
    }

    Ok((
        Loaded {
            framework: Some(framework),
            files,
        },
        variables,
    ))
}

fn parse(path: &Path) -> Result<Vec<(String, String)>> {
    let unreadable = |error: dotenvy::Error| Error::Config(format!("cannot read {}: {error}", path.display()));
    dotenvy::from_path_iter(path)
        .map_err(unreadable)?
        .map(|item| item.map_err(unreadable))
        .collect()
}

/// `.env.local.php`, as `composer dump-env` writes it: `return array ('KEY' => 'value', ...);`.
fn parse_php_array(path: &Path) -> Result<BTreeMap<String, String>> {
    let source = std::fs::read_to_string(path)
        .map_err(|error| Error::Config(format!("cannot read {}: {error}", path.display())))?;
    let invalid = || {
        Error::Config(format!(
            "{} is not what `composer dump-env` writes: a PHP array of strings",
            path.display()
        ))
    };
    let start = source
        .find("array (")
        .map(|at| at + 7)
        .or_else(|| source.find('[').map(|at| at + 1));
    let mut rest = &source[start.ok_or_else(invalid)?..];
    let mut variables = BTreeMap::new();

    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || ',' == c);
        if rest.starts_with(')') || rest.starts_with(']') {
            return Ok(variables);
        }
        let (key, after) = php_string(rest).ok_or_else(invalid)?;
        rest = after.trim_start().strip_prefix("=>").ok_or_else(invalid)?.trim_start();
        let (value, after) = if let Some(parsed) = php_string(rest) {
            parsed
        } else {
            // true, false, null or a number.
            let end = rest.find([',', '\n', ')', ']']).ok_or_else(invalid)?;
            let value = match rest[..end].trim() {
                "true" => "1",
                "false" | "null" | "NULL" => "",
                number => number,
            };
            (value.to_owned(), &rest[end..])
        };
        variables.insert(key, value);
        rest = after;
    }
}

/// A single-quoted PHP string, and what follows it.
fn php_string(input: &str) -> Option<(String, &str)> {
    let body = input.strip_prefix('\'')?;
    let mut value = String::new();
    let mut chars = body.char_indices();
    while let Some((at, character)) = chars.next() {
        match character {
            '\\' => match chars.next() {
                Some((_, escaped @ ('\'' | '\\'))) => value.push(escaped),
                Some((_, other)) => {
                    value.push('\\');
                    value.push(other);
                }
                None => return None,
            },
            '\'' => return Some((value, &body[at + 1..])),
            other => value.push(other),
        }
    }
    None
}

/// Variables as dotenv lines that read back unchanged: single quotes are literal.
fn dotenv_text(variables: &BTreeMap<String, String>) -> String {
    let mut text = String::new();
    for (name, value) in variables {
        text.push_str(name);
        text.push('=');
        if value.contains('\'') {
            text.push('"');
            for character in value.chars() {
                if matches!(character, '"' | '\\' | '$') {
                    text.push('\\');
                }
                if '\n' == character {
                    text.push_str("\\n");
                } else {
                    text.push(character);
                }
            }
            text.push('"');
        } else {
            text.push('\'');
            text.push_str(value);
            text.push('\'');
        }
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    struct App(PathBuf);

    impl App {
        fn new(name: &str, marker: &str, files: &[(&str, &str)]) -> Self {
            let dir = std::env::temp_dir().join(format!("crab-worker-env-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            std::fs::write(dir.join(marker), "").unwrap();
            for (file, content) in files {
                std::fs::write(dir.join(file), content).unwrap();
            }
            Self(dir)
        }

        fn read(&self, env: &[(&str, &str)]) -> (Loaded, BTreeMap<String, String>) {
            let env: BTreeMap<String, String> = env.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
            read(&self.0, |name| env.get(name).cloned()).unwrap()
        }
    }

    impl Drop for App {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn symfony_files_override_in_symfony_order() {
        let app = App::new(
            "symfony",
            "bin/console",
            &[
                (
                    ".env",
                    "APP_ENV=prod\nA=env\nB=env\nC=env\nD=env\nCRAB_WORKER_DSN=redis://redis:6379/rust\n",
                ),
                (".env.local", "B=local\nC=local\nD=local\n"),
                (".env.prod", "C=prod\nD=prod\n"),
                (".env.prod.local", "D=prod-local\n"),
            ],
        );

        let (loaded, variables) = app.read(&[]);

        assert_eq!(loaded.framework, Some(Framework::Symfony));
        assert_eq!(loaded.files.len(), 4);
        assert_eq!(variables["A"], "env");
        assert_eq!(variables["B"], "local");
        assert_eq!(variables["C"], "prod");
        assert_eq!(variables["D"], "prod-local");
        assert_eq!(variables["CRAB_WORKER_DSN"], "redis://redis:6379/rust");
    }

    #[test]
    fn symfony_skips_env_local_in_test() {
        let app = App::new(
            "symfony-test",
            "bin/console",
            &[
                (".env", "A=env\n"),
                (".env.local", "A=local\n"),
                (".env.test", "B=test\n"),
            ],
        );

        let (_, variables) = app.read(&[("APP_ENV", "test")]);

        assert_eq!(variables["A"], "env");
        assert_eq!(variables["B"], "test");
    }

    #[test]
    fn symfony_dump_env_replaces_every_file() {
        let app = App::new(
            "dump-env",
            "bin/console",
            &[
                (".env", "A=env\n"),
                (
                    ".env.local.php",
                    "<?php\n\n// This file was generated by running \"composer dump-env prod\"\n\nreturn array (\n  'APP_ENV' => 'prod',\n  'CRAB_WORKER_DSN' => 'redis://:p\\'a\\\\ss@redis/rust',\n  'APP_DEBUG' => false,\n);\n",
                ),
            ],
        );

        let (loaded, variables) = app.read(&[]);

        assert_eq!(loaded.files.len(), 1);
        assert!(!variables.contains_key("A"));
        assert_eq!(variables["CRAB_WORKER_DSN"], r"redis://:p'a\ss@redis/rust");
        assert_eq!(variables["APP_DEBUG"], "");
    }

    #[test]
    fn laravel_reads_its_env_file() {
        let app = App::new(
            "laravel",
            "artisan",
            &[
                (".env", "QUEUE_CONNECTION=redis\n"),
                (".env.staging", "QUEUE_CONNECTION=database\n"),
            ],
        );

        assert_eq!(app.read(&[]).1["QUEUE_CONNECTION"], "redis");
        assert_eq!(app.read(&[("APP_ENV", "staging")]).1["QUEUE_CONNECTION"], "database");
        assert_eq!(app.read(&[]).0.framework, Some(Framework::Laravel));
    }

    #[test]
    fn a_folder_without_env_loads_nothing() {
        let dir = std::env::temp_dir().join(format!("crab-worker-env-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();

        let (loaded, variables) = read(&dir, |_| None).unwrap();

        assert_eq!(loaded.framework, None);
        assert!(variables.is_empty());
    }

    #[test]
    fn values_survive_the_round_trip() {
        let variables: BTreeMap<String, String> = [
            ("A", "plain"),
            ("B", "it's $HOME \"quoted\" \\ back"),
            ("C", "${NOT_EXPANDED}"),
        ]
        .iter()
        .map(|(k, v)| ((*k).into(), (*v).into()))
        .collect();

        let read_back: BTreeMap<String, String> = dotenvy::from_read_iter(dotenv_text(&variables).as_bytes())
            .collect::<std::result::Result<_, _>>()
            .unwrap();

        assert_eq!(read_back, variables);
    }
}
