// Copyright (c) Pavel Sich.
// Licensed under the MIT License.

//! What a folder can run: its apps, tests, watchers, simulators, databases
//! and deploys, found from the files it already has, with the command for each.
//!
//! ```no_run
//! let report = runnables::report(std::path::Path::new("."));
//! for group in &report.groups {
//!     for task in &group.tasks {
//!         println!("{} · {}: {}", group.title, task.name, task.command);
//!     }
//! }
//! ```
//!
//! [`detect`] returns the groups; [`report`] adds the one to run by default.
//! The `runnables` binary prints the same as JSON (`runnables detect <folder>`)
//! and serves it to coding agents over MCP (`runnables mcp`).
//!
//! Made for [Edit](https://rustedit.dev), whose Run bar, iPhone app and IDE
//! extension all use it.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

mod android;
pub mod deploy;
mod ios;
mod mcp;

pub use mcp::serve as mcp;
pub use android::git_bash;

/// Looks on PATH first, then in `extra_dirs`. An app opened from Finder does
/// not get the shell's PATH.
pub fn find_executable(name: &str, extra_dirs: &[PathBuf]) -> Option<PathBuf> {
    let suffixes: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    let path_dirs =
        std::env::var_os("PATH").map(|path| std::env::split_paths(&path).collect::<Vec<_>>());
    path_dirs
        .unwrap_or_default()
        .iter()
        .chain(extra_dirs)
        .find_map(|dir| {
            suffixes
                .iter()
                .map(|suffix| dir.join(format!("{name}{suffix}")))
                .find(|path| path.is_file())
        })
}

/// The JSON `runnables detect` prints.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub default: Option<String>,
    pub groups: Vec<Group>,
}

pub fn report(root: &Path) -> Report {
    let groups = detect(root);
    let default = default_task(&groups).map(|task| task.id.clone());
    Report { default, groups }
}

const MAX_DEPTH: usize = 4;
const MAX_ENTRIES: usize = 20_000;
const SKIPPED_DIRS: [&str; 16] = [
    "node_modules",
    "bin",
    "obj",
    "target",
    "dist",
    "build",
    "out",
    "artifacts",
    "publish",
    "vendor",
    "packages",
    "TestResults",
    "wwwroot",
    "Migrations",
    "Pods",
    "DerivedData",
];
/// Folders whose projects come with the code rather than being it, so they
/// are listed after the folder's own.
const INCIDENTAL_DIRS: [&str; 17] = [
    "sample",
    "samples",
    "example",
    "examples",
    "demo",
    "demos",
    "doc",
    "docs",
    "benchmark",
    "benchmarks",
    "test",
    "tests",
    "third_party",
    "thirdparty",
    "external",
    "playground",
    "fuzz",
];

/// Whether `relative` is in a sample, a test or a copy of someone else's
/// code, like `Blazor.Diagrams-develop/samples`.
fn is_incidental(relative: &str) -> bool {
    relative.split('/').any(|segment| {
        let segment = segment.to_lowercase();
        INCIDENTAL_DIRS.contains(&segment.as_str())
            || ["-develop", "-master", "-main"]
                .iter()
                .any(|suffix| segment.ends_with(suffix))
    })
}

/// What a task looks like in the menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TaskIcon {
    Run,
    Watch,
    Release,
    Database,
    Migration,
    Test,
    Build,
    Lint,
    Container,
    /// Runs on a phone or a tablet.
    Device,
    /// Opens the project in its IDE.
    Open,
}

/// One command that Play can run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunTask {
    /// Stays the same between scans, so that the folder's pick is kept.
    pub id: String,
    /// What it runs, like the project's name.
    pub name: String,
    /// How it runs it, like "Watch".
    pub label: String,
    pub command: String,
    pub icon: TaskIcon,
    /// Where the app listens, for Open in Browser.
    pub url: Option<String>,
    /// Ends by itself, like a migration, so it runs next to the app instead
    /// of becoming what Play runs.
    pub one_shot: bool,
    /// Typed without pressing Return, for the user to finish, like a
    /// migration's name.
    pub finish: bool,
}

impl RunTask {
    fn new(
        id: impl Into<String>,
        name: &str,
        label: &str,
        command: String,
        icon: TaskIcon,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.to_string(),
            label: label.to_string(),
            command,
            icon,
            url: None,
            one_shot: false,
            finish: false,
        }
    }

    fn one_shot(mut self) -> Self {
        self.one_shot = true;
        self
    }

    /// A command that runs once in the tools terminal and does not become Play's pick.
    pub fn once(id: impl Into<String>, name: &str, command: String) -> Self {
        Self::new(id, name, "Once", command, TaskIcon::Release).one_shot()
    }

    fn finish(mut self) -> Self {
        self.one_shot = true;
        self.finish = true;
        self
    }

    fn url(mut self, url: Option<String>) -> Self {
        self.url = url;
        self
    }
}

/// What kind of project a group is, for its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectKind {
    Aspire,
    Web,
    Desktop,
    Console,
    Worker,
    Script,
    Rust,
    Node,
    Go,
    Database,
    Tests,
    Compose,
    Tools,
    Mobile,
}

/// A section of the menu: a project and the ways to run it.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub title: String,
    /// Like "net10.0 · Web" or "Rust".
    pub detail: String,
    pub kind: ProjectKind,
    pub tasks: Vec<RunTask>,
    /// A sample, a test or someone else's code, listed after the rest.
    pub incidental: bool,
    /// What the folder is for, like its app or its database, and not a
    /// helper beside it: a check, a library's tool, a build script.
    #[serde(default)]
    pub main: bool,
    /// The folder it is in under the root, with `/` between its parts.
    /// Empty for the root itself.
    #[serde(default)]
    pub dir: String,
}

// Scanning

#[derive(Default)]
struct Found {
    csprojs: Vec<PathBuf>,
    scripts: Vec<PathBuf>,
    cargo_dirs: Vec<PathBuf>,
    node_dirs: Vec<PathBuf>,
    deno_files: Vec<PathBuf>,
    go_dirs: Vec<PathBuf>,
    xcodegen_specs: Vec<PathBuf>,
    xcode_projects: Vec<PathBuf>,
    xcode_workspaces: Vec<PathBuf>,
    gradle_settings: Vec<PathBuf>,
    compose: Option<PathBuf>,
}

fn walk(root: &Path) -> Found {
    let mut found = Found::default();
    let mut queue = vec![(root.to_path_buf(), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = queue.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            seen += 1;
            if seen > MAX_ENTRIES {
                return found;
            }
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_dir() {
                if name.ends_with(".xcodeproj") {
                    found.xcode_projects.push(path);
                    continue;
                }
                if name.ends_with(".xcworkspace") {
                    found.xcode_workspaces.push(path);
                    continue;
                }
                if depth < MAX_DEPTH
                    && !name.starts_with('.')
                    && !SKIPPED_DIRS.contains(&name.as_str())
                {
                    queue.push((path, depth + 1));
                }
                continue;
            }
            match name.as_str() {
                "Cargo.toml" => found.cargo_dirs.push(dir.clone()),
                "package.json" => found.node_dirs.push(dir.clone()),
                "deno.json" | "deno.jsonc" => found.deno_files.push(path),
                "go.mod" => found.go_dirs.push(dir.clone()),
                "project.yml" => found.xcodegen_specs.push(path),
                "settings.gradle" | "settings.gradle.kts" => found.gradle_settings.push(path),
                "compose.yaml" | "compose.yml" | "docker-compose.yml" | "docker-compose.yaml"
                    if depth == 0 && found.compose.is_none() =>
                {
                    found.compose = Some(path);
                }
                _ if name.ends_with(".csproj") => found.csprojs.push(path),
                _ if name.ends_with(".cs") && depth <= 1 => found.scripts.push(path),
                _ => {}
            }
        }
    }
    for list in [
        &mut found.csprojs,
        &mut found.scripts,
        &mut found.cargo_dirs,
        &mut found.node_dirs,
        &mut found.deno_files,
        &mut found.go_dirs,
        &mut found.xcodegen_specs,
        &mut found.xcode_projects,
        &mut found.xcode_workspaces,
        &mut found.gradle_settings,
    ] {
        list.sort();
    }
    found
}

/// Everything in `root` that can be run, the most likely pick first.
pub fn detect(root: &Path) -> Vec<Group> {
    let mut found = walk(root);
    include_workspaces(root, &mut found.node_dirs);
    let mut groups = dotnet_groups(root, &found);
    groups.extend(cargo_groups(root, &found.cargo_dirs));
    groups.extend(node_groups(root, &found.node_dirs));
    groups.extend(deno_groups(root, &found.deno_files));
    groups.extend(go_groups(root, &found.go_dirs));
    groups.extend(ios::groups(
        root,
        &found.xcodegen_specs,
        &found.xcode_projects,
        &found.xcode_workspaces,
    ));
    groups.extend(android::groups(root, &found.gradle_settings));
    if let Some(compose) = &found.compose {
        groups.push(compose_group(root, compose));
    }
    settle_main(&mut groups);
    groups.sort_by_key(|group| (group.incidental, !group.main));
    groups
}

