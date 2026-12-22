//! Settings: hourly's defaults, then `hourly.yaml`, then the command line.

use std::path::Path;

use regex::{Captures, Regex, RegexBuilder};
use serde::{Deserialize, Deserializer};
use yaml_serde::{Mapping, Value};

use crate::{Error, Result};

/// A copy of the Python version's defaults, which a test keeps the same
const DEFAULTS: &str = include_str!("defaults.yaml");

#[derive(Debug, Clone, Deserialize)]
pub struct Config {
    pub repo: RepoConfig,
    pub report: ReportConfig,
    pub commit: CommitConfig,
    pub timestamp: TimestampConfig,
    pub work_log: WorkLogConfig,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct RepoConfig {
    pub gitdir: String,
    #[serde(deserialize_with = "text")]
    pub start_date: Option<String>,
    #[serde(deserialize_with = "text")]
    pub end_date: Option<String>,
    #[serde(deserialize_with = "strings")]
    pub errant_clocks: Vec<String>,
    pub case_sensitive: bool,
    /// patterns for work that should not be counted
    #[serde(deserialize_with = "strings")]
    pub ignore: Vec<String>,
    pub match_logs: bool,
    /// the current branch if empty
    #[serde(deserialize_with = "strings")]
    pub branch: Vec<String>,
    /// hours are shared evenly when there are several
    #[serde(deserialize_with = "strings")]
    pub name: Vec<String>,
}

impl Default for RepoConfig {
    fn default() -> Self {
        Self {
            gitdir: ".".into(),
            start_date: None,
            end_date: None,
            errant_clocks: Vec::new(),
            case_sensitive: false,
            ignore: Vec::new(),
            match_logs: false,
            branch: Vec::new(),
            name: Vec::new(),
        }
    }
}

impl RepoConfig {
    /// `ignore` as one regular expression
    pub fn ignore_pattern(&self) -> Result<Option<Regex>> {
        if self.ignore.is_empty() {
            return Ok(None);
        }
        RegexBuilder::new(&self.ignore.join("|"))
            .case_insensitive(!self.case_sensitive)
            .build()
            .map(Some)
            .map_err(|error| Error::Config(format!("repo.ignore: {error}")))
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct ReportConfig {
    pub repos: Vec<RepoConfig>,
    #[serde(deserialize_with = "columns")]
    pub grouping: Vec<Column>,
    /// start of the name of a csv file to save sessions to
    #[serde(deserialize_with = "text")]
    pub filename: Option<String>,
}

/// What sessions can be grouped by
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Repo,
    Branch,
    Name,
    Email,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitConfig {
    #[serde(deserialize_with = "text")]
    pub clock: Option<String>,
    #[serde(deserialize_with = "text")]
    pub tminus: Option<String>,
    #[serde(deserialize_with = "text")]
    pub message: Option<String>,
    #[serde(deserialize_with = "columns")]
    pub identity: Vec<Column>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TimestampConfig {
    pub enabled: bool,
    /// where proofs are kept, from the base of the repo
    pub directory: String,
    /// seconds to wait for each calendar
    pub timeout: f64,
    #[serde(deserialize_with = "strings")]
    pub calendars: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct WorkLogConfig {
    pub filename: String,
    pub header_depth: usize,
    pub bullet: String,
}

impl Config {
    /// Reads the settings for the repo at `root`. Overrides are `key=value`,
    /// as typed on the command line.
    pub fn load(root: &Path, overrides: &[String]) -> Result<Self> {
        let mut tree: Value = yaml_serde::from_str(DEFAULTS).expect("the defaults are valid");
        let overrides = overrides
            .iter()
            .map(|text| Override::parse(text, &tree))
            .collect::<Result<Vec<_>>>()?;

        // the command line can also say which file to read
        let file = overrides
            .iter()
            .rev()
            .find(|given| given.path == ["config_override"])
            .map_or(&tree["config_override"], |given| &given.value);
        let path = root.join(file.as_str().unwrap_or("hourly.yaml"));
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                let settings: Value = yaml_serde::from_str(&text)
                    .map_err(|error| Error::Config(format!("{}: {error}", path.display())))?;
                if !settings.is_null() {
                    merge(&mut tree, settings);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => {
                let path = path.display().to_string();
                return Err(Error::Io { path, source });
            }
        }
        for given in overrides {
            merge(&mut tree, given.into_tree());
        }

        // a message is kept as typed, even if it has a ${} in it
        let message = tree["commit"]["message"].clone();
        // only what is used here, as invoice settings may need missing variables
        let mut used = Mapping::new();
        for key in ["repo", "report", "commit", "timestamp", "work_log"] {
            used.insert(key.into(), resolve(&tree[key], &tree, 0)?);
        }
        let mut used = Value::Mapping(used);
        used["commit"]["message"] = message;
        if used["report"]["filename"] == "???" {
            used["report"]["filename"] = Value::Null; // how hydra writes a missing value
        }
        yaml_serde::from_value(used).map_err(|error| Error::Config(format!("settings: {error}")))
    }
}

struct Override {
    path: Vec<String>,
    value: Value,
}

impl Override {
    fn parse(text: &str, defaults: &Value) -> Result<Self> {
        let (key, value) = text.split_once('=').ok_or_else(|| {
            Error::Config(format!(
                "expected a setting such as repo.name=x, not {text}"
            ))
        })?;
        let (key, adding) = match key.trim_start_matches('+') {
            added if added != key => (added, true),
            _ => (key, false),
        };
        let path: Vec<String> = key.split('.').map(String::from).collect();
        if path[0] == "invoice" {
            return Err(Error::Config(
                "invoices are not in the Rust version yet: use the Python one".into(),
            ));
        }
        let known = path
            .iter()
            .try_fold(defaults, |node, key| node.get(key.as_str()))
            .is_some();
        if !known && !adding {
            return Err(Error::Config(format!(
                "there is no setting called {key} (to set it anyway, write +{key}=...)"
            )));
        }
        let value = if key == "commit.message" {
            Value::String(unquote(value).to_string())
        } else {
            parse_value(value)
        };
        Ok(Self { path, value })
    }

    fn into_tree(self) -> Value {
        self.path.into_iter().rev().fold(self.value, |value, key| {
            Value::Mapping(Mapping::from_iter([(key.into(), value)]))
        })
    }
}

/// Reads a value typed on the command line. Anything that isn't clearly
/// something else is text, so that dates and names need no extra quotes.
fn parse_value(text: &str) -> Value {
    if text.starts_with(['[', '{', '"', '\'']) {
        return yaml_serde::from_str(text).unwrap_or_else(|_| text.into());
    }
    match text.to_ascii_lowercase().as_str() {
        "null" => Value::Null,
        "true" => true.into(),
        "false" => false.into(),
        _ => text
            .parse::<i64>()
            .map_or_else(|_| text.into(), Value::from),
    }
}

/// Takes off quotes around a whole message, which the Python version needs for
/// some messages
fn unquote(text: &str) -> &str {
    ['\'', '"']
        .into_iter()
        .find_map(|quote| {
            let inner = text.strip_prefix(quote)?.strip_suffix(quote)?;
            (!inner.contains(quote)).then_some(inner)
        })
        .unwrap_or(text)
}

/// Mappings are combined, and anything else is replaced
fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Mapping(base), Value::Mapping(over)) => {
            for (key, value) in over {
                match base.get_mut(&key) {
                    Some(existing) => merge(existing, value),
                    None => {
                        base.insert(key, value);
                    }
                }
            }
        }
        (base, over) => *base = over,
    }
}

/// Fills in `${repo.name}`, `${oc.env:NAME}` and the older `${env:NAME}`
fn resolve(node: &Value, tree: &Value, depth: usize) -> Result<Value> {
    if depth > 50 {
        return Err(Error::Config(
            "settings refer to each other in a loop".into(),
        ));
    }
    Ok(match node {
        Value::Mapping(mapping) => Value::Mapping(
            mapping
                .iter()
                .map(|(key, value)| Ok((key.clone(), resolve(value, tree, depth + 1)?)))
                .collect::<Result<_>>()?,
        ),
        Value::Sequence(items) => Value::Sequence(
            items
                .iter()
                .map(|item| resolve(item, tree, depth + 1))
                .collect::<Result<_>>()?,
        ),
        Value::String(text) if text.contains("${") => {
            let reference = Regex::new(r"\$\{([^{}]*)\}").expect("the pattern is valid");
            if let Some(whole) = reference.captures(text).filter(|found| found[0] == **text) {
                return look_up(&whole[1], tree, depth);
            }
            let mut failure = None;
            let filled = reference.replace_all(text, |found: &Captures| {
                look_up(&found[1], tree, depth)
                    .map(|value| scalar(&value).unwrap_or_default())
                    .unwrap_or_else(|error| {
                        failure = Some(error);
                        String::new()
                    })
            });
            match failure {
                Some(error) => return Err(error),
                None => filled.into_owned().into(),
            }
        }
        other => other.clone(),
    })
}

fn look_up(reference: &str, tree: &Value, depth: usize) -> Result<Value> {
    let variable = ["oc.env:", "env:"]
        .iter()
        .find_map(|prefix| reference.strip_prefix(prefix));
    if let Some(variable) = variable {
        let (name, default) = match variable.split_once(',') {
            Some((name, default)) => (name, Some(default)),
            None => (variable, None),
        };
        return std::env::var(name.trim())
            .ok()
            .or(default.map(|text| text.trim().to_string()))
            .map(Value::from)
            .ok_or_else(|| Error::Config(format!("${{{reference}}}: {name} is not set")));
    }
    let found = reference
        .split('.')
        .try_fold(tree, |node, key| node.get(key))
        .ok_or_else(|| Error::Config(format!("${{{reference}}} is not in the settings")))?;
    resolve(found, tree, depth + 1)
}

fn scalar(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(value) => Some(value.to_string()),
        _ => None,
    }
}

/// Accepts null, one value or a list
fn one_or_many(value: Value) -> Vec<Value> {
    match value {
        Value::Null => Vec::new(),
        Value::Sequence(items) => items,
        one => vec![one],
    }
}

/// Accepts null or one value, so that a number needs no quotes
fn text<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<Option<String>, D::Error> {
    match Value::deserialize(input)? {
        Value::Null => Ok(None),
        value => scalar(&value)
            .map(Some)
            .ok_or_else(|| serde::de::Error::custom("expected text")),
    }
}

fn strings<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<Vec<String>, D::Error> {
    one_or_many(Value::deserialize(input)?)
        .iter()
        .map(|item| {
            scalar(item).ok_or_else(|| serde::de::Error::custom("expected text or a list of text"))
        })
        .collect()
}

fn columns<'de, D: Deserializer<'de>>(input: D) -> std::result::Result<Vec<Column>, D::Error> {
    one_or_many(Value::deserialize(input)?)
        .into_iter()
        .map(|item| yaml_serde::from_value(item).map_err(serde::de::Error::custom))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(yaml: &str, overrides: &[&str]) -> Result<Config> {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("hourly.yaml"), yaml).unwrap();
        let overrides: Vec<String> = overrides.iter().map(|text| text.to_string()).collect();
        Config::load(folder.path(), &overrides)
    }

