//! Package-manager, compiler and IDE caches. Only data that the tool rebuilds
//! or downloads again is listed: no virtualenvs, settings or local history.

#[cfg(unix)]
use crate::cleaner::{Action, Target};
use crate::cleaner::{Group, Item, Risk};
use crate::fsutil::{self, Program, Running};
#[cfg(unix)]
use crate::runner;
use rayon::prelude::*;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::{Duration, SystemTime};
#[cfg(unix)]
use walkdir::WalkDir;

const JS: &str = "JavaScript";
const PYTHON: &str = "Python";
const NATIVE: &str = "Rust & Go";
const DOTNET: &str = ".NET & Java";
const IDE: &str = "Editors & IDEs";

/// Where Windows keeps what is listed below by its Linux folder. The first
/// match counts; folders that are not here have the same name on both.
#[cfg(windows)]
const PLACES: &[(&str, &str)] = &[
    (".npm/", "AppData/Local/npm-cache/"),
    (".cache/yarn", "AppData/Local/Yarn/Cache"),
    (".yarn/berry/cache", "AppData/Local/Yarn/Berry/cache"),
    (".cache/pnpm", "AppData/Local/pnpm-cache"),
    (".cache/pip", "AppData/Local/pip/Cache"),
    (".cache/uv", "AppData/Local/uv/cache"),
    (".cache/pypoetry/", "AppData/Local/pypoetry/Cache/"),
    (".cache/go-build", "AppData/Local/go-build"),
    (".cache/JetBrains", "AppData/Local/JetBrains"),
    (".config/", "AppData/Roaming/"),
];

fn place(home: &Path, folder: &str) -> PathBuf {
    #[cfg(windows)]
    if let Some((linux, windows)) = PLACES.iter().find(|(l, _)| folder.starts_with(l)) {
        return fsutil::under(home, &folder.replacen(linux, windows, 1));
    }
    fsutil::under(home, folder)
}

struct Cache {
    id: &'static str,
    category: &'static str,
    label: &'static str,
    description: &'static str,
    dirs: &'static [&'static str],
    risk: Risk,
    program: Option<Program>,
}

const CARGO: Program = Program {
    label: "Cargo",
    names: &["cargo", "rustc"],
    exe: &[],
};
const GO: Program = Program {
    label: "Go",
    names: &["go"],
    exe: &[],
};