/// This many projects made from one template, side by side in a folder, are
/// a collection, like one project per video, and none of them is the app.
const COLLECTION: usize = 4;

/// Decides what is main once every project is known.
fn settle_main(groups: &mut [Group]) {
    for group in groups.iter_mut() {
        group.main &= !group.incidental;
    }
    let shape = |group: &Group| {
        let mut labels: Vec<String> = group.tasks.iter().map(|task| task.label.clone()).collect();
        labels.sort();
        (parent_dir(&group.dir).to_string(), labels)
    };
    let mut alike: HashMap<(String, Vec<String>), usize> = HashMap::new();
    for group in groups.iter() {
        if group.kind == ProjectKind::Node && group.main {
            *alike.entry(shape(group)).or_default() += 1;
        }
    }
    for group in groups.iter_mut() {
        // A dev server at a known address is a site, however many there are.
        let serves = group.tasks.iter().any(|task| task.url.is_some());
        if group.kind == ProjectKind::Node
            && group.main
            && !serves
            && alike.get(&shape(group)).is_some_and(|count| *count >= COLLECTION)
        {
            group.main = false;
        }
    }
    // A folder of libraries or scripts has no app, so what it has is all main.
    if !groups.iter().any(|group| group.main) {
        for group in groups.iter_mut() {
            group.main = !group.incidental;
        }
    }
}

/// The folder a project file is in: `web/src` for `web/src/App.csproj`.
fn parent_dir(relative: &str) -> &str {
    relative.rsplit_once('/').map_or("", |(dir, _)| dir)
}

/// `relative`, with the root itself as an empty string.
fn folder(relative: String) -> String {
    if relative == "." { String::new() } else { relative }
}

/// The task Play runs when the folder has no pick yet.
pub fn default_task(groups: &[Group]) -> Option<&RunTask> {
    groups
        .iter()
        .flat_map(|group| &group.tasks)
        .find(|task| !task.one_shot)
}

pub fn find_task<'a>(groups: &'a [Group], id: &str) -> Option<&'a RunTask> {
    groups
        .iter()
        .flat_map(|group| &group.tasks)
        .find(|task| task.id == id)
}

fn relative(root: &Path, path: &Path) -> String {
    let relative = path.strip_prefix(root).unwrap_or(path);
    let text = relative.to_string_lossy().replace('\\', "/");
    if text.is_empty() { ".".into() } else { text }
}

/// Whether commands are written for PowerShell, the terminal's shell on
/// Windows, rather than a POSIX shell.
pub const POWERSHELL: bool = cfg!(windows);

/// Quotes a path for the shell when it needs it. PowerShell doubles a quote
/// inside single quotes; a POSIX shell closes, escapes and reopens.
pub fn quote(text: &str) -> String {
    let plain = text
        .chars()
        .all(|ch| ch.is_ascii_alphanumeric() || "-_./+@:=,".contains(ch));
    if plain && !text.is_empty() {
        text.to_string()
    } else if POWERSHELL {
        format!("'{}'", text.replace('\'', "''"))
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// `second` when `first` succeeds. Windows PowerShell 5.1 has no `&&`.
pub fn then(first: &str, second: &str) -> String {
    if POWERSHELL {
        format!("{first}; if ($?) {{ {second} }}")
    } else {
        format!("{first} && {second}")
    }
}

/// Goes to `dir`, then runs `command`; the shell stays there.
pub fn cd_then(dir: &str, command: &str) -> String {
    let cd = if POWERSHELL {
        format!("Set-Location -LiteralPath {}", quote(dir))
    } else {
        format!("cd {}", quote(dir))
    };
    then(&cd, command)
}

/// Runs `command` in `dir`, so the shell stays in the root: a subshell, or
/// PowerShell's location stack.
fn in_dir(root: &Path, dir: &Path, command: String) -> String {
    let relative = relative(root, dir);
    if relative == "." {
        command
    } else if POWERSHELL {
        format!(
            "Push-Location -LiteralPath {}; try {{ {command} }} finally {{ Pop-Location }}",
            quote(&relative)
        )
    } else {
        format!("(cd {} && {command})", quote(&relative))
    }
}

// .NET

#[derive(Debug, Default)]
struct CsProj {
    path: PathBuf,
    name: String,
    sdk: String,
    aspire_host: bool,
    exe: bool,
    desktop: bool,
    maui: bool,
    test: bool,
    frameworks: Vec<String>,
    packages: Vec<String>,
    references: Vec<PathBuf>,
}

impl CsProj {
    fn parse(path: &Path, text: &str) -> Self {
        let name = path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let sdk = attribute(text, "<Project", "Sdk").unwrap_or_default();
        let output = element(text, "OutputType").unwrap_or_default();
        let frameworks = element(text, "TargetFrameworks")
            .or_else(|| element(text, "TargetFramework"))
            .unwrap_or_default()
            .split(';')
            .map(str::trim)
            .filter(|framework| !framework.is_empty())
            .map(String::from)
            .collect();
        let packages: Vec<String> = attributes(text, "<PackageReference", "Include");
        let dir = path.parent().unwrap_or(Path::new(""));
        let references = attributes(text, "<ProjectReference", "Include")
            .into_iter()
            .map(|reference| normalize(&dir.join(reference.replace('\\', "/"))))
            .collect();
        let is_true = |name: &str| {
            element(text, name).is_some_and(|value| value.eq_ignore_ascii_case("true"))
        };
        let has_package = |prefix: &str| packages.iter().any(|package| package.starts_with(prefix));
        let maui = is_true("UseMaui");
        Self {
            path: path.to_path_buf(),
            name,
            aspire_host: is_true("IsAspireHost") || text.contains("Aspire.AppHost.Sdk"),
            exe: output.eq_ignore_ascii_case("Exe") || output.eq_ignore_ascii_case("WinExe"),
            desktop: maui
                || is_true("UseWPF")
                || is_true("UseWindowsForms")
                || has_package("Avalonia")
                || has_package("Uno."),
            maui,
            test: is_true("IsTestProject")
                || has_package("Microsoft.NET.Test.Sdk")
                || has_package("xunit")
                || has_package("NUnit")
                || has_package("MSTest")
                || sdk.starts_with("MSTest.Sdk"),
            sdk,
            frameworks,
            packages,
            references,
        }
    }

    fn kind(&self) -> Option<ProjectKind> {
        if self.test {
            None
        } else if self.aspire_host {
            Some(ProjectKind::Aspire)
        } else if self.sdk.ends_with(".Web") || self.sdk.ends_with(".BlazorWebAssembly") {
            Some(ProjectKind::Web)
        } else if self.sdk.ends_with(".Worker") {
            Some(ProjectKind::Worker)
        } else if self.desktop && (self.exe || self.maui) {
            Some(ProjectKind::Desktop)
        } else if self.exe {
            Some(ProjectKind::Console)
        } else {
            None
        }
    }

    fn uses_ef(&self) -> bool {
        self.packages
            .iter()
            .any(|package| package.starts_with("Microsoft.EntityFrameworkCore"))
    }

    fn has_ef_design(&self) -> bool {
        self.packages
            .iter()
            .any(|package| package == "Microsoft.EntityFrameworkCore.Design")
    }

    /// The framework to run, with whether `dotnet run` has to be told.
    fn framework(&self) -> (Option<&str>, bool) {
        let pick = if self.maui {
            // MAUI has no Linux target, so Linux runs the Android one.
            let platform = if cfg!(target_os = "macos") {
                "maccatalyst"
            } else if cfg!(windows) {
                "windows"
            } else {
                "android"
            };
            self.frameworks
                .iter()
                .find(|framework| framework.contains(platform))
        } else {
            self.frameworks
                .iter()
                .max_by_key(|framework| framework_version(framework))
        };
        (pick.map(String::as_str), self.frameworks.len() > 1)
    }
}

/// `net10.0` → 10.0, so that the newest one is picked.
fn framework_version(framework: &str) -> (u32, u32) {
    let digits = framework
        .strip_prefix("net")
        .unwrap_or_default()
        .split('-')
        .next()
        .unwrap_or_default();
    let mut parts = digits.split('.').map(|part| part.parse().unwrap_or(0));
    (parts.next().unwrap_or(0), parts.next().unwrap_or(0))
}

fn element(text: &str, name: &str) -> Option<String> {
    let open = format!("<{name}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find("</")? + start;
    Some(text[start..end].trim().to_string())
}

fn attribute(text: &str, tag: &str, name: &str) -> Option<String> {
    attributes(text, tag, name).into_iter().next()
}

fn attributes(text: &str, tag: &str, name: &str) -> Vec<String> {
    let mut values = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(tag) {
        rest = &rest[start + tag.len()..];
        let tag_text = &rest[..rest.find('>').unwrap_or(rest.len())];
        let key = format!("{name}=\"");
        if let Some(position) = tag_text.find(&key) {
            let value = &tag_text[position + key.len()..];
            if let Some(end) = value.find('"') {
                values.push(value[..end].to_string());
            }
        }
    }
    values
}

/// Resolves `..` without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut normal = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                normal.pop();
            }
            std::path::Component::CurDir => {}
            component => normal.push(component),
        }
    }
    normal
}

