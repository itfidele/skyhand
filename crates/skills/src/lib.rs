//! Skills that the user already has for other assistants, or adds in Skyhand.
//! A skill is a folder with a `SKILL.md` file of instructions. It is read as
//! text. Nothing in it ever runs.
pub mod servers;

use anyhow::{Context, Result, bail, ensure};
use skyhand_core::{PRODUCT, store};
use std::{
    collections::HashSet,
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
    time::Duration,
};

const FILE: &str = "SKILL.md";
/// The most text to take from one file or one tool result.
const LIMIT: usize = 48 * 1024;
/// The most to unpack from a download.
const SPACE: u64 = 200 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    /// What a model calls it.
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    /// Whose skill this is, for the list in the app.
    pub source: &'static str,
}
impl Skill {
    /// The folder identifies a skill in the settings. Another skill with the
    /// same name is not turned on with it.
    pub fn id(&self) -> String {
        self.dir.display().to_string()
    }
    /// Whether Skyhand added it and may remove it.
    pub fn own(&self) -> bool {
        self.source == PRODUCT
    }
}
fn own() -> Result<PathBuf> {
    Ok(store::home_path()?.join("skills"))
}

/// Folders that hold skills, with a prefix for the names of a plugin.
fn roots() -> Vec<(PathBuf, &'static str, String)> {
    let mut roots = vec![];
    if let Ok(own) = own() {
        roots.push((own, PRODUCT, String::new()));
    }
    let Some(user) = dirs::home_dir() else {
        return roots;
    };
    let codex = std::env::var_os("CODEX_HOME").map_or(user.join(".codex"), PathBuf::from);
    for (dir, source) in [
        (user.join(".claude/skills"), "Claude"),
        (codex.join("skills"), "Codex"),
        (user.join(".agents/skills"), "Shared"),
    ] {
        roots.push((dir, source, String::new()));
    }
    let plugins = fs::read(user.join(".claude/plugins/installed_plugins.json"));
    if let Ok(list) = serde_json::from_slice::<serde_json::Value>(&plugins.unwrap_or_default()) {
        for (id, places) in list["plugins"].as_object().into_iter().flatten() {
            let prefix = format!("{}:", id.split('@').next().unwrap_or(id));
            for place in places.as_array().into_iter().flatten() {
                if let Some(path) = place["installPath"].as_str() {
                    let dir = Path::new(path).join("skills");
                    roots.push((dir, "Claude plugins", prefix.clone()));
                }
            }
        }
    }
    roots
}