const CACHES: &[Cache] = &[
    Cache {
        id: "npm",
        category: JS,
        label: "npm cache",
        description: "Downloaded packages and logs. npm downloads them again when needed.",
        dirs: &[".npm/_cacache", ".npm/_logs"],
        risk: Risk::Safe,
        program: None,
    },
    Cache {
        id: "yarn",
        category: JS,
        label: "Yarn classic cache",
        description: "Packages downloaded by Yarn 1. Downloaded again when needed.",
        dirs: &[".cache/yarn"],
        risk: Risk::Safe,
        program: None,
    },
    Cache {
        id: "yarn-berry",
        category: JS,
        label: "Yarn global cache",
        description: "Yarn 2+ Plug'n'Play projects run directly from this cache and need yarn install afterwards.",
        dirs: &[".yarn/berry/cache"],
        risk: Risk::Caution,
        program: None,
    },
    Cache {
        id: "pnpm-meta",
        category: JS,
        label: "pnpm metadata cache",
        description: "Package lists and one-time downloads. Downloaded again when needed.",
        dirs: &[".cache/pnpm"],
        risk: Risk::Safe,
        program: None,
    },
    Cache {
        id: "pip",
        category: PYTHON,
        label: "pip cache",
        description: "Downloaded and built Python packages. Downloaded or built again when needed.",
        dirs: &[".cache/pip"],
        risk: Risk::Safe,
        program: Some(Program {
            label: "pip",
            names: &["pip", "pip3"],
            exe: &[],
        }),
    },
    Cache {
        id: "uv",
        category: PYTHON,
        label: "uv cache",
        description: "Downloaded Python packages and tools. Files your projects still share with it are not counted.",
        dirs: &[".cache/uv"],
        risk: Risk::Safe,
        program: Some(Program {
            label: "uv",
            names: &["uv", "uvx"],
            exe: &[],
        }),
    },
    Cache {
        id: "poetry",
        category: PYTHON,
        label: "Poetry cache",
        description: "Downloaded Python packages. The environments of your projects are kept.",
        dirs: &[".cache/pypoetry/cache", ".cache/pypoetry/artifacts"],
        risk: Risk::Safe,
        program: None,
    },
    Cache {
        id: "cargo-registry",
        category: NATIVE,
        label: "Cargo registry cache",
        description: "Downloaded Rust packages. Downloaded again at the next build.",
        dirs: &[".cargo/registry/cache", ".cargo/registry/src"],
        risk: Risk::Safe,
        program: Some(CARGO),
    },
    Cache {
        id: "go-build",
        category: NATIVE,
        label: "Go build cache",
        description: "Compiled packages. The next build of each project is slower.",
        dirs: &[".cache/go-build"],
        risk: Risk::Safe,
        program: Some(GO),
    },
    Cache {
        id: "go-mod",
        category: NATIVE,
        label: "Go module cache",
        description: "Downloaded module sources. Builds need network access until they are fetched again.",
        dirs: &["go/pkg/mod"],
        risk: Risk::Caution,
        program: Some(GO),
    },
    Cache {
        id: "nuget-http",
        category: DOTNET,
        label: "NuGet download cache",
        description: "Copies of NuGet downloads. Installed packages are kept.",
        dirs: NUGET_HTTP,
        risk: Risk::Safe,
        program: None,
    },
    Cache {
        id: "gradle",
        category: DOTNET,
        label: "Gradle cache",
        description:
            "Downloaded Java packages and build results. The next build needs network access and takes longer.",
        dirs: &[".gradle/caches"],
        risk: Risk::Caution,
        program: None,
    },
];
const NUGET_HTTP: &[&str] = if cfg!(windows) {
    &["AppData/Local/NuGet/v3-cache"]
} else {
    &[".local/share/NuGet/http-cache"]
};

/// Caches whose folders refer to each other or are only hash buckets, so
/// cleaning a part of them is unsafe or meaningless.
const WHOLE: &[&str] = &["uv", "go-build", "gradle"];

struct CodeEditor {
    id: &'static str,
    config: &'static str,
    program: Program,
}

const EDITORS: &[CodeEditor] = &[
    CodeEditor {
        id: "vscode",
        config: ".config/Code",
        program: Program {
            label: "VS Code",
            names: &["code"],
            exe: &["/share/code/", "/code/code", "/microsoft vs code/"],
        },
    },
    CodeEditor {
        id: "vscode-insiders",
        config: ".config/Code - Insiders",
        program: Program {
            label: "VS Code Insiders",
            names: &["code-insiders", "code - insiders"],
            exe: &["/code-insiders", "/microsoft vs code insiders/"],
        },
    },
    CodeEditor {
        id: "vscodium",
        config: ".config/VSCodium",
        program: Program {
            label: "VSCodium",
            names: &["codium"],
            exe: &["/codium"],
        },
    },
];

const EDITOR_CACHE_DIRS: &[&str] = &[
    "Cache",
    "CachedData",
    "Code Cache",
    "GPUCache",
    "CachedExtensionVSIXs",
    "logs",
];

const JETBRAINS: Program = Program {
    label: "A JetBrains IDE",
    names: &[
        "idea",
        "pycharm",
        "webstorm",
        "goland",
        "clion",
        "rustrover",
        "phpstorm",
        "rider",
        "datagrip",
        "rubymine",
        "dataspell",
        "idea64",
        "pycharm64",
        "webstorm64",
        "goland64",
        "clion64",
        "rustrover64",
        "phpstorm64",
        "rider64",
        "datagrip64",
        "rubymine64",
        "dataspell64",
    ],
    exe: &["/jbr/bin/java", "jetbrains"],
};
/// ~/.cache/JetBrains/<IDE> also contains LocalHistory, which is user data.
const JETBRAINS_DIRS: &[&str] = &["caches", "index", "tmp", "jcef_cache", "log"];

