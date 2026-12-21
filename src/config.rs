//! Settings and where they come from. Highest first: command-line flags, then the
//! `COMMITSMITH_PROVIDER` and `COMMITSMITH_MODEL` environment variables, then
//! `.commitsmith.toml` in the repository root, then the user config file, then defaults.

use std::fmt;
use std::path::{Path, PathBuf};

use clap::ValueEnum;
use serde::Deserialize;

use crate::cli::{GenerateArgs, ProviderChoice, Scope, Style};
use crate::error::Error;
use crate::git::changes::{DEFAULT_MAX_DIFF_BYTES, DEFAULT_MAX_FILE_BYTES};
use crate::provider::DEFAULT_TIMEOUT;
use crate::ui::paint::Paint;

/// Name of the per-repository config file, in the repository root.
pub const REPO_FILE: &str = ".commitsmith.toml";
/// Overrides the user config file's path. Empty means "no user config file".
pub const CONFIG_ENV: &str = "COMMITSMITH_CONFIG";
pub const PROVIDER_ENV: &str = "COMMITSMITH_PROVIDER";
pub const MODEL_ENV: &str = "COMMITSMITH_MODEL";

/// One config file, as written. Every key is optional.
#[derive(Debug, Default, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FileConfig {
    pub provider: Option<ProviderChoice>,
    pub model: Option<String>,
    pub style: Option<Style>,
    pub scope: Option<Scope>,
    pub language: Option<String>,
    pub timeout_secs: Option<u64>,
    pub max_diff_bytes: Option<usize>,
    pub max_file_bytes: Option<usize>,
    pub exclude: Option<Vec<String>>,
    pub instructions: Option<String>,
    pub secret_check: Option<bool>,
}

/// Where a setting's value came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Default,
    UserFile(PathBuf),
    RepoFile(PathBuf),
    /// Both config files (for `exclude`, whose lists add up).
    BothFiles,
    Env(&'static str),
    Flag,
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Default => f.write_str("default"),
            Source::UserFile(p) | Source::RepoFile(p) => write!(f, "{}", p.display()),
            Source::BothFiles => f.write_str("user and repository config"),
            Source::Env(v) => write!(f, "${v}"),
            Source::Flag => f.write_str("command line"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting<T> {
    pub value: T,
    pub source: Source,
}

/// The settings in effect.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub provider: Setting<ProviderChoice>,
    pub model: Setting<Option<String>>,
    pub style: Setting<Style>,
    pub scope: Setting<Scope>,
    pub language: Setting<String>,
    pub timeout_secs: Setting<u64>,
    pub max_diff_bytes: Setting<usize>,
    pub max_file_bytes: Setting<usize>,
    /// Patterns from the user file and the repository file, in that order.
    pub exclude: Setting<Vec<String>>,
    pub instructions: Setting<Option<String>>,
    pub secret_check: Setting<bool>,
}

/// A config file that was looked for, and whether it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub label: &'static str,
    pub path: PathBuf,
    pub found: bool,
}

/// The default user config file: `~/.config/commitsmith/config.toml` on Linux, and the
/// platform's config folder on macOS and Windows.
pub fn default_user_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "commitsmith")
        .map(|d| d.config_dir().join("config.toml"))
}

/// The user config path: `$COMMITSMITH_CONFIG` if set (empty means none), else the default.
pub fn user_path() -> Option<PathBuf> {
    match std::env::var_os(CONFIG_ENV) {
        Some(p) if p.is_empty() => None,
        Some(p) => Some(PathBuf::from(p)),
        None => default_user_path(),
    }
}

/// Read a config file. A missing file is `Ok(None)`; a broken one is a usage error.
pub fn read_file(path: &Path) -> Result<Option<FileConfig>, Error> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => {
            return Err(Error::Usage(format!(
                "can't read config file {}: {e}",
                path.display()
            )));
        }
    };
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| Error::Usage(format!("bad config file {}:\n{e}", path.display())))
}

/// Everything that goes into the merged settings.
#[derive(Debug, Default)]
pub struct Layers {
    pub user: Option<(PathBuf, FileConfig)>,
    pub repo: Option<(PathBuf, FileConfig)>,
    pub env_provider: Option<String>,
    pub env_model: Option<String>,
}