/// The first URL of the first profile that runs the project.
fn launch_url(project_dir: &Path) -> Option<String> {
    let text = fs::read_to_string(project_dir.join("Properties/launchSettings.json")).ok()?;
    let settings: serde_json::Value = serde_json::from_str(&text).ok()?;
    let profiles = settings.get("profiles")?.as_object()?;
    profiles
        .values()
        .filter(|profile| profile.get("commandName").and_then(|v| v.as_str()) == Some("Project"))
        .find_map(|profile| profile.get("applicationUrl")?.as_str())
        .and_then(|urls| urls.split(';').next())
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty())
}

/// The classes in `text` that derive from a `DbContext`, like
/// `class Shop(DbContextOptions<Shop> options) : IdentityDbContext<User>(options)`.
fn db_contexts(text: &str) -> Vec<String> {
    let mut contexts = Vec::new();
    for line in text.lines() {
        let Some(start) = line.find("class ") else {
            continue;
        };
        if line[..start].contains("abstract") || line.trim_start().starts_with("//") {
            continue;
        }
        let rest = &line[start + "class ".len()..];
        let name: String = rest
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_')
            .collect();
        let Some(colon) = rest.find(':') else {
            continue;
        };
        let base: String = rest[colon + 1..]
            .trim_start()
            .chars()
            .take_while(|ch| ch.is_alphanumeric() || *ch == '_' || *ch == '.')
            .collect();
        if !name.is_empty() && base.ends_with("DbContext") {
            contexts.push(name);
        }
    }
    contexts
}

fn project_contexts(project: &CsProj) -> Vec<String> {
    let Some(dir) = project.path.parent() else {
        return Vec::new();
    };
    let mut contexts = Vec::new();
    let mut queue = vec![(dir.to_path_buf(), 0)];
    while let Some((dir, depth)) = queue.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if path.is_dir() {
                if depth < MAX_DEPTH
                    && !name.starts_with('.')
                    && !SKIPPED_DIRS.contains(&name.as_str())
                {
                    queue.push((path, depth + 1));
                }
            } else if name.ends_with(".cs")
                && let Ok(text) = fs::read_to_string(&path)
                && text.contains("DbContext")
            {
                contexts.extend(db_contexts(&text));
            }
        }
    }
    contexts.sort();
    contexts.dedup();
    contexts
}

/// .NET 10 runs a single `.cs` file, which says what it needs with `#:` lines.
fn is_file_based_app(text: &str) -> bool {
    text.lines().take(20).any(|line| {
        let line = line.trim_start();
        line.starts_with("#!") || line.starts_with("#:")
    })
}

fn dotnet_groups(root: &Path, found: &Found) -> Vec<Group> {
    let projects: Vec<CsProj> = found
        .csprojs
        .iter()
        .filter_map(|path| Some(CsProj::parse(path, &fs::read_to_string(path).ok()?)))
        .collect();
    let mut groups = Vec::new();

    let mut apps: Vec<(&CsProj, ProjectKind)> = projects
        .iter()
        .filter_map(|project| Some((project, project.kind()?)))
        .collect();
    let rank = |kind: ProjectKind| match kind {
        ProjectKind::Aspire => 0,
        ProjectKind::Web => 1,
        ProjectKind::Desktop => 2,
        ProjectKind::Worker => 3,
        _ => 4,
    };
    // The app named like the folder is the one to run, more than a tool next to it.
    let folder = root
        .file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    apps.sort_by_key(|(project, kind)| {
        let relative = relative(root, &project.path);
        let name = project.name.to_lowercase();
        let named_like_folder = !folder.is_empty() && name.contains(&folder);
        (
            is_incidental(&relative),
            rank(*kind),
            !named_like_folder,
            relative.matches('/').count(),
            name,
        )
    });

    for (project, kind) in &apps {
        let relative = relative(root, &project.path);
        let (framework, explicit) = project.framework();
        let framework_arg = framework
            .filter(|_| explicit)
            .map(|framework| format!(" -f {framework}"))
            .unwrap_or_default();
        let target = format!("--project {}{framework_arg}", quote(&relative));
        let url = matches!(kind, ProjectKind::Web | ProjectKind::Aspire)
            .then(|| project.path.parent().and_then(launch_url))
            .flatten();
        let id = format!("dotnet:{relative}");
        let run = RunTask::new(
            format!("{id}:run"),
            &project.name,
            "Run",
            format!("dotnet run {target}"),
            TaskIcon::Run,
        )
        .url(url.clone());
        let watch = RunTask::new(
            format!("{id}:watch"),
            &project.name,
            "Watch",
            format!("dotnet watch {target}"),
            TaskIcon::Watch,
        )
        .url(url.clone());
        let release = RunTask::new(
            format!("{id}:release"),
            &project.name,
            "Run Release",
            format!("dotnet run -c Release {target}"),
            TaskIcon::Release,
        )
        .url(url);
        // Hot reload is what makes a web app worth watching.
        let tasks = match kind {
            ProjectKind::Web | ProjectKind::Aspire => vec![watch, run, release],
            ProjectKind::Desktop if project.maui => vec![run, release],
            _ => vec![run, watch, release],
        };
        let label = match kind {
            ProjectKind::Aspire => "Aspire AppHost",
            ProjectKind::Web => "Web",
            ProjectKind::Desktop => "Desktop",
            ProjectKind::Worker => "Worker",
            _ => "Console",
        };
        groups.push(Group {
            title: project.name.clone(),
            detail: match framework {
                Some(framework) => format!("{framework} · {label}"),
                None => label.to_string(),
            },
            kind: *kind,
            tasks,
            incidental: is_incidental(&relative),
            main: true,
            dir: parent_dir(&relative).to_string(),
        });
    }

    for path in &found.scripts {
        let dir = path.parent().unwrap_or(root);
        if found
            .csprojs
            .iter()
            .any(|csproj| csproj.parent() == Some(dir))
        {
            continue;
        }
        let Ok(text) = fs::read_to_string(path) else {
            continue;
        };
        if !is_file_based_app(&text) {
            continue;
        }
        let relative = relative(root, path);
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        groups.push(Group {
            title: name.clone(),
            detail: ".NET 10 · File-based app".into(),
            kind: ProjectKind::Script,
            tasks: vec![
                RunTask::new(
                    format!("dotnet-file:{relative}:run"),
                    &name,
                    "Run",
                    format!("dotnet run {}", quote(&relative)),
                    TaskIcon::Run,
                ),
                RunTask::new(
                    format!("dotnet-file:{relative}:watch"),
                    &name,
                    "Watch",
                    format!("dotnet watch {}", quote(&relative)),
                    TaskIcon::Watch,
                ),
            ],
            incidental: is_incidental(&relative),
            // One file is a script.
            main: false,
            dir: parent_dir(&relative).to_string(),
        });
    }

    groups.extend(ef_groups(root, &projects, &apps));

    let tests: Vec<&CsProj> = projects.iter().filter(|project| project.test).collect();
    if !tests.is_empty() {
        let mut tasks: Vec<RunTask> = Vec::new();
        if tests.len() > 1 {
            tasks.push(
                RunTask::new(
                    "dotnet-test:all",
                    "Tests",
                    "Run All Tests",
                    format!("dotnet test{}", solution_arg(root)),
                    TaskIcon::Test,
                )
                .one_shot(),
            );
        }
        tasks.extend(tests.iter().map(|project| {
            let relative = relative(root, &project.path);
            RunTask::new(
                format!("dotnet-test:{relative}"),
                &project.name,
                &format!("Test {}", project.name),
                format!("dotnet test {}", quote(&relative)),
                TaskIcon::Test,
            )
            .one_shot()
        }));
        groups.push(Group {
            title: "Tests".into(),
            detail: ".NET".into(),
            kind: ProjectKind::Tests,
            tasks,
            incidental: false,
            main: false,
            dir: String::new(),
        });
    }
    groups
}

/// ` Foo.slnx` when the root has exactly one solution, which `dotnet test` needs
/// when there are several projects.
fn solution_arg(root: &Path) -> String {
    let solutions: Vec<String> = fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".sln") || name.ends_with(".slnx"))
        .collect();
    match solutions.as_slice() {
        [solution] => format!(" {}", quote(solution)),
        _ => String::new(),
    }
}

