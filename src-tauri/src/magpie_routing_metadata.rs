use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::{
    collections::{hash_map::DefaultHasher, BTreeMap, BTreeSet, HashMap},
    fs::File,
    hash::{Hash, Hasher},
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex},
    time::SystemTime,
};

const CONFIG_LIMIT: u64 = 4 * 1024 * 1024;
const INDEX_LIMIT: u64 = 16 * 1024 * 1024;
const DEFAULT_PORT: u16 = 3425;
pub(super) type Titles = HashMap<String, String>;

#[derive(Clone, Debug, Serialize)]
pub(crate) struct Configuration {
    pub(super) groups: Vec<ConfiguredGroup>,
    pub(super) visible: BTreeMap<String, Vec<String>>,
    pub(super) bindings: Vec<ConfiguredBinding>,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConfiguredGroup {
    id: String,
    name: String,
    members: Vec<String>,
    dynamic: bool,
}

#[derive(Clone, Debug, Serialize)]
pub(crate) struct ConfiguredBinding {
    harness: String,
    groups: Vec<String>,
    source: usize,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    port: Option<u16>,
    #[serde(default)]
    picked_models: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
struct Providers {
    #[serde(default)]
    groups: Vec<StoredGroup>,
}

#[derive(Deserialize)]
struct StoredGroup {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    members: Vec<String>,
    #[serde(default, rename = "match")]
    patterns: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    hidden: bool,
}

#[derive(Default, Deserialize)]
struct CodexConfig {
    model: Option<String>,
    model_provider: Option<String>,
    #[serde(default)]
    model_providers: BTreeMap<String, CodexProvider>,
}

#[derive(Deserialize)]
struct CodexProvider {
    base_url: Option<String>,
}

#[derive(Deserialize)]
struct TitleRow {
    id: String,
    thread_name: String,
}

#[derive(Default)]
struct Index {
    stamp: Option<(u64, SystemTime)>,
    offset: u64,
    tail: Vec<u8>,
    titles: Titles,
}

#[derive(Default)]
struct Cached {
    indices: BTreeMap<PathBuf, Index>,
    titles: Titles,
    rev: u64,
}

static CACHE: LazyLock<Mutex<Cached>> = LazyLock::new(|| Mutex::new(Cached::default()));

pub(super) struct Metadata {
    pub(super) revision: String,
    pub(super) titles: Titles,
    pub(super) configuration: Option<Configuration>,
}

fn read_bounded(path: &Path) -> Option<Vec<u8>> {
    let mut body = Vec::new();
    File::open(path)
        .ok()?
        .take(CONFIG_LIMIT + 1)
        .read_to_end(&mut body)
        .ok()?;
    (body.len() as u64 <= CONFIG_LIMIT).then_some(body)
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&read_bounded(path)?).ok()
}

fn magpie_roots(
    executable: Option<&Path>,
    home: Option<&Path>,
    xdg: Option<&Path>,
) -> Vec<PathBuf> {
    let installed: BTreeSet<_> = home
        .map(|home| home.join(".config"))
        .into_iter()
        .chain(xdg.filter(|path| path.is_absolute()).map(Path::to_path_buf))
        .map(|path| path.join("magpie"))
        .collect();
    let executable = executable.filter(|path| path.is_absolute());
    let beside = executable.and_then(|path| {
        path.ancestors()
            .find(|ancestor| ancestor.extension().is_some_and(|ext| ext == "app"))
            .unwrap_or(path)
            .parent()
    });
    if let Some(beside) = beside {
        let data = beside.join("data");
        if beside.join(".portable").is_file() {
            return vec![data];
        }
        let shared = home.is_some_and(|home| {
            beside == home
                || ["Downloads", "Desktop", "Documents", "Applications"]
                    .iter()
                    .any(|folder| beside == home.join(folder))
        }) || beside == Path::new("/Applications");
        if data.is_dir() {
            if shared {
                let portable_config =
                    data.join("settings.json").is_file() || data.join("providers.json").is_file();
                let installed_config = installed.iter().any(|dir| {
                    dir.join("settings.json").is_file() || dir.join("providers.json").is_file()
                });
                if portable_config && !installed_config {
                    return vec![data];
                }
            } else if data.join("settings.json").is_file() || data.join("providers.json").is_file()
            {
                return vec![data];
            }
        }
    }
    installed.into_iter().collect()
}

fn known_root(roots: Vec<PathBuf>, port: u16) -> Option<(PathBuf, Settings)> {
    let mut matches = roots.into_iter().filter_map(|root| {
        let settings: Settings = read_json(&root.join("settings.json")).or_else(|| {
            (!root.join("settings.json").exists() && root.join("providers.json").is_file())
                .then(Settings::default)
        })?;
        let saved_port = settings
            .port
            .filter(|port| *port >= 1024)
            .unwrap_or(DEFAULT_PORT);
        (saved_port == port).then_some((root, settings))
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn static_configuration(
    root: &Path,
    settings: Settings,
    homes: &[PathBuf],
    port: u16,
) -> Option<Configuration> {
    let providers = if root.join("providers.json").exists() {
        read_json(&root.join("providers.json"))?
    } else {
        Providers { groups: Vec::new() }
    };
    let groups: Vec<_> = providers
        .groups
        .into_iter()
        .filter(|group| !group.hidden && !group.id.is_empty())
        .map(|group| ConfiguredGroup {
            id: format!("group/{}", group.id),
            name: super::display(if group.name.is_empty() {
                &group.id
            } else {
                &group.name
            }),
            members: group
                .members
                .into_iter()
                .map(|member| {
                    super::display(
                        member
                            .split_once('#')
                            .map_or(member.as_str(), |(model, _)| model),
                    )
                })
                .filter(|member| !member.is_empty())
                .collect(),
            dynamic: !group.patterns.is_empty(),
        })
        .collect();
    let visible: BTreeMap<_, _> = settings
        .picked_models
        .into_iter()
        .filter_map(|(agent, models)| {
            let groups: Vec<_> = models
                .into_iter()
                .filter(|model| model.starts_with("group/"))
                .collect();
            (!groups.is_empty()).then_some((super::display(&agent), groups))
        })
        .collect();
    let mut bindings = Vec::new();
    for home in homes {
        let Some(config) = read_bounded(&home.join("config.toml")).and_then(|body| {
            std::str::from_utf8(&body)
                .ok()
                .and_then(|text| toml::from_str::<CodexConfig>(text).ok())
        }) else {
            continue;
        };
        let Some(model) = config.model.filter(|model| model.starts_with("group/")) else {
            continue;
        };
        let is_gateway = config
            .model_provider
            .as_deref()
            .and_then(|id| config.model_providers.get(id))
            .and_then(|provider| provider.base_url.as_deref())
            .and_then(|url| reqwest::Url::parse(url).ok())
            .is_some_and(|url| {
                url.scheme() == "http"
                    && matches!(url.host_str(), Some("127.0.0.1" | "localhost"))
                    && url.port_or_known_default() == Some(port)
                    && url.path().trim_end_matches('/') == "/v1"
            });
        if is_gateway {
            bindings.push(ConfiguredBinding {
                harness: "codex".into(),
                groups: vec![model],
                source: bindings.len() + 1,
            });
        }
    }
    Some(Configuration {
        groups,
        visible,
        bindings,
    })
}

fn load_index(path: &Path, index: &mut Index) {
    let file = File::open(path).and_then(|file| {
        let meta = file.metadata()?;
        Ok((file, (meta.len(), meta.modified()?)))
    });
    let Ok((mut file, stamp)) = file else {
        *index = Index::default();
        return;
    };
    if index.stamp == Some(stamp) {
        return;
    }
    let bounded = stamp.0.saturating_sub(INDEX_LIMIT);
    let incremental = bounded == 0
        && index.stamp.is_some_and(|previous| stamp.0 > previous.0)
        && !index.tail.is_empty()
        && file
            .seek(SeekFrom::Start(index.offset - index.tail.len() as u64))
            .is_ok()
        && {
            let mut tail = vec![0; index.tail.len()];
            file.read_exact(&mut tail).is_ok() && tail == index.tail
        };
    let start = if incremental { index.offset } else { bounded };
    if file.seek(SeekFrom::Start(start)).is_err() {
        *index = Index::default();
        return;
    }
    let mut reader = BufReader::new(file.take(stamp.0 - start));
    let mut line = Vec::new();
    let mut offset = start;
    if !incremental && start > 0 {
        let Ok(count) = reader.read_until(b'\n', &mut line) else {
            *index = Index::default();
            return;
        };
        offset += count as u64;
    }
    let mut titles = if incremental {
        std::mem::take(&mut index.titles)
    } else {
        Titles::new()
    };
    let mut tail = if incremental {
        std::mem::take(&mut index.tail)
    } else {
        Vec::new()
    };
    loop {
        line.clear();
        if !matches!(reader.read_until(b'\n', &mut line), Ok(count) if count > 0)
            || line.last() != Some(&b'\n')
        {
            break;
        }
        offset += line.len() as u64;
        tail = line[line.len().saturating_sub(128)..].to_vec();
        if let Ok(row) = serde_json::from_slice::<TitleRow>(&line) {
            let title = row
                .thread_name
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !row.id.is_empty() && !title.is_empty() {
                titles.insert(row.id, super::display(&title));
            }
        }
    }
    *index = Index {
        stamp: Some(stamp),
        offset,
        tail,
        titles,
    };
}

fn read_titles(homes: &[PathBuf], cache: &mut Cached) {
    let paths: BTreeSet<_> = homes
        .iter()
        .map(|home| home.join("session_index.jsonl"))
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    cache.indices.retain(|path, _| paths.contains(path));
    let mut merged = Titles::new();
    let mut conflicts = BTreeSet::new();
    for path in paths {
        let index = cache.indices.entry(path.clone()).or_default();
        load_index(&path, index);
        for (id, title) in &index.titles {
            if merged
                .insert(id.clone(), title.clone())
                .is_some_and(|previous| previous != *title)
            {
                conflicts.insert(id.clone());
            }
        }
    }
    for id in conflicts {
        merged.remove(&id);
    }
    if merged != cache.titles {
        cache.rev = cache.rev.wrapping_add(1);
        cache.titles = merged;
    }
}

pub(super) fn read(executable: Option<&Path>, port: u16) -> Metadata {
    let home = dirs::home_dir();
    let xdg = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    let default_codex = crate::spend::sources::codex_home();
    let homes: BTreeSet<_> = crate::providers::account_scan_roots()
        .into_iter()
        .chain([default_codex.clone()])
        .chain(home.as_ref().map(|home| home.join(".codex")))
        .filter(|home| {
            home.join("session_index.jsonl").is_file()
                || home.join("config.toml").is_file()
                    && (*home == default_codex
                        || home.file_name().is_some_and(|name| name == ".codex"))
        })
        .collect();
    let homes: Vec<_> = homes.into_iter().collect();
    let configuration = known_root(
        magpie_roots(executable, home.as_deref(), xdg.as_deref()),
        port,
    )
    .and_then(|(root, settings)| static_configuration(&root, settings, &homes, port));
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    read_titles(&homes, &mut cache);
    let mut revision = DefaultHasher::new();
    cache.rev.hash(&mut revision);
    serde_json::to_vec(&configuration)
        .unwrap_or_default()
        .hash(&mut revision);
    Metadata {
        revision: format!("{:016x}", revision.finish()),
        titles: cache.titles.clone(),
        configuration,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn fixture(label: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("pane-magpie-{label}-{}", std::process::id()));
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn finds_portable_and_xdg_roots_and_refuses_ambiguous_port() {
        let base = fixture("roots");
        let home = base.join("home");
        let xdg = base.join("xdg");
        let app = base.join("Magpie.app/Contents/MacOS/magpie");
        for root in [
            home.join(".config/magpie"),
            xdg.join("magpie"),
            base.join("data"),
        ] {
            fs::create_dir_all(&root).unwrap();
            fs::write(root.join("settings.json"), r#"{"port":4345}"#).unwrap();
        }
        fs::write(base.join(".portable"), "").unwrap();
        let roots = magpie_roots(Some(&app), Some(&home), Some(&xdg));
        assert_eq!(known_root(roots, 4345).unwrap().0, base.join("data"));
        let candidates = magpie_roots(None, Some(&home), Some(&xdg));
        assert!(known_root(candidates.clone(), 4345).is_none());
        fs::write(xdg.join("magpie/settings.json"), r#"{"port":4346}"#).unwrap();
        assert_eq!(known_root(candidates, 4346).unwrap().0, xdg.join("magpie"));
    }

    #[test]
    fn separates_catalog_visibility_from_local_bindings_without_account_suffixes() {
        let root = fixture("groups");
        let path = root.join("providers.json");
        fs::write(&path, r#"{"providers":[{"apiKey":"synthetic-secret"}],"groups":[{"id":"nested","name":"Nested","members":["group/inner","codex/gpt:high#anon@example.invalid"],"match":["*"]},{"id":"gone","hidden":true}]}"#).unwrap();
        let config = static_configuration(
            &root,
            serde_json::from_str(
                r#"{"pickedModels":{"codex":["group/nested"],"claude":["elsewhere/model"]}}"#,
            )
            .unwrap(),
            &[],
            4345,
        )
        .unwrap();
        assert_eq!(config.groups.len(), 1);
        assert_eq!(config.groups[0].members, ["group/inner", "codex/gpt:high"]);
        assert!(config.groups[0].dynamic);
        assert_eq!(config.visible["codex"], ["group/nested"]);
        assert!(config.bindings.is_empty());
        assert!(!serde_json::to_string(&config)
            .unwrap()
            .contains("example.invalid"));
        fs::write(&path, r#"{"groups":[]}"#).unwrap();
        assert!(static_configuration(&root, Settings::default(), &[], 4345)
            .unwrap()
            .groups
            .is_empty());
        fs::write(&path, "{").unwrap();
        assert!(static_configuration(&root, Settings::default(), &[], 4345).is_none());
    }

    #[test]
    fn keeps_multiple_codex_home_bindings_separate() {
        let root = fixture("bindings");
        let first = fixture("home-one");
        let second = fixture("home-two");
        for (home, group) in [(&first, "group/one"), (&second, "group/two")] {
            fs::write(
                home.join("config.toml"),
                format!(
                    "model = \"{group}\"\nmodel_provider = \"magpie\"\n[model_providers.magpie]\nbase_url = \"http://127.0.0.1:4345/v1\"\n"
                ),
            )
            .unwrap();
        }
        let config = static_configuration(
            &root,
            Settings {
                port: Some(4345),
                picked_models: BTreeMap::from([("codex".into(), vec!["group/visible".into()])]),
            },
            &[first, second],
            4345,
        )
        .unwrap();
        assert_eq!(config.visible["codex"], ["group/visible"]);
        assert_eq!(config.bindings.len(), 2);
        assert_eq!(config.bindings[0].groups, ["group/one"]);
        assert_eq!(config.bindings[1].groups, ["group/two"]);
    }

    #[test]
    fn titles_follow_exact_ids_and_renames_and_clear_missing_or_conflicting_homes() {
        let first = fixture("titles-a");
        let second = fixture("titles-b");
        let index = first.join("session_index.jsonl");
        fs::write(
            &index,
            "{\"id\":\"a\",\"thread_name\":\"Same\"}\n{\"id\":\"b\",\"thread_name\":\"Same\"}\n",
        )
        .unwrap();
        let homes = [first, second.clone()];
        let mut cache = Cached::default();
        read_titles(&homes, &mut cache);
        assert_eq!(cache.titles.len(), 2);
        use std::io::Write;
        let mut writer = fs::OpenOptions::new().append(true).open(&index).unwrap();
        write!(writer, "{{\"id\":\"a\",\"thread_name\":\"Renamed\"}}").unwrap();
        read_titles(&homes, &mut cache);
        assert_eq!(cache.titles["a"], "Same");
        writeln!(writer).unwrap();
        drop(writer);
        read_titles(&homes, &mut cache);
        assert_eq!(cache.titles["a"], "Renamed");
        let second_index = second.join("session_index.jsonl");
        fs::write(
            &second_index,
            "{\"id\":\"a\",\"thread_name\":\"Different\"}\n",
        )
        .unwrap();
        read_titles(&homes, &mut cache);
        assert!(!cache.titles.contains_key("a"));
        fs::remove_file(second_index).unwrap();
        fs::write(&index, "{\"id\":\"c\",\"thread_name\":\"Replacement without either previous ID, with more content than the former two lines combined so it is larger\"}\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n").unwrap();
        read_titles(&homes, &mut cache);
        assert_eq!(cache.titles.len(), 1);
        assert!(cache.titles.contains_key("c"));
        fs::remove_file(index).unwrap();
        read_titles(&homes, &mut cache);
        assert!(cache.titles.is_empty());
    }
}