impl Layers {
    /// Read the user and repository files and the environment. `repo_root` is `None`
    /// outside a repository.
    pub fn load(repo_root: Option<&Path>) -> Result<(Layers, Vec<Location>), Error> {
        let mut locations = Vec::new();
        let mut layers = Layers::default();
        if let Some(path) = user_path() {
            let file = read_file(&path)?;
            locations.push(Location {
                label: "user",
                path: path.clone(),
                found: file.is_some(),
            });
            layers.user = file.map(|f| (path, f));
        }
        if let Some(root) = repo_root {
            let path = root.join(REPO_FILE);
            let file = read_file(&path)?;
            locations.push(Location {
                label: "repository",
                path: path.clone(),
                found: file.is_some(),
            });
            layers.repo = file.map(|f| (path, f));
        }
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        layers.env_provider = env(PROVIDER_ENV);
        layers.env_model = env(MODEL_ENV);
        Ok((layers, locations))
    }
}

impl Config {
    /// Merge the layers under the command-line flags.
    pub fn resolve(layers: &Layers, args: &GenerateArgs) -> Result<Config, Error> {
        let files: Vec<(Source, &FileConfig)> = [
            layers
                .repo
                .as_ref()
                .map(|(p, f)| (Source::RepoFile(p.clone()), f)),
            layers
                .user
                .as_ref()
                .map(|(p, f)| (Source::UserFile(p.clone()), f)),
        ]
        .into_iter()
        .flatten()
        .collect();

        // The first file (repository before user) that sets a key wins.
        fn from_files<T: Clone>(
            files: &[(Source, &FileConfig)],
            get: impl Fn(&FileConfig) -> Option<T>,
        ) -> Option<Setting<T>> {
            files.iter().find_map(|(src, f)| {
                get(f).map(|value| Setting {
                    value,
                    source: src.clone(),
                })
            })
        }
        fn flag<T>(value: T) -> Setting<T> {
            Setting {
                value,
                source: Source::Flag,
            }
        }
        fn default<T>(value: T) -> Setting<T> {
            Setting {
                value,
                source: Source::Default,
            }
        }

        let env_provider = match &layers.env_provider {
            Some(v) => Some(Setting {
                value: ProviderChoice::from_str(v.trim(), true).map_err(|_| {
                    Error::Usage(format!(
                        "${PROVIDER_ENV} is {v:?}; use claude, codex or auto"
                    ))
                })?,
                source: Source::Env(PROVIDER_ENV),
            }),
            None => None,
        };
        let provider = args
            .provider
            .map(flag)
            .or(env_provider)
            .or_else(|| from_files(&files, |f| f.provider))
            .unwrap_or_else(|| default(ProviderChoice::Auto));

        let model = match (&args.model, &layers.env_model) {
            (Some(m), _) => flag(Some(m.clone())),
            (None, Some(m)) => Setting {
                value: Some(m.clone()),
                source: Source::Env(MODEL_ENV),
            },
            (None, None) => from_files(&files, |f| {
                f.model.clone().filter(|m| !m.trim().is_empty()).map(Some)
            })
            .unwrap_or_else(|| default(None)),
        };

        let style = args
            .style
            .map(flag)
            .or_else(|| from_files(&files, |f| f.style))
            .unwrap_or_else(|| default(Style::Conventional));
        let scope = args
            .scope
            .map(flag)
            .or_else(|| from_files(&files, |f| f.scope))
            .unwrap_or_else(|| default(Scope::Auto));
        let language = from_files(&files, |f| {
            f.language.clone().filter(|l| !l.trim().is_empty())
        })
        .unwrap_or_else(|| default("en".to_string()));
        let timeout_secs = from_files(&files, |f| f.timeout_secs)
            .unwrap_or_else(|| default(DEFAULT_TIMEOUT.as_secs()));
        let max_diff_bytes = from_files(&files, |f| f.max_diff_bytes)
            .unwrap_or_else(|| default(DEFAULT_MAX_DIFF_BYTES));
        let max_file_bytes = from_files(&files, |f| f.max_file_bytes)
            .unwrap_or_else(|| default(DEFAULT_MAX_FILE_BYTES));
        let instructions = from_files(&files, |f| {
            f.instructions
                .clone()
                .filter(|i| !i.trim().is_empty())
                .map(Some)
        })
        .unwrap_or_else(|| default(None));
        let secret_check = if args.no_secret_check {
            flag(false)
        } else {
            from_files(&files, |f| f.secret_check).unwrap_or_else(|| default(true))
        };

        // Exclude patterns add up: the user's, then the repository's.
        let mut exclude = default(Vec::new());
        for (src, f) in files.iter().rev() {
            if let Some(patterns) = &f.exclude
                && !patterns.is_empty()
            {
                exclude.value.extend(patterns.iter().cloned());
                exclude.source = match exclude.source {
                    Source::Default => src.clone(),
                    _ => Source::BothFiles,
                };
            }
        }

        for (name, s) in [
            ("timeout_secs", timeout_secs.value as usize),
            ("max_diff_bytes", max_diff_bytes.value),
            ("max_file_bytes", max_file_bytes.value),
        ] {
            if s == 0 {
                return Err(Error::Usage(format!("{name} must be greater than 0")));
            }
        }

        Ok(Config {
            provider,
            model,
            style,
            scope,
            language,
            timeout_secs,
            max_diff_bytes,
            max_file_bytes,
            exclude,
            instructions,
            secret_check,
        })
    }