    #[test]
    fn defaults_match_the_python_version() {
        let python = Path::new(env!("CARGO_MANIFEST_DIR")).join("../hourly/cli/conf/hourly.yaml");
        assert_eq!(std::fs::read_to_string(python).unwrap(), DEFAULTS);
    }

    #[test]
    fn the_command_line_beats_the_file_which_beats_the_defaults() {
        let yaml = "repo:\n  ignore: pro bono\n  name: work\n";
        let config = load(yaml, &["repo.ignore=null"]).unwrap();
        assert!(config.repo.ignore.is_empty());
        assert_eq!(config.repo.name, ["work"]);
        assert_eq!(config.work_log.filename, "WorkLog.md");
        // report.repos is ${repo} by default
        assert_eq!(config.report.repos[0].name, ["work"]);
    }

    #[test]
    fn repos_and_variables_are_filled_in() {
        let yaml = "repo:\n  name: a\nreport:\n  repos:\n    - ${repo}\n    - name: b-${repo.name}\n      gitdir: ${env:CARGO_PKG_NAME}\ninvoice:\n  key: ${env:NOT_SET_ANYWHERE}\n";
        let repos = load(yaml, &[]).unwrap().report.repos;
        assert_eq!(repos[1].name, ["b-a"]);
        assert_eq!(repos[1].gitdir, "hourly");
        assert!(load("repo:\n  name: ${repo.name}\n", &[]).is_err());
    }