/// Every skill on this computer. The first of several with one name counts.
pub fn find() -> Vec<Skill> {
    scan(roots())
}
fn scan(roots: Vec<(PathBuf, &'static str, String)>) -> Vec<Skill> {
    let (mut names, mut folders) = (HashSet::new(), HashSet::new());
    let mut found = vec![];
    for (root, source, prefix) in roots {
        let mut dirs: Vec<_> = fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            // Claude's folder often links to the shared one.
            .filter_map(|e| e.path().canonicalize().ok())
            .collect();
        dirs.sort();
        for dir in dirs {
            let Some((name, description)) = describe(&dir) else {
                continue;
            };
            let name = format!("{prefix}{name}");
            if folders.insert(dir.clone()) && names.insert(name.to_lowercase()) {
                found.push(Skill {
                    name,
                    description,
                    dir,
                    source,
                });
            }
        }
    }
    found
}

/// The name and description at the start of a skill.
fn describe(dir: &Path) -> Option<(String, String)> {
    let text = text(&dir.join(FILE)).ok()?;
    let (head, _) = split(&text);
    let folder = dir.file_name()?.to_string_lossy().into_owned();
    let name = field(head, "name")
        .filter(|name| !name.is_empty() && name.len() <= 100 && !name.contains(['/', ':']))
        .unwrap_or(folder);
    let description = field(head, "description").unwrap_or_default();
    Some((name, description))
}
/// The settings between the `---` lines, and the instructions after them.
fn split(text: &str) -> (&str, &str) {
    text.trim_start_matches('\u{feff}')
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map_or(("", text), |(head, body)| {
            (head, body.split_once('\n').map_or("", |(_, body)| body))
        })
}
/// One field, on a single line or indented below its name.
fn field(head: &str, key: &str) -> Option<String> {
    let mut lines = head.lines();
    let first = lines.find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))?;
    let first = first.trim();
    let mut value = if matches!(first, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
        String::new()
    } else {
        first.to_owned()
    };
    for line in lines.take_while(|l| l.is_empty() || l.starts_with([' ', '\t'])) {
        value.push(' ');
        value.push_str(line.trim());
    }
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(
        ['"', '\'']
            .iter()
            .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
            .unwrap_or(&value)
            .to_owned(),
    )
}
fn text(path: &Path) -> Result<String> {
    let mut bytes = vec![];
    let file = File::open(path)?;
    ensure!(file.metadata()?.is_file(), "Not a file");
    file.take(LIMIT as u64 * 4).read_to_end(&mut bytes)?;
    ensure!(!bytes.contains(&0), "Not a text file");
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}
/// Keep the start of a long text, and say that there was more.
pub(crate) fn cut(mut text: String) -> String {
    if text.len() > LIMIT {
        text.truncate(text.floor_char_boundary(LIMIT));
        text.push_str("\n[Cut here. The rest was too long.]");
    }
    text
}

/// The skills among `all` that the user turned on.
pub fn enabled<'a>(all: &'a [Skill], on: &[String]) -> Vec<&'a Skill> {
    all.iter().filter(|s| on.contains(&s.id())).collect()
}
/// The instructions of a skill that is turned on, or with `name/file` the text
/// of another file in its folder.
pub fn read(on: &[String], path: &str) -> Result<String> {
    open(&find(), on, path)
}
fn open(all: &[Skill], on: &[String], path: &str) -> Result<String> {
    let (name, file) = path.split_once('/').unwrap_or((path, FILE));
    let skill = enabled(all, on)
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .with_context(|| format!("No skill named “{name}” is turned on"))?;
    let file = skill
        .dir
        .join(file)
        .canonicalize()
        .with_context(|| format!("“{name}” has no file “{file}”"))?;
    ensure!(
        file.starts_with(&skill.dir),
        "That file is outside the skill"
    );
    let text = text(&file)?;
    Ok(cut(if file.ends_with(FILE) {
        split(&text).1.trim().to_owned()
    } else {
        text
    }))
}