/// EF Core's commands for each `DbContext`: the project it's in, and the app
/// that starts it, which has `Microsoft.EntityFrameworkCore.Design`.
fn ef_groups(root: &Path, projects: &[CsProj], apps: &[(&CsProj, ProjectKind)]) -> Vec<Group> {
    let mut groups = Vec::new();
    let contexts: Vec<(&CsProj, Vec<String>)> = projects
        .iter()
        .filter(|project| project.uses_ef() && !project.test)
        .map(|project| (project, project_contexts(project)))
        .filter(|(_, contexts)| !contexts.is_empty())
        .collect();
    if contexts.is_empty() {
        return groups;
    }
    let tool = ef_tool_prefix(root);
    // Every context's update, one after the other, stopping at the first that fails.
    let mut updates = Vec::new();
    for (project, names) in &contexts {
        let project_path = relative(root, &project.path);
        let startup = startup_project(project, apps);
        let mut target = format!("--project {}", quote(&relative(root, &project.path)));
        if startup.path != project.path {
            target.push_str(&format!(
                " --startup-project {}",
                quote(&relative(root, &startup.path))
            ));
        }
        for name in names {
            let context = if names.len() > 1 {
                format!(" --context {name}")
            } else {
                String::new()
            };
            let id = format!("ef:{project_path}:{name}");
            updates.push(format!("dotnet ef database update {target}{context}"));
            let task = |action: &str, label: &str, command: &str, icon| {
                RunTask::new(
                    format!("{id}:{action}"),
                    name,
                    label,
                    with_ef_tool(tool, &format!("dotnet ef {command} {target}{context}")),
                    icon,
                )
                .one_shot()
            };
            let mut add = task(
                "add",
                "Add Migration…",
                "migrations add",
                TaskIcon::Migration,
            )
            .finish();
            add.command.push(' ');
            groups.push(Group {
                title: name.clone(),
                detail: format!("EF Core · {}", project.name),
                kind: ProjectKind::Database,
                tasks: vec![
                    task(
                        "update",
                        "Update Database",
                        "database update",
                        TaskIcon::Database,
                    ),
                    add,
                    task(
                        "remove",
                        "Remove Last Migration",
                        "migrations remove",
                        TaskIcon::Migration,
                    ),
                    task(
                        "list",
                        "List Migrations",
                        "migrations list",
                        TaskIcon::Migration,
                    ),
                ],
                incidental: is_incidental(&project_path),
                main: true,
                dir: parent_dir(&project_path).to_string(),
            });
        }
    }
    if updates.len() > 1 {
        groups.insert(
            0,
            Group {
                title: "All databases".to_string(),
                detail: format!("EF Core · {} contexts", updates.len()),
                kind: ProjectKind::Database,
                tasks: vec![
                    RunTask::new(
                        "ef:all:update",
                        "All databases",
                        "Update All Databases",
                        with_ef_tool(tool, &updates.iter().skip(1).fold(updates[0].clone(), |all, next| then(&all, next))),
                        TaskIcon::Database,
                    )
                    .one_shot(),
                ],
                incidental: contexts
                    .iter()
                    .all(|(project, _)| is_incidental(&relative(root, &project.path))),
                main: true,
                dir: String::new(),
            },
        );
    }
    groups
}

/// The app that runs `project`'s `DbContext`: one that references it and has
/// the design package, else one that references it, else one with the
/// design package, else the project itself.
fn startup_project<'a>(project: &'a CsProj, apps: &[(&'a CsProj, ProjectKind)]) -> &'a CsProj {
    let references =
        |app: &CsProj| app.path == project.path || app.references.contains(&project.path);
    let apps: Vec<&CsProj> = apps.iter().map(|(app, _)| *app).collect();
    apps.iter()
        .find(|app| references(app) && app.has_ef_design())
        .or_else(|| apps.iter().find(|app| references(app)))
        .or_else(|| apps.iter().find(|app| app.has_ef_design()))
        .copied()
        .unwrap_or(project)
}

/// Gets `dotnet ef` first, from the folder's tool manifest or else globally.
/// What gets `dotnet ef` first: the tool manifest's restore, or a global
/// install, or nothing when it is already there.
fn ef_tool_prefix(root: &Path) -> Option<&'static str> {
    let manifest = fs::read_to_string(root.join(".config/dotnet-tools.json")).unwrap_or_default();
    if manifest.contains("dotnet-ef") {
        return Some("dotnet tool restore");
    }
    let installed = std::env::home_dir().is_some_and(|home| {
        home.join(".dotnet/tools/dotnet-ef").exists()
            || home.join(".dotnet/tools/dotnet-ef.exe").exists()
    }) || find_executable("dotnet-ef", &[]).is_some();
    (!installed).then_some("dotnet tool install --global dotnet-ef")
}

fn with_ef_tool(tool: Option<&str>, command: &str) -> String {
    match tool {
        Some(tool) => then(tool, command),
        None => command.to_string(),
    }
}

// Rust

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
    workspace_root: PathBuf,
    #[serde(default)]
    workspace_members: Vec<String>,
    /// Cargo 1.71 and later.
    #[serde(default)]
    workspace_default_members: Vec<String>,
}

#[derive(Deserialize)]
struct Package {
    #[serde(default)]
    id: String,
    name: String,
    manifest_path: PathBuf,
    targets: Vec<Target>,
    #[serde(default)]
    dependencies: Vec<Dependency>,
    #[serde(default)]
    default_run: Option<String>,
}

#[derive(Deserialize)]
struct Dependency {
    /// Set for a dependency taken from a folder.
    #[serde(default)]
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

fn cargo() -> Option<PathBuf> {
    let home = std::env::home_dir().map(|home| home.join(".cargo/bin"));
    find_executable("cargo", &home.into_iter().collect::<Vec<_>>())
}

fn cargo_metadata(dir: &Path) -> Option<Metadata> {
    let mut command = Command::new(cargo()?);
    // A GUI program on Windows would flash a console window without this.
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(0x0800_0000);
    }
    let output = command
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--offline",
        ])
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

fn has_cargo_subcommand(name: &str) -> bool {
    let home = std::env::home_dir().map(|home| home.join(".cargo/bin"));
    find_executable(
        &format!("cargo-{name}"),
        &home.into_iter().collect::<Vec<_>>(),
    )
    .is_some()
}

fn cargo_groups(root: &Path, dirs: &[PathBuf]) -> Vec<Group> {
    let mut covered: HashSet<PathBuf> = HashSet::new();
    let watch = has_cargo_subcommand("watch");
    let mut workspaces = Vec::new();
    for dir in dirs {
        if covered.contains(dir) {
            continue;
        }
        let Some(metadata) = cargo_metadata(dir) else {
            continue;
        };
        covered.extend(
            metadata
                .packages
                .iter()
                .filter_map(|package| package.manifest_path.parent().map(Path::to_path_buf)),
        );
        covered.insert(metadata.workspace_root.clone());
        workspaces.push(metadata);
    }
    let libraries = used_as_libraries(root, &workspaces);
    workspaces
        .iter()
        .flat_map(|metadata| rust_workspace(root, metadata, watch, &libraries))
        .collect()
}

/// The folders of packages another package builds on. A binary such a
/// package also has is a tool of the library, like a key generator. Samples
/// and fuzz targets build on the app itself, so they don't count.
fn used_as_libraries(root: &Path, workspaces: &[Metadata]) -> HashSet<PathBuf> {
    let mut used = HashSet::new();
    for metadata in workspaces {
        if is_incidental(&relative(root, &metadata.workspace_root)) {
            continue;
        }
        for package in &metadata.packages {
            let own = package.manifest_path.parent();
            for path in package.dependencies.iter().filter_map(|dep| dep.path.as_deref()) {
                if Some(path) != own {
                    used.insert(path.to_path_buf());
                }
            }
        }
    }
    used
}

/// Whether the package's binaries are what its workspace is for: named by
/// `default-members` when the workspace picks some of its members, and
/// otherwise any package nothing else builds on.
fn is_main_package(metadata: &Metadata, package: &Package, libraries: &HashSet<PathBuf>) -> bool {
    let picked = !metadata.workspace_default_members.is_empty()
        && metadata.workspace_default_members.len() < metadata.workspace_members.len();
    if picked {
        return metadata.workspace_default_members.contains(&package.id);
    }
    package
        .manifest_path
        .parent()
        .is_none_or(|dir| !libraries.contains(dir))
}