    #[test]
    fn messages_are_kept_as_typed() {
        for message in [
            "fix login, again",
            "it's fixed: closes #12",
            "say \"hi\" to {everyone}",
            "123",
            "null",
            "[a, b]",
            "$HOME ${repo} = 1",
        ] {
            let config = load("", &[&format!("commit.message={message}")]).unwrap();
            assert_eq!(config.commit.message.as_deref(), Some(message));
        }
        let quoted = load("", &["commit.message='a, b'"]).unwrap();
        assert_eq!(quoted.commit.message.as_deref(), Some("a, b"));
    }

    #[test]
    fn values_are_read_as_people_type_them() {
        let config = load(
            "",
            &[
                "repo.start_date=Jan 1, 2020",
                "repo.branch=[master,dev]",
                "report.grouping=email",
                "work_log.header_depth=3",
            ],
        )
        .unwrap();
        assert_eq!(config.repo.start_date.as_deref(), Some("Jan 1, 2020"));
        assert_eq!(config.repo.branch, ["master", "dev"]);
        assert_eq!(config.report.grouping, [Column::Email]);
        assert_eq!(config.work_log.header_depth, 3);
    }

    #[test]
    fn mistyped_settings_are_refused() {
        for text in ["comit.message=x", "repo.nme=x", "invoice=stripe", "hello"] {
            assert!(load("", &[text]).is_err(), "{text}");
        }
        assert!(load("", &["+notes.x=1"]).is_ok());
    }
}