/// Where to get skills from.
#[derive(Debug, PartialEq, Eq)]
enum Origin {
    Folder(PathBuf),
    GitHub {
        owner: String,
        repo: String,
        /// A branch, tag or commit.
        version: String,
        path: String,
    },
}
/// Read a folder, a GitHub address or `owner/repo`. The install command that
/// skill directories show works too. The second value names a single skill.
fn origin(text: &str) -> Result<(Origin, Option<String>)> {
    let mut text = text.trim();
    let mut only = None;
    if text.starts_with("npx ") {
        let mut words = text.split_whitespace().skip_while(|w| *w != "add").skip(1);
        text = words.next().unwrap_or_default();
        while let Some(word) = words.next() {
            if matches!(word, "--skill" | "-s") {
                only = words.next().map(str::to_owned);
            }
        }
    }
    let folder = expand(text);
    if folder.is_absolute() {
        return Ok((Origin::Folder(folder), only));
    }
    let rest = ["https://github.com/", "http://github.com/", "github.com/"]
        .iter()
        .find_map(|site| text.strip_prefix(site))
        .unwrap_or(text);
    let mut parts = rest.trim_end_matches('/').splitn(5, '/');
    let mut next = || parts.next().unwrap_or_default().to_owned();
    let (owner, mut repo, tree, version, path) = (next(), next(), next(), next(), next());
    if let Some((name, skill)) = repo.clone().split_once('@') {
        (repo, only) = (name.into(), Some(skill.into()));
    }
    repo = repo.trim_end_matches(".git").to_owned();
    let plain = |s: &str| {
        !s.is_empty()
            && !s.starts_with('.')
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    ensure!(
        plain(&owner)
            && plain(&repo)
            && (tree.is_empty() || (matches!(tree.as_str(), "tree" | "blob") && plain(&version))),
        "Enter a GitHub link such as https://github.com/owner/repo, or a folder"
    );
    let version = if version.is_empty() {
        "HEAD".into()
    } else {
        version
    };
    let path = path.trim_end_matches(FILE).to_owned();
    Ok((
        Origin::GitHub {
            owner,
            repo,
            version,
            path,
        },
        only,
    ))
}
pub(crate) fn expand(text: &str) -> PathBuf {
    match (text.strip_prefix('~'), dirs::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(['/', '\\']) => home.join(&rest[1..]),
        _ => text.into(),
    }
}

/// What an installation did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Added {
    /// The IDs of the new skills.
    pub skills: Vec<String>,
    /// Names that were there already. Those stay as they were.
    pub kept: Vec<String>,
}
/// Copy skills into Skyhand's folder.
pub fn install(source: &str, local_only: bool) -> Result<Added> {
    let (origin, only) = origin(source)?;
    store::home()?;
    let target = own()?;
    match origin {
        Origin::Folder(dir) => copy(&dir, &target, only.as_deref(), None),
        Origin::GitHub {
            owner,
            repo,
            version,
            path,
        } => {
            ensure!(!local_only, "Local only blocks downloads");
            let url = format!("https://codeload.github.com/{owner}/{repo}/tar.gz/{version}");
            let archive = ureq::AgentBuilder::new()
                .https_only(true)
                .timeout(Duration::from_secs(120))
                .build()
                .get(&url)
                .call()
                .map_err(|error| match error {
                    ureq::Error::Status(404, _) => {
                        anyhow::anyhow!("GitHub has no public repository {owner}/{repo}")
                    }
                    _ => anyhow::anyhow!("Could not download {owner}/{repo}"),
                })?
                .into_reader();
            let temp = tempfile::tempdir()?;
            unpack(archive, temp.path())?;
            let dir = inside(temp.path(), Path::new(&path))
                .context("That folder is not in the repository")?;
            // A skill at the top of a repository can go by the repository's name.
            let top = path.is_empty().then_some(repo.as_str());
            copy(&dir, &target, only.as_deref(), top)
        }
    }
}
/// Join a path from outside, unless it leads out of `root`.
fn inside(root: &Path, path: &Path) -> Option<PathBuf> {
    path.components()
        .all(|c| matches!(c, Component::Normal(_)))
        .then(|| root.join(path))
}
/// Unpack the plain files of a repository, without its top folder. Links are
/// skipped, because they could lead anywhere.
fn unpack(archive: impl Read, dir: &Path) -> Result<()> {
    let mut space = SPACE;
    for entry in tar::Archive::new(flate2::read::GzDecoder::new(archive)).entries()? {
        let mut entry = entry?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        space = space
            .checked_sub(entry.size())
            .context("The repository is too large")?;
        let path: PathBuf = entry.path()?.components().skip(1).collect();
        let path = inside(dir, &path).context("Unexpected path in the download")?;
        fs::create_dir_all(path.parent().context("Unexpected path in the download")?)?;
        std::io::copy(&mut entry, &mut File::create(path)?)?;
    }
    Ok(())
}
fn skills_in(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    if dir.join(FILE).is_file() {
        found.push(dir.to_owned());
    } else if depth > 0 {
        let mut dirs: Vec<_> = folders(dir).collect();
        dirs.sort();
        for dir in dirs {
            skills_in(&dir, depth - 1, found);
        }
    }
}
/// The folders in `dir`, without links and without what tools leave behind.
fn folders(dir: &Path) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !matches!(e.file_name().to_str(), Some(".git" | "node_modules")))
        .map(|e| e.path())
}
/// Copy each skill in `from`. `top` names one that is `from` itself and has no
/// name of its own.
fn copy(from: &Path, to: &Path, only: Option<&str>, top: Option<&str>) -> Result<Added> {
    ensure!(from.is_dir(), "{} is not a folder", from.display());
    let mut found = vec![];
    skills_in(from, 6, &mut found);
    let mut added = Added::default();
    fs::create_dir_all(to)?;
    for dir in found {
        let mut name = describe(&dir).context("Unreadable skill")?.0;
        // The folder of a download has a random name.
        if let Some(top) = top.filter(|_| dir == from && dir.ends_with(&name)) {
            name = top.into();
        }
        if only.is_some_and(|only| !only.eq_ignore_ascii_case(&name)) {
            continue;
        }
        let name: String = name
            .chars()
            .map(|c| if c.is_alphanumeric() { c } else { '-' })
            .collect();
        let target = to.join(&name);
        if target.symlink_metadata().is_ok() {
            added.kept.push(name);
            continue;
        }
        // A copy that fails halfway must not look like a skill.
        let temp = tempfile::tempdir_in(to)?;
        let mut space = SPACE;
        files(&dir, temp.path(), 8, &mut space)?;
        fs::rename(temp.keep(), &target)?;
        added
            .skills
            .push(target.canonicalize()?.display().to_string());
    }
    if added == Added::default() {
        bail!("No skills found there. A skill is a folder with a {FILE} file.")
    }
    Ok(added)
}
fn files(from: &Path, to: &Path, depth: usize, space: &mut u64) -> Result<()> {
    for entry in fs::read_dir(from)?.flatten() {
        if entry.file_type()?.is_file() {
            *space = space
                .checked_sub(entry.metadata()?.len())
                .context("The skill is too large")?;
            fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    for dir in folders(from).filter(|_| depth > 0) {
        let target = to.join(dir.file_name().context("Unexpected folder")?);
        fs::create_dir(&target)?;
        files(&dir, &target, depth - 1, space)?;
    }
    Ok(())
}
/// Delete a skill that Skyhand added. Those of other assistants stay.
pub fn remove(id: &str) -> Result<()> {
    let dir = Path::new(id);
    ensure!(
        dir.parent() == Some(own()?.canonicalize()?.as_path()) && dir.join(FILE).is_file(),
        "Skyhand did not add this skill"
    );
    Ok(fs::remove_dir_all(dir)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(root: &Path, folder: &str, text: &str) -> PathBuf {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), text).unwrap();
        dir
    }
    fn found(root: &Path) -> Vec<Skill> {
        scan(vec![(root.to_owned(), "Claude", String::new())])
    }

    #[test]
    fn names_and_descriptions_in_every_style() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for (folder, text) in [
            (
                "a",
                "---\nname: plain\ndescription: \"One: line\"\n---\nDo it",
            ),
            (
                "b",
                "---\ntags: x\nname: folded\ndescription: >\n  First\n  second.\n\n  Third\nlicense: MIT\n---\n# B",
            ),
            ("c", "---\nname: ../up\ndescription:\n  Below\n---\n"),
            ("d", "No settings at all"),
            (".trash", "---\nname: hidden\n---\n"),
        ] {
            skill(root, folder, text);
        }
        fs::create_dir(root.join("empty")).unwrap();
        let all = found(root);
        let seen: Vec<_> = all
            .iter()
            .map(|s| (s.name.as_str(), s.description.as_str()))
            .collect();
        assert_eq!(
            seen,
            [
                ("plain", "One: line"),
                ("folded", "First second. Third"),
                ("c", "Below"),
                ("d", "")
            ]
        );
        let on: Vec<_> = all.iter().map(Skill::id).collect();
        assert_eq!(open(&all, &on, "plain").unwrap(), "Do it");
        assert_eq!(open(&all, &on, "D").unwrap(), "No settings at all");
    }

    #[test]
    fn only_files_of_a_skill_that_is_on_can_be_read() {
        let temp = tempfile::tempdir().unwrap();
        let dir = skill(temp.path(), "notes", "---\nname: notes\n---\nSee more.md");
        fs::write(dir.join("more.md"), "More").unwrap();
        fs::write(dir.join("long.md"), "é".repeat(LIMIT)).unwrap();
        fs::write(dir.join("image.png"), [1, 0, 2]).unwrap();
        fs::write(temp.path().join("secret"), "secret").unwrap();
        let all = found(temp.path());
        let on = [all[0].id()];
        assert!(open(&all, &[], "notes").is_err());
        assert_eq!(open(&all, &on, "notes/more.md").unwrap(), "More");
        assert!(open(&all, &on, "notes/long.md").unwrap().ends_with(']'));
        let outside = temp.path().join("secret");
        for path in [
            "notes/../secret",
            &format!("notes/{}", outside.display()),
            "notes/image.png",
            "notes/missing.md",
            "notes/",
            "other",
        ] {
            assert!(open(&all, &on, path).is_err(), "{path}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside, dir.join("link.md")).unwrap();
            assert!(open(&all, &on, "notes/link.md").is_err());
        }
    }

    #[test]
    fn a_shared_skill_is_listed_once() {
        let temp = tempfile::tempdir().unwrap();
        let (a, b) = (temp.path().join("a"), temp.path().join("b"));
        let first = skill(&a, "one", "---\nname: one\n---\n");
        let second = skill(&b, "two", "---\nname: ONE\n---\n");
        let roots = |prefix: &str| {
            vec![
                (a.clone(), "Claude", String::new()),
                (b.clone(), "Shared", prefix.into()),
            ]
        };
        let shared = scan(roots(""));
        assert_eq!(shared.len(), 1);
        assert_eq!(shared[0].dir, first.canonicalize().unwrap());
        assert_eq!(shared[0].name, "one");
        // Plugins have names of their own.
        let namespaced = scan(roots("kit:"));
        assert_eq!(namespaced.len(), 2);
        assert_eq!(namespaced[0], shared[0]);
        assert_eq!(namespaced[1].name, "kit:ONE");
        assert_eq!(namespaced[1].dir, second.canonicalize().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_symlinked_skill_is_listed_once_even_with_a_plugin_prefix() {
        let temp = tempfile::tempdir().unwrap();
        let linked = temp.path().join("linked");
        let shared = temp.path().join("shared");
        let dir = skill(&shared, "one", "---\nname: one\n---\n");
        fs::create_dir(&linked).unwrap();
        std::os::unix::fs::symlink(&dir, linked.join("one")).unwrap();
        let all = scan(vec![
            (linked, "Claude", String::new()),
            (shared, "Shared", "kit:".into()),
        ]);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].dir, dir.canonicalize().unwrap());
        assert_eq!(all[0].name, "one");
        assert_eq!(all[0].source, "Claude");
    }

    #[test]
    fn sources_people_paste() {
        let github = |owner: &str, repo: &str, version: &str, path: &str| Origin::GitHub {
            owner: owner.into(),
            repo: repo.into(),
            version: version.into(),
            path: path.into(),
        };
        let plain = || github("anthropics", "skills", "HEAD", "");
        for (text, expected, only) in [
            ("anthropics/skills", plain(), None),
            (" https://github.com/anthropics/skills/ ", plain(), None),
            ("https://github.com/anthropics/skills.git", plain(), None),
            ("anthropics/skills@pdf", plain(), Some("pdf")),
            (
                "npx skills add https://github.com/anthropics/skills --skill pdf",
                plain(),
                Some("pdf"),
            ),
            (
                "https://github.com/anthropics/skills/tree/main/skills/pdf",
                github("anthropics", "skills", "main", "skills/pdf"),
                None,
            ),
        ] {
            let (origin, name) = origin(text).unwrap();
            assert_eq!((origin, name.as_deref()), (expected, only), "{text}");
        }
        for text in [
            "",
            "skills",
            "https://example.com/a/b",
            "a/b/../c",
            "a/..",
            "a b/c",
        ] {
            assert!(origin(text).is_err(), "{text}");
        }
        assert!(matches!(origin("~/skills").unwrap().0, Origin::Folder(_)));
    }

    #[test]
    fn installs_copies_and_never_replaces() {
        let temp = tempfile::tempdir().unwrap();
        let (from, to) = (temp.path().join("from"), temp.path().join("to"));
        let dir = skill(&from, "pack/skills/one", "---\nname: one\n---\nFirst");
        fs::create_dir(dir.join("docs")).unwrap();
        fs::write(dir.join("docs/more.md"), "More").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc/hosts", dir.join("hosts")).unwrap();
        skill(&from, "pack/skills/two", "---\nname: two words\n---\n");
        skill(&from, "node_modules/three", "---\nname: three\n---\n");
        assert!(copy(&from, &to, Some("four"), None).is_err());
        let added = copy(&from, &to, Some("one"), None).unwrap();
        assert_eq!((added.skills.len(), added.kept.len()), (1, 0));
        let all = found(&to);
        assert_eq!(added.skills, [all[0].id()]);
        assert_eq!(
            open(&all, &added.skills, "one/docs/more.md").unwrap(),
            "More"
        );
        assert!(!to.join("one/hosts").exists());
        fs::write(dir.join(FILE), "Changed").unwrap();
        let added = copy(&from, &to, None, None).unwrap();
        assert_eq!(added.kept, ["one"]);
        assert_eq!(found(&to).len(), 2);
        assert!(text(&to.join("one").join(FILE)).unwrap().contains("First"));
        // A whole repository can be one skill.
        let bare = skill(&from, "tmp123", "No settings");
        copy(&bare, &to, None, Some("repo")).unwrap();
        let named = skill(&from, "tmp456", "---\nname: named\n---\n");
        copy(&named, &to, None, Some("repo")).unwrap();
        assert!(to.join("repo").is_dir() && to.join("named").is_dir());
    }

    #[test]
    fn a_download_cannot_write_outside_its_folder() {
        let pack = |path: &str, link: bool| {
            let mut tar = tar::Builder::new(vec![]);
            let mut header = tar::Header::new_gnu();
            // `set_path` refuses these, so write the name directly.
            header.as_old_mut().name[..path.len()].copy_from_slice(path.as_bytes());
            header.set_size(if link { 0 } else { 2 });
            header.set_mode(0o644);
            if link {
                header.set_entry_type(tar::EntryType::Symlink);
                header.set_link_name("/etc").unwrap();
            }
            header.set_cksum();
            tar.append(&header, if link { &b""[..] } else { b"hi" })
                .unwrap();
            let mut gz = flate2::write::GzEncoder::new(vec![], Default::default());
            std::io::Write::write_all(&mut gz, &tar.into_inner().unwrap()).unwrap();
            gz.finish().unwrap()
        };
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("out");
        fs::create_dir(&dir).unwrap();
        unpack(&pack("repo-1/skills/a/SKILL.md", false)[..], &dir).unwrap();
        assert!(dir.join("skills/a/SKILL.md").is_file());
        assert!(unpack(&pack("repo-1/../../evil", false)[..], &dir).is_err());
        unpack(&pack("repo-1/link", true)[..], &dir).unwrap();
        assert!(!dir.join("link").exists() && !temp.path().join("evil").exists());
    }
}