fn rust_workspace(
    root: &Path,
    metadata: &Metadata,
    watch: bool,
    libraries: &HashSet<PathBuf>,
) -> Vec<Group> {
    let workspace = &metadata.workspace_root;
    let single_package = metadata.packages.len() == 1;
    let folder_name = workspace
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let incidental = is_incidental(&relative(root, workspace));
    let mut packages: Vec<&Package> = metadata.packages.iter().collect();
    // The package named like the folder, or at its root, is usually the app.
    packages.sort_by_key(|package| {
        let at_root = package.manifest_path.parent() == Some(workspace.as_path());
        (
            !(package.name == folder_name || at_root),
            package.name.clone(),
        )
    });
    let mut groups = Vec::new();
    let mut examples = Vec::new();
    for package in &packages {
        let bins: Vec<&Target> = package
            .targets
            .iter()
            .filter(|target| target.kind.iter().any(|kind| kind == "bin"))
            .collect();
        let is_main = is_main_package(metadata, package, libraries);
        let default_run = package.default_run.as_deref();
        let package_dir = folder(relative(
            root,
            package.manifest_path.parent().unwrap_or(workspace),
        ));
        for bin in &bins {
            let mut args = String::new();
            if !single_package {
                args.push_str(&format!(" -p {}", package.name));
            }
            if bins.len() > 1 {
                args.push_str(&format!(" --bin {}", bin.name));
            }
            let id = format!(
                "cargo:{}:{}:{}",
                relative(root, workspace),
                package.name,
                bin.name
            );
            let mut tasks = vec![
                RunTask::new(
                    format!("{id}:run"),
                    &bin.name,
                    "Run",
                    in_dir(root, workspace, format!("cargo run{args}")),
                    TaskIcon::Run,
                ),
                RunTask::new(
                    format!("{id}:release"),
                    &bin.name,
                    "Run Release",
                    in_dir(root, workspace, format!("cargo run --release{args}")),
                    TaskIcon::Release,
                ),
            ];
            if watch {
                tasks.push(RunTask::new(
                    format!("{id}:watch"),
                    &bin.name,
                    "Watch",
                    in_dir(root, workspace, format!("cargo watch -x 'run{args}'")),
                    TaskIcon::Watch,
                ));
            }
            groups.push(Group {
                title: bin.name.clone(),
                detail: if bin.name == package.name {
                    "Rust".into()
                } else {
                    format!("Rust · {}", package.name)
                },
                kind: ProjectKind::Rust,
                tasks,
                incidental,
                main: is_main
                    && default_run.is_none_or(|default| default == bin.name.as_str()),
                dir: package_dir.clone(),
            });
        }
        for example in package
            .targets
            .iter()
            .filter(|target| target.kind.iter().any(|kind| kind == "example"))
        {
            let package_arg = if single_package {
                String::new()
            } else {
                format!(" -p {}", package.name)
            };
            examples.push(RunTask::new(
                format!("cargo-example:{}:{}", package.name, example.name),
                &example.name,
                &example.name,
                in_dir(
                    root,
                    workspace,
                    format!("cargo run{package_arg} --example {}", example.name),
                ),
                TaskIcon::Run,
            ));
        }
    }
    if !examples.is_empty() {
        examples.truncate(20);
        groups.push(Group {
            title: "Examples".into(),
            detail: "Rust".into(),
            kind: ProjectKind::Rust,
            tasks: examples,
            incidental: true,
            main: false,
            dir: folder(relative(root, workspace)),
        });
    }
    let all = if single_package { "" } else { " --workspace" };
    let id = format!("cargo-tools:{}", relative(root, workspace));
    groups.push(Group {
        title: if single_package {
            packages
                .first()
                .map_or(folder_name.clone(), |p| p.name.clone())
        } else {
            folder_name
        },
        detail: "Cargo".into(),
        kind: ProjectKind::Tools,
        incidental,
        main: false,
        dir: folder(relative(root, workspace)),
        tasks: vec![
            RunTask::new(
                format!("{id}:test"),
                "Tests",
                "Test",
                in_dir(root, workspace, format!("cargo test{all}")),
                TaskIcon::Test,
            )
            .one_shot(),
            RunTask::new(
                format!("{id}:clippy"),
                "Clippy",
                "Clippy",
                in_dir(root, workspace, format!("cargo clippy{all} --all-targets")),
                TaskIcon::Lint,
            )
            .one_shot(),
            RunTask::new(
                format!("{id}:build"),
                "Build",
                "Build Release",
                in_dir(root, workspace, format!("cargo build --release{all}")),
                TaskIcon::Build,
            )
            .one_shot(),
        ],
    });
    groups
}

// Node

/// The scripts worth running, the likeliest first. Others follow.
const SCRIPT_ORDER: [&str; 9] = [
    "dev",
    "start",
    "serve",
    "watch",
    "preview",
    "build",
    "test",
    "lint",
    "storybook",
];

fn package_manager(root: &Path, dir: &Path) -> &'static str {
    let mut current = Some(dir);
    while let Some(dir) = current {
        if let Some(manager) = declared_manager(dir) {
            return manager;
        }
        if dir.join("pnpm-lock.yaml").exists() {
            return "pnpm";
        }
        if dir.join("yarn.lock").exists() {
            return "yarn";
        }
        if dir.join("bun.lockb").exists() || dir.join("bun.lock").exists() {
            return "bun";
        }
        if dir == root {
            break;
        }
        current = dir.parent();
    }
    "npm"
}

/// `packageManager` is Corepack's pin, like `pnpm@9.15.0`. It wins over a lockfile.
fn declared_manager(dir: &Path) -> Option<&'static str> {
    let text = fs::read_to_string(dir.join("package.json")).ok()?;
    let package: serde_json::Value = serde_json::from_str(&text).ok()?;
    let field = package.get("packageManager")?.as_str()?;
    match field.split('@').next().unwrap_or(field).trim() {
        "pnpm" => Some("pnpm"),
        "yarn" => Some("yarn"),
        "bun" => Some("bun"),
        "npm" => Some("npm"),
        _ => None,
    }
}

/// A local binary. `--no` keeps npm from fetching a package that is not installed.
fn exec_command(manager: &str, args: &str) -> String {
    match manager {
        "pnpm" => format!("pnpm exec {args}"),
        "yarn" => format!("yarn exec {args}"),
        "bun" => format!("bunx {args}"),
        _ => format!("npx --no {args}"),
    }
}

/// Where a dev server listens by default, from what the script starts.
fn dev_server_url(script: &str) -> Option<String> {
    let port = if script.contains("vite") {
        5173
    } else if script.contains("astro") {
        4321
    } else if script.contains("ng serve") {
        4200
    } else if script.contains("next") || script.contains("nuxt") || script.contains("react-scripts")
    {
        3000
    } else {
        return None;
    };
    Some(format!("http://localhost:{port}"))
}

/// npm runs these by itself, around installs or around another script, like
/// `postinstall` or `prebuild`.
fn is_lifecycle_script(script: &str, scripts: &serde_json::Map<String, serde_json::Value>) -> bool {
    const LIFECYCLE: [&str; 6] = [
        "preinstall",
        "install",
        "postinstall",
        "prepare",
        "prepublishOnly",
        "prepack",
    ];
    LIFECYCLE.contains(&script)
        || ["pre", "post"].iter().any(|prefix| {
            script
                .strip_prefix(prefix)
                .is_some_and(|rest| scripts.contains_key(rest))
        })
}

fn node_groups(root: &Path, dirs: &[PathBuf]) -> Vec<Group> {
    let mut groups = Vec::new();
    for dir in dirs {
        let Ok(text) = fs::read_to_string(dir.join("package.json")) else {
            continue;
        };
        let Ok(package) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let scripts = package
            .get("scripts")
            .and_then(|scripts| scripts.as_object())
            .cloned()
            .unwrap_or_default();
        let manager = package_manager(root, dir);
        let name = package
            .get("name")
            .and_then(|name| name.as_str())
            .map(String::from)
            .unwrap_or_else(|| relative(root, dir));
        let place = relative(root, dir);
        let mut names: Vec<&String> = scripts
            .keys()
            .filter(|script| !is_lifecycle_script(script, &scripts))
            .collect();
        names.sort_by_key(|script| {
            SCRIPT_ORDER
                .iter()
                .position(|known| known == script)
                .unwrap_or(SCRIPT_ORDER.len())
        });
        let mut tasks: Vec<RunTask> = names
            .into_iter()
            .take(12)
            .map(|script| {
                let body = scripts[script].as_str().unwrap_or_default();
                let command = match manager {
                    "npm" if script == "start" || script == "test" => format!("npm {script}"),
                    "npm" | "bun" => format!("{manager} run {script}"),
                    _ => format!("{manager} {script}"),
                };
                let one_shot = matches!(script.as_str(), "build" | "test" | "lint")
                    || script.starts_with("build:")
                    || script.starts_with("lint")
                    || script.starts_with("format");
                let icon = match script.as_str() {
                    "dev" | "watch" => TaskIcon::Watch,
                    "test" => TaskIcon::Test,
                    "lint" => TaskIcon::Lint,
                    "build" => TaskIcon::Build,
                    _ => TaskIcon::Run,
                };
                let mut task = RunTask::new(
                    format!("npm:{place}:{script}"),
                    &name,
                    script,
                    in_dir(root, dir, command),
                    icon,
                )
                .url(dev_server_url(body));
                task.one_shot = one_shot;
                task
            })
            .collect();
        let script_names: HashSet<&str> = scripts.keys().map(String::as_str).collect();
        for bin in package_bins(&package) {
            if script_names.contains(bin.as_str()) {
                continue;
            }
            tasks.push(RunTask::new(
                format!("npm:{place}:bin:{bin}"),
                &name,
                &bin,
                in_dir(root, dir, exec_command(manager, &quote(&bin))),
                TaskIcon::Run,
            ));
        }
        let has_app_script = script_names.contains("dev") || script_names.contains("start");
        if !has_app_script && let Some((tool, args, port)) = inferred_dev(&package) {
            tasks.push(
                RunTask::new(
                    format!("npm:{place}:inferred:{tool}"),
                    &name,
                    "Dev",
                    in_dir(root, dir, exec_command(manager, args)),
                    TaskIcon::Watch,
                )
                .url(Some(format!("http://localhost:{port}"))),
            );
        }
        if tasks.is_empty() {
            continue;
        }
        // A package with only build or publish scripts helps the app beside it.
        let main = tasks
            .iter()
            .any(|task| matches!(task.label.as_str(), "dev" | "start" | "Dev"));
        groups.push(Group {
            title: name,
            detail: format!("Node · {manager}"),
            kind: ProjectKind::Node,
            tasks,
            incidental: is_incidental(&place),
            main,
            dir: folder(place),
        });
    }
    groups
}