pub fn scan(home: &Path, running: &Running) -> Vec<Item> {
    let mut items: Vec<Item> = CACHES
        .par_iter()
        .filter_map(|c| {
            let dirs: Vec<PathBuf> = c.dirs.iter().map(|d| place(home, d)).collect();
            let item = Item::contents_of(c.id, c.category, c.label, &dirs)?
                .describe(c.description)
                .risk(c.risk);
            let item = if WHOLE.contains(&c.id) { item.whole() } else { item };
            Some(match c.program {
                Some(p) => item.guarded(p, running),
                None => item,
            })
        })
        .collect();
    #[cfg(unix)]
    items.extend(pnpm_store(home));
    items.extend(EDITORS.iter().filter_map(|e| {
        let dirs: Vec<PathBuf> = EDITOR_CACHE_DIRS
            .iter()
            .map(|d| place(home, e.config).join(d))
            .collect();
        Some(
            Item::contents_of(e.id, IDE, &format!("{} caches", e.program.label), &dirs)?
                .describe("Cached data and logs. Settings, extensions and open workspaces are kept.")
                .guarded(e.program, running),
        )
    }));
    items.extend(jetbrains(home, running));
    // Keep categories together, in the order they are declared.
    let order = [JS, PYTHON, NATIVE, DOTNET, IDE];
    items.sort_by_key(|i| order.iter().position(|c| *c == i.view.category));
    items
}

/// Files this new may belong to an install that has not linked them yet.
#[cfg(unix)]
const PNPM_SETTLED: Duration = Duration::from_secs(60 * 60);

/// Files in the pnpm store that no project links to, and their size. Every
/// major version of pnpm has its own folder in the store: v3, v10, v11…
#[cfg(unix)]
pub fn pnpm_unused(store: &Path) -> (Vec<Target>, u64) {
    let now = SystemTime::now();
    let (mut targets, mut bytes) = (Vec::new(), 0);
    for version in fsutil::children(store) {
        for entry in WalkDir::new(version.join("files"))
            .follow_links(false)
            .into_iter()
            .flatten()
        {
            let Ok(m) = entry.metadata() else { continue };
            let settled = m
                .modified()
                .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > PNPM_SETTLED));
            if m.is_file() && m.nlink() == 1 && settled {
                bytes += m.blocks() * 512;
                targets.push(Target {
                    path: entry.into_path(),
                    root: store.to_path_buf(),
                });
            }
        }
    }
    (targets, bytes)
}

#[cfg(unix)]
fn pnpm_store(home: &Path) -> Option<Item> {
    let store = home.join(".local/share/pnpm/store");
    let (unused, bytes) = pnpm_unused(&store);
    (!unused.is_empty()).then(|| {
        Item::new(
            "pnpm-store",
            JS,
            "pnpm packages no project uses",
            Action::PnpmStore {
                pnpm: runner::find_tool("pnpm"),
                store: store.clone(),
            },
        )
        .describe("Left behind by older pnpm versions and by projects you updated or deleted. pnpm downloads them again if needed.")
        .sized(bytes, unused.len())
        .preview([store.display().to_string()])
    })
}