    /// `smith config`: each setting, its value as TOML, and where it came from.
    pub fn render(&self, locations: &[Location], paint: Paint) -> String {
        fn q(s: &str) -> String {
            toml::Value::String(s.to_string()).to_string()
        }
        fn enum_name<T: ValueEnum>(v: &T) -> String {
            q(v.to_possible_value().expect("no hidden values").get_name())
        }
        let opt = |o: &Option<String>| o.as_deref().map(q).unwrap_or_else(|| q(""));
        let list = |v: &[String]| {
            let items: Vec<String> = v.iter().map(|s| q(s)).collect();
            format!("[{}]", items.join(", "))
        };
        let rows: Vec<(&str, String, &Source)> = vec![
            (
                "provider",
                enum_name(&self.provider.value),
                &self.provider.source,
            ),
            ("model", opt(&self.model.value), &self.model.source),
            ("style", enum_name(&self.style.value), &self.style.source),
            ("scope", enum_name(&self.scope.value), &self.scope.source),
            ("language", q(&self.language.value), &self.language.source),
            (
                "timeout_secs",
                self.timeout_secs.value.to_string(),
                &self.timeout_secs.source,
            ),
            (
                "max_diff_bytes",
                self.max_diff_bytes.value.to_string(),
                &self.max_diff_bytes.source,
            ),
            (
                "max_file_bytes",
                self.max_file_bytes.value.to_string(),
                &self.max_file_bytes.source,
            ),
            ("exclude", list(&self.exclude.value), &self.exclude.source),
            (
                "instructions",
                opt(&self.instructions.value),
                &self.instructions.source,
            ),
            (
                "secret_check",
                self.secret_check.value.to_string(),
                &self.secret_check.source,
            ),
        ];
        let width = rows.iter().map(|r| r.1.len()).max().unwrap_or(0).min(40);
        let mut out = String::new();
        for (key, value, source) in rows {
            out.push_str(&format!(
                "{}= {value:<width$}  {}\n",
                paint.cyan(format_args!("{key:<15}")),
                paint.dim(format_args!("# {source}"))
            ));
        }
        out.push('\n');
        for l in locations {
            out.push_str(&format!(
                "{} config: {} ({})\n",
                l.label,
                l.path.display(),
                if l.found {
                    paint.green("found")
                } else {
                    paint.dim("not found")
                }
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Cli;
    use clap::Parser;

    fn args(argv: &[&str]) -> GenerateArgs {
        let mut v = vec!["smith"];
        v.extend(argv);
        Cli::parse_from(v).generate
    }

    fn file(toml: &str) -> FileConfig {
        toml::from_str(toml).unwrap()
    }

    #[test]
    fn defaults() {
        let c = Config::resolve(&Layers::default(), &args(&[])).unwrap();
        assert_eq!(c.provider.value, ProviderChoice::Auto);
        assert_eq!(c.style.value, Style::Conventional);
        assert_eq!(c.timeout_secs.value, 120);
        assert_eq!(c.max_diff_bytes.value, 61440);
        assert_eq!(c.max_file_bytes.value, 8192);
        assert!(c.secret_check.value);
        assert_eq!(c.provider.source, Source::Default);
    }

    #[test]
    fn precedence_flag_env_repo_user() {
        let layers = Layers {
            user: Some((
                "u.toml".into(),
                file(
                    "provider = \"claude\"\nstyle = \"plain\"\nmodel = \"u\"\ntimeout_secs = 30\nexclude = [\"a\"]",
                ),
            )),
            repo: Some((
                "r.toml".into(),
                file("style = \"conventional\"\nexclude = [\"b\"]\ninstructions = \"Use English\""),
            )),
            env_provider: Some("Codex".into()),
            env_model: None,
        };
        let c = Config::resolve(&layers, &args(&[])).unwrap();
        assert_eq!(c.provider.value, ProviderChoice::Codex);
        assert_eq!(c.provider.source, Source::Env(PROVIDER_ENV));
        assert_eq!(c.style.value, Style::Conventional);
        assert_eq!(c.style.source, Source::RepoFile("r.toml".into()));
        assert_eq!(c.model.value.as_deref(), Some("u"));
        assert_eq!(c.timeout_secs.value, 30);
        assert_eq!(c.exclude.value, ["a", "b"]);
        assert_eq!(c.instructions.value.as_deref(), Some("Use English"));

        let c = Config::resolve(
            &layers,
            &args(&["-p", "claude", "-m", "x", "--style", "plain"]),
        )
        .unwrap();
        assert_eq!(c.provider.value, ProviderChoice::Claude);
        assert_eq!(c.provider.source, Source::Flag);
        assert_eq!(c.model.value.as_deref(), Some("x"));
        assert_eq!(c.style.value, Style::Plain);
    }

    #[test]
    fn bad_values_are_usage_errors() {
        let layers = Layers {
            env_provider: Some("gpt".into()),
            ..Layers::default()
        };
        assert!(matches!(
            Config::resolve(&layers, &args(&[])),
            Err(Error::Usage(m)) if m.contains("COMMITSMITH_PROVIDER")
        ));
        let layers = Layers {
            user: Some(("u".into(), file("max_diff_bytes = 0"))),
            ..Layers::default()
        };
        assert!(matches!(
            Config::resolve(&layers, &args(&[])),
            Err(Error::Usage(_))
        ));
        assert!(toml::from_str::<FileConfig>("colour = \"red\"").is_err());
        assert!(toml::from_str::<FileConfig>("provider = \"gpt\"").is_err());
    }

    #[test]
    fn no_secret_check_flag() {
        let layers = Layers {
            user: Some(("u".into(), file("secret_check = true"))),
            ..Layers::default()
        };
        let c = Config::resolve(&layers, &args(&["--no-secret-check"])).unwrap();
        assert!(!c.secret_check.value);
    }

    #[test]
    fn design_doc_example_parses() {
        let f = file(
            r#"provider = "auto"          # claude | codex | auto
model = ""                 # passed through when set
style = "conventional"     # conventional | plain
scope = "auto"             # staged | all | auto
language = "en"
timeout_secs = 120
max_diff_bytes = 61440
max_file_bytes = 8192
exclude = ["*.lock", "*.min.js", "dist/**"]
instructions = ""          # extra house rules added to the prompt"#,
        );
        let layers = Layers {
            user: Some(("u".into(), f)),
            ..Layers::default()
        };
        let c = Config::resolve(&layers, &args(&[])).unwrap();
        assert_eq!(c.model.value, None);
        assert_eq!(c.instructions.value, None);
        let shown = c.render(&[], Paint::PLAIN);
        assert!(shown.contains("provider       = \"auto\""), "{shown}");
        assert!(shown.contains("exclude        = [\"*.lock\", \"*.min.js\", \"dist/**\"]"));
    }
}