/// The package's own `bin` names. A string `bin` uses the package name.
fn package_bins(package: &serde_json::Value) -> Vec<String> {
    match package.get("bin") {
        Some(serde_json::Value::String(_)) => package
            .get("name")
            .and_then(|name| name.as_str())
            .map(str::to_string)
            .into_iter()
            .collect(),
        Some(serde_json::Value::Object(map)) => {
            let mut names: Vec<String> = map.keys().cloned().collect();
            names.sort();
            names
        }
        _ => Vec::new(),
    }
}

/// One dev command when the package never declared `dev` or `start`.
fn inferred_dev(package: &serde_json::Value) -> Option<(&'static str, &'static str, u16)> {
    let has = |name: &str| {
        ["dependencies", "devDependencies"].iter().any(|key| {
            package
                .get(*key)
                .and_then(|deps| deps.as_object())
                .is_some_and(|deps| deps.contains_key(name))
        })
    };
    if has("next") {
        Some(("next", "next dev", 3000))
    } else if has("vite") {
        Some(("vite", "vite", 5173))
    } else if has("astro") {
        Some(("astro", "astro dev", 4321))
    } else {
        None
    }
}

/// Packages named by a workspace manifest, including ones past the walk's depth.
fn include_workspaces(root: &Path, node_dirs: &mut Vec<PathBuf>) {
    let mut bases = vec![root.to_path_buf()];
    bases.extend(node_dirs.iter().cloned());
    let mut extra = Vec::new();
    for dir in bases {
        if let Ok(text) = fs::read_to_string(dir.join("pnpm-workspace.yaml")) {
            extra.extend(expand_patterns(&dir, &yaml_packages(&text)));
        }
        if let Ok(text) = fs::read_to_string(dir.join("package.json"))
            && let Ok(package) = serde_json::from_str::<serde_json::Value>(&text)
        {
            extra.extend(expand_patterns(&dir, &npm_workspaces(&package)));
        }
    }
    for dir in extra {
        if dir.join("package.json").is_file() && !node_dirs.contains(&dir) {
            node_dirs.push(dir);
        }
    }
    node_dirs.sort();
}

fn npm_workspaces(package: &serde_json::Value) -> Vec<String> {
    match package.get("workspaces") {
        Some(serde_json::Value::Array(items)) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_string))
            .collect(),
        Some(serde_json::Value::Object(map)) => map
            .get("packages")
            .and_then(|packages| packages.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn yaml_packages(text: &str) -> Vec<String> {
    let mut in_packages = false;
    let mut patterns = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if !in_packages {
            if trimmed == "packages:" {
                in_packages = true;
            }
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ") {
            patterns.push(unquote(item.trim()));
        } else if !line.starts_with([' ', '\t']) {
            break;
        }
    }
    patterns
}

fn unquote(text: &str) -> String {
    text.trim_matches(['"', '\'']).to_string()
}

fn expand_patterns(base: &Path, patterns: &[String]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for pattern in patterns {
        let parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
        expand_parts(base, &parts, &mut out, 0);
    }
    out
}

fn expand_parts(dir: &Path, parts: &[&str], out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    if parts.is_empty() {
        out.push(dir.to_path_buf());
        return;
    }
    match parts[0] {
        "**" if parts.len() == 1 => collect_dirs(dir, out, depth),
        "**" => {
            expand_parts(dir, &parts[1..], out, depth);
            for child in child_dirs(dir) {
                expand_parts(&child, parts, out, depth + 1);
            }
        }
        "*" => {
            for child in child_dirs(dir) {
                expand_parts(&child, &parts[1..], out, depth + 1);
            }
        }
        name => expand_parts(&dir.join(name), &parts[1..], out, depth + 1),
    }
}

fn collect_dirs(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    out.push(dir.to_path_buf());
    for child in child_dirs(dir) {
        collect_dirs(&child, out, depth + 1);
    }
}

fn child_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || SKIPPED_DIRS.contains(&name.as_str()) {
            continue;
        }
        if entry.path().is_dir() {
            dirs.push(entry.path());
        }
    }
    dirs.sort();
    dirs
}

fn deno_groups(root: &Path, files: &[PathBuf]) -> Vec<Group> {
    let mut groups = Vec::new();
    for file in files {
        let Ok(text) = fs::read_to_string(file) else {
            continue;
        };
        let Some(tasks_value) = parse_json_lenient(&text)
            .get("tasks")
            .and_then(|tasks| tasks.as_object())
            .cloned()
        else {
            continue;
        };
        let dir = file.parent().unwrap_or(root);
        let place = relative(root, dir);
        let mut names: Vec<&String> = tasks_value.keys().collect();
        names.sort_by_key(|task| {
            SCRIPT_ORDER
                .iter()
                .position(|known| known == task)
                .unwrap_or(SCRIPT_ORDER.len())
        });
        let title = if place == "." {
            dir.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Deno".into())
        } else {
            place.clone()
        };
        let tasks: Vec<RunTask> = names
            .into_iter()
            .take(12)
            .map(|task| {
                let body = tasks_value[task].as_str().unwrap_or_default();
                let one_shot = matches!(task.as_str(), "build" | "test" | "lint");
                let icon = match task.as_str() {
                    "dev" | "watch" => TaskIcon::Watch,
                    "test" => TaskIcon::Test,
                    "lint" => TaskIcon::Lint,
                    "build" => TaskIcon::Build,
                    _ => TaskIcon::Run,
                };
                let mut item = RunTask::new(
                    format!("deno:{place}:{task}"),
                    &title,
                    task,
                    in_dir(root, dir, format!("deno task {task}")),
                    icon,
                )
                .url(dev_server_url(body));
                item.one_shot = one_shot;
                item
            })
            .collect();
        if tasks.is_empty() {
            continue;
        }
        groups.push(Group {
            title,
            detail: "Deno".into(),
            kind: ProjectKind::Node,
            main: tasks
                .iter()
                .any(|task| matches!(task.label.as_str(), "dev" | "start")),
            tasks,
            incidental: is_incidental(&place),
            dir: folder(place),
        });
    }
    groups
}

fn parse_json_lenient(text: &str) -> serde_json::Value {
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&strip_json_comments(text)))
        .unwrap_or(serde_json::Value::Null)
}

/// `deno.jsonc` is JSON with comments. Strings keep their text.
fn strip_json_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    let mut escaped = false;
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'/') {
            chars.next();
            for next in chars.by_ref() {
                if next == '\n' {
                    out.push('\n');
                    break;
                }
            }
            continue;
        }
        if ch == '/' && chars.peek() == Some(&'*') {
            chars.next();
            while let Some(next) = chars.next() {
                if next == '*' && chars.peek() == Some(&'/') {
                    chars.next();
                    break;
                }
            }
            continue;
        }
        out.push(ch);
    }
    out
}

// Go

fn has_main_package(dir: &Path) -> bool {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_name().to_string_lossy().ends_with(".go"))
        .any(|entry| {
            fs::read_to_string(entry.path())
                .is_ok_and(|text| text.lines().any(|line| line.trim() == "package main"))
        })
}

fn go_groups(root: &Path, dirs: &[PathBuf]) -> Vec<Group> {
    let mut groups = Vec::new();
    for dir in dirs {
        let mut mains = Vec::new();
        if has_main_package(dir) {
            mains.push((
                ".".to_string(),
                dir.file_name().map_or_else(
                    || "main".to_string(),
                    |name| name.to_string_lossy().into_owned(),
                ),
            ));
        }
        for entry in fs::read_dir(dir.join("cmd"))
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.path().is_dir() && has_main_package(&entry.path()) {
                let name = entry.file_name().to_string_lossy().into_owned();
                mains.push((format!("./cmd/{name}"), name));
            }
        }
        let module = relative(root, dir);
        let mut tasks: Vec<RunTask> = mains
            .into_iter()
            .map(|(package, name)| {
                RunTask::new(
                    format!("go:{module}:{package}"),
                    &name,
                    &format!("Run {name}"),
                    in_dir(root, dir, format!("go run {package}")),
                    TaskIcon::Run,
                )
            })
            .collect();
        tasks.push(
            RunTask::new(
                format!("go:{module}:test"),
                "Tests",
                "Test",
                in_dir(root, dir, "go test ./...".into()),
                TaskIcon::Test,
            )
            .one_shot(),
        );
        groups.push(Group {
            incidental: is_incidental(&module),
            main: true,
            dir: folder(relative(root, dir)),
            title: if module == "." {
                dir.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default()
            } else {
                module
            },
            detail: "Go".into(),
            kind: ProjectKind::Go,
            tasks,
        });
    }
    groups
}