fn jetbrains(home: &Path, running: &Running) -> Option<Item> {
    let groups: Vec<Group> = fsutil::children(&place(home, ".cache/JetBrains"))
        .into_iter()
        .filter(|ide| ide.file_name().is_some_and(|n| n != "Toolbox"))
        .flat_map(|ide| JETBRAINS_DIRS.iter().map(move |d| ide.join(d)))
        .filter_map(|root| Group::contents(&root))
        .collect();
    Some(
        Item::grouped("jetbrains", IDE, "JetBrains IDE caches", groups)?
            .describe("Indexes and caches. Projects are re-indexed on next open; Local History is kept.")
            .guarded(JETBRAINS, running),
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn keeps_user_data_next_to_caches() {
        let home = crate::safety::test_home().join("dev");
        for f in [
            ".cache/pypoetry/cache/x",
            ".cache/pypoetry/virtualenvs/proj/bin/python",
            ".cache/JetBrains/IdeaIC2026.1/caches/c",
            ".cache/JetBrains/IdeaIC2026.1/LocalHistory/changes",
            ".config/Code/CachedData/d",
            ".config/Code/User/settings.json",
            ".npm/_cacache/i",
            ".npm/_npx/keep",
        ] {
            let p = home.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let items = scan(&home, &Running::snapshot());
        let poetry = items.iter().find(|i| i.view.id == "poetry").unwrap();
        assert!(poetry.view.parts.is_empty(), "one entry leaves nothing to choose");
        let all: Vec<String> = items.into_iter().flat_map(|i| i.view.preview).collect();
        let has = |s: &str| all.iter().any(|p| p.contains(s));
        assert!(has("pypoetry/cache") && has("/caches/") && has("CachedData") && has("_cacache"));
        assert!(!has("virtualenvs") && !has("LocalHistory") && !has("User") && !has("_npx"));
    }

    #[test]
    fn pnpm_store_of_every_version_is_cleaned() {
        let home = crate::safety::test_home().join("dev-pnpm");
        let store = home.join(".local/share/pnpm/store");
        let old = SystemTime::now() - Duration::from_secs(24 * 60 * 60);
        let add = |name: &str, modified: SystemTime| {
            let p = store.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "x").unwrap();
            fs::File::options()
                .write(true)
                .open(&p)
                .unwrap()
                .set_modified(modified)
                .unwrap();
            p
        };
        let unused = [add("v3/files/00/a", old), add("v10/files/00/b", old)];
        let kept = [
            add("v10/files/00/linked", old),
            add("v11/files/00/new", SystemTime::now()),
            add("v11/index.db", old),
        ];
        fs::hard_link(&kept[0], home.join("project")).unwrap();

        let item = pnpm_store(&home).unwrap();
        assert_eq!(item.view.count, 2);
        let freed = crate::cleaner::apply(Action::Delete(pnpm_unused(&store).0)).unwrap();
        assert_eq!(freed, item.view.size);
        assert!(unused.iter().all(|p| !p.exists()));
        assert!(kept.iter().all(|p| p.exists()));
        assert!(pnpm_store(&home).is_none());
    }

    #[test]
    fn caches_split_into_their_folders() {
        let home = crate::safety::test_home().join("dev-parts");
        for f in [
            ".npm/_cacache/i",
            ".npm/_logs/l",
            ".cache/uv/archive-v0/a",
            ".cache/uv/wheels-v5/w",
        ] {
            let p = home.join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let items = scan(&home, &Running::snapshot());
        let parts = |id: &str| -> Vec<String> {
            let item = items.iter().find(|i| i.view.id == id).unwrap();
            item.view.parts.iter().map(|p| p.label.clone()).collect()
        };
        assert_eq!(parts("npm"), ["~/dev-parts/.npm/_cacache", "~/dev-parts/.npm/_logs"]);
        assert!(parts("uv").is_empty());
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn finds_windows_caches_and_keeps_user_data() {
        let home = crate::safety::test_home().join("dev");
        for f in [
            "AppData/Local/npm-cache/_cacache/i",
            "AppData/Local/pip/Cache/http/x",
            "AppData/Local/pypoetry/Cache/cache/x",
            "AppData/Local/pypoetry/Cache/virtualenvs/proj/python.exe",
            "AppData/Roaming/Code/CachedData/d",
            "AppData/Roaming/Code/User/settings.json",
            "AppData/Local/JetBrains/IdeaIC2026.1/caches/c",
            "AppData/Local/JetBrains/IdeaIC2026.1/LocalHistory/changes",
        ] {
            let p = fsutil::under(&home, f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, "x").unwrap();
        }
        let items = scan(&home, &Running::snapshot());
        let all: Vec<String> = items.iter().flat_map(|i| i.view.preview.clone()).collect();
        let has = |s: &str| all.iter().any(|p| p.contains(s));
        assert!(
            has("_cacache") && has(r"pip\Cache") && has(r"pypoetry\Cache\cache") && has("CachedData"),
            "{all:?}"
        );
        assert!(has(r"IdeaIC2026.1\caches"));
        assert!(!has("virtualenvs") && !has("LocalHistory") && !has("User\\") && !has("settings.json"));
        for item in items {
            crate::cleaner::apply(item.action).unwrap();
        }
        assert!(fsutil::under(&home, "AppData/Roaming/Code/User/settings.json").exists());
        assert!(!fsutil::under(&home, "AppData/Local/pip/Cache/http").exists());
    }
}