// Docker Compose

fn compose_group(root: &Path, file: &Path) -> Group {
    let name = relative(root, file);
    Group {
        title: "Docker Compose".into(),
        dir: parent_dir(&name).to_string(),
        detail: name,
        kind: ProjectKind::Compose,
        incidental: false,
        main: true,
        tasks: vec![
            RunTask::new(
                "compose:up",
                "Compose",
                "Up",
                "docker compose up".into(),
                TaskIcon::Container,
            ),
            RunTask::new(
                "compose:down",
                "Compose",
                "Down",
                "docker compose down".into(),
                TaskIcon::Container,
            )
            .one_shot(),
        ],
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};

    use super::{POWERSHELL, quote, then, 
        CsProj, ProjectKind, db_contexts, default_task, detect, in_dir, is_file_based_app,
    };

    #[test]
    fn web_project_is_parsed() {
        let text = r#"<Project Sdk="Microsoft.NET.Sdk.Web">
  <PropertyGroup>
    <TargetFramework>net10.0</TargetFramework>
  </PropertyGroup>
  <ItemGroup>
    <PackageReference Include="Microsoft.EntityFrameworkCore.Design" Version="10.0.0" />
    <ProjectReference Include="..\Shop.Data\Shop.Data.csproj" />
  </ItemGroup>
</Project>"#;
        let project = CsProj::parse(Path::new("/r/src/Shop.Web/Shop.Web.csproj"), text);
        assert_eq!(project.name, "Shop.Web");
        assert_eq!(project.kind(), Some(ProjectKind::Web));
        assert_eq!(project.framework(), (Some("net10.0"), false));
        assert!(project.has_ef_design());
        assert_eq!(
            project.references,
            vec![PathBuf::from("/r/src/Shop.Data/Shop.Data.csproj")]
        );
    }

    #[test]
    fn kinds_of_projects() {
        let kind = |text: &str| CsProj::parse(Path::new("/a/A.csproj"), text).kind();
        assert_eq!(
            kind(r#"<Project Sdk="Microsoft.NET.Sdk"><OutputType>Exe</OutputType></Project>"#),
            Some(ProjectKind::Console)
        );
        assert_eq!(
            kind(
                r#"<Project Sdk="Microsoft.NET.Sdk"><OutputType>WinExe</OutputType><UseWPF>true</UseWPF></Project>"#
            ),
            Some(ProjectKind::Desktop)
        );
        assert_eq!(
            kind(
                r#"<Project Sdk="Microsoft.NET.Sdk"><Sdk Name="Aspire.AppHost.Sdk" /><OutputType>Exe</OutputType></Project>"#
            ),
            Some(ProjectKind::Aspire)
        );
        assert_eq!(
            kind(
                r#"<Project Sdk="Microsoft.NET.Sdk"><OutputType>Exe</OutputType><PackageReference Include="xunit.v3" /></Project>"#
            ),
            None
        );
        assert_eq!(kind(r#"<Project Sdk="Microsoft.NET.Sdk"></Project>"#), None);
    }

    #[test]
    fn newest_framework_is_run() {
        let project = CsProj::parse(
            Path::new("/a/A.csproj"),
            "<Project><TargetFrameworks>net8.0;net10.0;net9.0</TargetFrameworks></Project>",
        );
        assert_eq!(project.framework(), (Some("net10.0"), true));
    }

    #[test]
    fn db_contexts_are_found() {
        let text = "public class ShopDb(DbContextOptions<ShopDb> options) : DbContext(options)\n\
                    public sealed class Auth : IdentityDbContext<User>\n\
                    class Factory : IDesignTimeDbContextFactory<ShopDb>\n\
                    public abstract class Base : DbContext";
        assert_eq!(db_contexts(text), vec!["ShopDb", "Auth"]);
    }

    #[test]
    fn two_contexts_get_one_task_that_updates_both() {
        let root = temp_root("ef-two-contexts");
        fs::write(
            root.join("Site.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"><TargetFramework>net10.0</TargetFramework>
<PackageReference Include="Microsoft.EntityFrameworkCore.Design" /></Project>"#,
        )
        .unwrap();
        fs::write(
            root.join("Data.cs"),
            "public class AccountsDb(DbContextOptions<AccountsDb> o) : DbContext(o) { }\n\
             public class SyncDb(DbContextOptions<SyncDb> o) : DbContext(o) { }",
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        let databases: Vec<&crate::Group> = groups
            .iter()
            .filter(|group| group.kind == ProjectKind::Database)
            .collect();
        let titles: Vec<&str> = databases.iter().map(|group| group.title.as_str()).collect();
        assert_eq!(titles, ["All databases", "AccountsDb", "SyncDb"]);
        let all = &databases[0].tasks[0];
        assert_eq!(all.label, "Update All Databases");
        assert!(all.one_shot);
        assert!(all.command.contains(&then(
            "dotnet ef database update --project Site.csproj --context AccountsDb",
            "dotnet ef database update --project Site.csproj --context SyncDb"
        )));
    }

    #[test]
    fn file_based_apps_are_recognized() {
        assert!(is_file_based_app(
            "#!/usr/bin/env dotnet\nConsole.WriteLine();"
        ));
        assert!(is_file_based_app("#:package Humanizer@2.14.1\n"));
        assert!(!is_file_based_app("namespace Foo;\nclass Bar {}"));
    }

    #[test]
    fn commands_in_subfolders_keep_the_shell_in_the_root() {
        let root = Path::new("/r");
        assert_eq!(in_dir(root, root, "npm run dev".into()), "npm run dev");
        let expected = if POWERSHELL {
            "Push-Location -LiteralPath 'my web'; try { npm run dev } finally { Pop-Location }"
        } else {
            "(cd 'my web' && npm run dev)"
        };
        assert_eq!(
            in_dir(root, Path::new("/r/my web"), "npm run dev".into()),
            expected
        );
        assert_eq!(quote("it's"), if POWERSHELL { "'it''s'" } else { r"'it'\''s'" });
        assert_eq!(then("a", "b"), if POWERSHELL { "a; if ($?) { b }" } else { "a && b" });
    }

    #[test]
    fn dotnet_solution_is_detected_end_to_end() {
        let root = std::env::temp_dir().join(format!("edit-runner-{}", std::process::id()));
        _ = fs::remove_dir_all(&root);
        let web = root.join("src/Shop.Web");
        let data = root.join("src/Shop.Data");
        fs::create_dir_all(web.join("Properties")).unwrap();
        fs::create_dir_all(&data).unwrap();
        fs::write(
            web.join("Shop.Web.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk.Web"><TargetFramework>net10.0</TargetFramework>
<PackageReference Include="Microsoft.EntityFrameworkCore.Design" />
<ProjectReference Include="..\Shop.Data\Shop.Data.csproj" /></Project>"#,
        )
        .unwrap();
        fs::write(
            web.join("Properties/launchSettings.json"),
            r#"{"profiles":{"http":{"commandName":"Project","applicationUrl":"http://localhost:5080;https://localhost:7080"}}}"#,
        )
        .unwrap();
        fs::write(
            data.join("Shop.Data.csproj"),
            r#"<Project Sdk="Microsoft.NET.Sdk"><TargetFramework>net10.0</TargetFramework>
<PackageReference Include="Microsoft.EntityFrameworkCore.SqlServer" /></Project>"#,
        )
        .unwrap();
        fs::write(
            data.join("ShopDb.cs"),
            "public class ShopDb(DbContextOptions<ShopDb> o) : DbContext(o) { }",
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        let web = &groups[0];
        assert_eq!(web.title, "Shop.Web");
        assert_eq!(web.detail, "net10.0 · Web");
        let watch = default_task(&groups).unwrap();
        assert_eq!(
            watch.command,
            "dotnet watch --project src/Shop.Web/Shop.Web.csproj"
        );
        assert_eq!(watch.url.as_deref(), Some("http://localhost:5080"));

        let database = groups
            .iter()
            .find(|group| group.kind == ProjectKind::Database)
            .unwrap();
        assert!(database.tasks[0].command.contains(
            "dotnet ef database update --project src/Shop.Data/Shop.Data.csproj \
             --startup-project src/Shop.Web/Shop.Web.csproj"
        ));
        assert!(database.tasks[0].one_shot);
        assert!(database.tasks[1].finish);
    }

    fn temp_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("edit-runner-{}-{name}", std::process::id()));
        _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn node_scripts_follow_package_manager_before_the_lockfile() {
        let root = temp_root("node-scripts");
        fs::write(root.join("yarn.lock"), "").unwrap();
        fs::write(
            root.join("package.json"),
            r#"{"name":"shop","packageManager":"pnpm@9.15.0","scripts":{"dev":"vite","predev":"echo hi","build":"vite build"},"devDependencies":{"vite":"6.0.0"}}"#,
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].title, "shop");
        assert_eq!(groups[0].detail, "Node · pnpm");
        assert_eq!(groups[0].kind, ProjectKind::Node);
        assert_eq!(groups[0].tasks[0].label, "dev");
        assert_eq!(groups[0].tasks[0].command, "pnpm dev");
        assert_eq!(
            groups[0].tasks[0].url.as_deref(),
            Some("http://localhost:5173")
        );
        assert!(!groups[0].tasks[0].one_shot);
        assert!(groups[0].tasks.iter().all(|task| task.label != "predev"));
        assert!(groups[0].tasks.iter().all(|task| task.label != "Dev"));
        let build = groups[0]
            .tasks
            .iter()
            .find(|task| task.label == "build")
            .unwrap();
        assert_eq!(build.command, "pnpm build");
        assert!(build.one_shot);
    }

    #[test]
    fn a_package_bin_runs_through_npx_without_downloading() {
        let root = temp_root("node-bin");
        fs::write(
            root.join("package.json"),
            r#"{"name":"shop-cli","bin":{"shop-cli":"./cli.js"}}"#,
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tasks.len(), 1);
        assert_eq!(groups[0].tasks[0].label, "shop-cli");
        assert_eq!(groups[0].tasks[0].command, "npx --no shop-cli");
    }

    #[test]
    fn a_vite_app_with_no_scripts_gets_one_dev_task() {
        let root = temp_root("node-vite");
        fs::write(
            root.join("package.json"),
            r#"{"name":"web","dependencies":{"react":"19.0.0"},"devDependencies":{"vite":"^6.0.0","eslint":"^9.0.0"}}"#,
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].tasks.len(), 1);
        assert_eq!(groups[0].tasks[0].label, "Dev");
        assert_eq!(groups[0].tasks[0].command, "npx --no vite");
        assert_eq!(
            groups[0].tasks[0].url.as_deref(),
            Some("http://localhost:5173")
        );
        assert!(!groups[0].tasks[0].one_shot);
    }

    #[test]
    fn deno_tasks_are_a_group() {
        let root = temp_root("deno");
        fs::write(
            root.join("deno.jsonc"),
            r#"{
                // local tasks
                "tasks": { "dev": "deno run --watch main.ts", "test": "deno test" }
            }"#,
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].detail, "Deno");
        assert_eq!(groups[0].tasks[0].label, "dev");
        assert_eq!(groups[0].tasks[0].command, "deno task dev");
        let test = groups[0]
            .tasks
            .iter()
            .find(|task| task.label == "test")
            .unwrap();
        assert_eq!(test.command, "deno task test");
        assert!(test.one_shot);
    }

    #[test]
    fn workspace_packages_past_the_walk_are_included() {
        let root = temp_root("workspaces");
        fs::write(
            root.join("package.json"),
            r#"{"private":true,"packageManager":"pnpm@9.15.0","workspaces":["deep/a/b/c/d/shop"]}"#,
        )
        .unwrap();
        fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - \"apps/*\"\n",
        )
        .unwrap();
        let deep = root.join("deep/a/b/c/d/shop");
        fs::create_dir_all(&deep).unwrap();
        fs::write(
            deep.join("package.json"),
            r#"{"name":"shop","scripts":{"start":"node server.js"}}"#,
        )
        .unwrap();
        let app = root.join("apps/web");
        fs::create_dir_all(&app).unwrap();
        fs::write(
            app.join("package.json"),
            r#"{"name":"web","scripts":{"dev":"next dev"}}"#,
        )
        .unwrap();

        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);

        let titles: Vec<_> = groups.iter().map(|group| group.title.as_str()).collect();
        assert!(titles.contains(&"shop"), "{titles:?}");
        assert!(titles.contains(&"web"), "{titles:?}");
        let shop = groups.iter().find(|group| group.title == "shop").unwrap();
        assert_eq!(
            shop.tasks[0].command,
            in_dir(&root, &root.join("deep/a/b/c/d/shop"), "pnpm start".into())
        );
        let web = groups.iter().find(|group| group.title == "web").unwrap();
        assert_eq!(web.tasks[0].command, in_dir(&root, &root.join("apps/web"), "pnpm dev".into()));
    }

    #[test]
    fn the_app_is_main_and_its_helpers_are_not() {
        let root = temp_root("main");
        let package = |dir: &str, scripts: &str| {
            let dir = root.join(dir);
            fs::create_dir_all(&dir).unwrap();
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            fs::write(
                dir.join("package.json"),
                format!(r#"{{"name":"{name}","scripts":{scripts}}}"#),
            )
            .unwrap();
        };
        package("site", r#"{"dev":"vite","build":"vite build"}"#);
        // Only build scripts: a helper of whatever is beside it.
        package("tools", r#"{"icons":"node icons.js"}"#);
        // One project per video, all from one template.
        for video in ["a", "b", "c", "d"] {
            package(
                &format!("videos/{video}"),
                r#"{"dev":"frames preview","render":"frames render"}"#,
            );
        }
        // Sites side by side stay main: each serves a page.
        for app in ["w", "x", "y", "z"] {
            package(&format!("apps/{app}"), r#"{"dev":"next dev"}"#);
        }
        package("samples/demo", r#"{"dev":"vite"}"#);
        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);
        let main: Vec<&str> = groups
            .iter()
            .filter(|group| group.main)
            .map(|group| group.dir.as_str())
            .collect();
        assert_eq!(main, ["apps/w", "apps/x", "apps/y", "apps/z", "site"]);
        // Main first, samples last.
        assert!(groups[..5].iter().all(|group| group.main));
        assert_eq!(groups.last().unwrap().dir, "samples/demo");

        // A folder with no app: what it has is all main.
        let root = temp_root("no-app");
        fs::write(
            root.join("package.json"),
            r#"{"name":"lib","scripts":{"build":"tsc","test":"vitest"}}"#,
        )
        .unwrap();
        let groups = detect(&root);
        _ = fs::remove_dir_all(&root);
        assert!(groups[0].main);
        assert_eq!(groups[0].dir, "");
    }

    #[test]
    fn a_workspace_s_main_packages_are_its_default_members_or_what_nothing_builds_on() {
        use super::{Dependency, Metadata, Package, is_main_package, used_as_libraries};
        let package = |id: &str, dir: &str, deps: &[&str]| Package {
            id: id.into(),
            name: id.into(),
            manifest_path: PathBuf::from(dir).join("Cargo.toml"),
            targets: Vec::new(),
            dependencies: deps
                .iter()
                .map(|path| Dependency {
                    path: Some(PathBuf::from(path)),
                })
                .collect(),
            default_run: None,
        };
        let workspace = |dir: &str, packages: Vec<Package>, default: &[&str]| Metadata {
            workspace_root: PathBuf::from(dir),
            workspace_members: packages.iter().map(|package| package.id.clone()).collect(),
            workspace_default_members: default.iter().map(|id| id.to_string()).collect(),
            packages,
        };
        let workspaces = [
            workspace("/r/gui", vec![package("gui", "/r/gui/app", &["/r/shared/license"])], &["gui"]),
            workspace("/r/shared/license", vec![package("license", "/r/shared/license", &[])], &["license"]),
            workspace(
                "/r/terminal",
                vec![
                    package("edit", "/r/terminal/crates/edit", &[]),
                    package("gen", "/r/terminal/crates/gen", &[]),
                ],
                &["edit"],
            ),
            // A fuzz target builds on the app, which stays the app.
            workspace("/r/terminal/fuzz", vec![package("fuzz", "/r/terminal/fuzz", &["/r/gui/app"])], &["fuzz"]),
        ];
        let libraries = used_as_libraries(Path::new("/r"), &workspaces);
        let main = |workspace: usize, package: usize| {
            let metadata = &workspaces[workspace];
            is_main_package(metadata, &metadata.packages[package], &libraries)
        };
        assert!(main(0, 0));
        assert!(!main(1, 0));
        assert!(main(2, 0));
        assert!(!main(2, 1));
    }

    #[test]
    fn detect_json_uses_the_host_shape() {
        let root = temp_root("json");
        fs::write(
            root.join("package.json"),
            r#"{"name":"shop","scripts":{"dev":"vite"}}"#,
        )
        .unwrap();
        let report = super::report(&root);
        _ = fs::remove_dir_all(&root);
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["default"], "npm:.:dev");
        assert_eq!(value["groups"][0]["kind"], "node");
        assert_eq!(value["groups"][0]["tasks"][0]["oneShot"], false);
        assert_eq!(value["groups"][0]["tasks"][0]["icon"], "watch");
        assert_eq!(value["groups"][0]["tasks"][0]["command"], "npm run dev");
    }
}
