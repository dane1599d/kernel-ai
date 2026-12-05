//! `cargo xtask pkgrepo build [DIR]`: the built-in apps as signed packages (P4
//! task 1's host half; ADR 0011 §1-§4).
//!
//! Each app in [`APPS`] is packed from its version on the boot drive into a
//! `kai-pkg 1` file: the `kai-package 1` header, then the ADR 0003 artifact as
//! `app.wasm`. The packer refuses an app whose parts disagree (ADR 0011 §2):
//! the artifact's component and licence against the header's, its action names
//! against the `<name>_` prefix and the OS's rows, and the header's `world`
//! against the `kai:app` version the artifact's WIT world includes. The
//! packages, with the catalog's models in a `models` role ([`models`]), then go
//! into a TUF repository signed by a fresh test root ([`tuf`]), written to DIR
//! (default `target/pkgrepo`).
//!
//! `cargo xtask pkgrepo serve [--port PORT]` builds the same into
//! `target/pkgrepo` and serves it as a mirror ([`serve`]; P4 task 2's host
//! half) until stopped.

mod agents;
pub mod chunks;
pub mod mirror_agents;
pub mod mirrors;
pub mod models;
mod serve;
pub(crate) mod tuf;

#[cfg(test)]
mod image_tests;
#[cfg(test)]
mod mirror_agent_tests;
#[cfg(test)]
mod mirror_tests;
#[cfg(test)]
mod model_tests;
#[cfg(test)]
mod offer_tests;
#[cfg(test)]
mod online_tests;
#[cfg(test)]
mod tests;

pub use tuf::{Keys, Repository};

use crate::cases::TestCase;
use crate::components;
use crate::esp::Module;
use kaipkg::bundle;
use kaipkg::generation::Time;
use kaipkg::header::Header;
use livecore::artifact;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};
use wit_parser::WorldItem;

/// The artifact's path inside an `app` package, its second file.
pub const ARTIFACT: &str = bundle::ARTIFACT;

/// A built-in app: the version on the boot drive it is packed from, and the
/// header fields the artifact does not carry.
pub struct App {
    /// The package name, the app's as the agent and the Apps sheet know it.
    pub name: &'static str,
    /// The artifact's component, the service it runs as: the package's name,
    /// or its window, `<name>-window` (`kaipkg::app`).
    pub component: &'static str,
    /// The boot drive's version, `comp/<component>/<label>.wasm`.
    pub label: &'static str,
    /// At most 80 bytes; data, never instructions.
    pub summary: &'static str,
    /// Must be the artifact's own licence.
    pub licence: &'static str,
    /// The app's WIT package directories, as its recipe builds it.
    pub wit: &'static [&'static str],
}

/// A built-in window app: package `name` around the boot drive's own build of
/// `recipe`, byte for byte, so the Apps sheet lists it as installed while its
/// plan line runs the image's version (v0.1; the window apps' decision row).
const fn window(name: &'static str, recipe: &components::Recipe, summary: &'static str) -> App {
    App {
        name,
        component: recipe.component,
        label: components::WINDOW_LABEL,
        summary,
        licence: "MPL-2.0",
        wit: recipe.wit,
    }
}

/// Every built-in app: P4's windows, the editor and the model manager (P4
/// plan, tasks 4-11).
pub const APPS: &[App] = &[
    window(
        "notes",
        &components::NOTES_WINDOW_RECIPE,
        "Plain-text notes the AI can read and write",
    ),
    window(
        "files",
        &components::FILES_WINDOW_RECIPE,
        "Your files: browse, move, trash and restore them",
    ),
    window(
        "terminal",
        &components::TERMINAL_WINDOW_RECIPE,
        "The shell in a window",
    ),
    window(
        "settings",
        &components::SETTINGS_WINDOW_RECIPE,
        "Appearance, permissions and the system's settings",
    ),
    window(
        "monitor",
        &components::MONITOR_WINDOW_RECIPE,
        "What the machine is doing: processes, memory and the model",
    ),
    window(
        "editor",
        &components::EDITOR_RECIPE,
        "A code editor for your files and the system's source",
    ),
    window(
        "models",
        &components::MODELS_WINDOW_RECIPE,
        "The AI models: which one runs, each one's licence, and how to switch",
    ),
];

/// One packed package and the index fields its artifact gives.
#[derive(Clone)]
pub struct Package {
    pub header: Header,
    /// The header as written, the package's first file.
    pub header_text: String,
    /// The artifact's action names, in its rows' order.
    pub actions: Vec<String>,
    /// The `kai-grants 1` names its `kai-app 1` text asks for. No artifact has
    /// a `kai.app` section yet (ADR 0001), so this is empty.
    pub grants: Vec<String>,
    /// The OS rows its effects may call, as its artifact's `kai.actions`
    /// declares them (`kaipkg::effects`).
    pub effects: Vec<String>,
    pub bytes: Vec<u8>,
}

impl Package {
    /// Its TUF target path, `<name>-<version>.kpkg`.
    pub fn target(&self) -> String {
        format!("{}-{}.kpkg", self.header.name, self.header.version)
    }

    /// Its `custom.kai` index fields (ADR 0011 §3): the header's, then the
    /// grants and actions, then `yanked`, and `effects` for an app that declares
    /// some. `depends` keeps the header's text.
    pub fn index(&self) -> Value {
        let depends: Vec<&str> = self
            .header_text
            .lines()
            .filter_map(|line| line.strip_prefix("depends "))
            .collect();
        let mut index = json!({
            "name": self.header.name,
            "version": self.header.version.to_string(),
            "kind": self.header.kind.name(),
            "summary": self.header.summary,
            "licence": self.header.licence,
            "depends": depends,
            "grants": self.grants,
            "actions": self.actions,
            "yanked": false,
        });
        if let Value::Object(map) = &mut index {
            if let Some(world) = &self.header.world {
                map.insert("world".into(), world.as_str().into());
            }
            if !self.effects.is_empty() {
                map.insert("effects".into(), self.effects.clone().into());
            }
        }
        index
    }
}

const USAGE: &str =
    "usage: cargo xtask pkgrepo build [DIR] | serve [--port PORT] | chunks --models DIR [--write]";

pub fn main(args: &[String]) -> Result<(), String> {
    let root = crate::workspace_root();
    let default = root.join("target").join("pkgrepo");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match args.as_slice() {
        ["build"] => build(&root, &default).map(drop),
        ["build", dir] => build(&root, Path::new(dir)).map(drop),
        ["serve"] => serve_on(&root, &default, 0),
        ["chunks", "--models", dir] => chunks::run(&root, Path::new(dir), false),
        ["chunks", "--models", dir, "--write"] => chunks::run(&root, Path::new(dir), true),
        ["serve", "--port", port] => {
            let port = port.parse().map_err(|_| format!("{port} is not a port"))?;
            serve_on(&root, &default, port)
        }
        _ => Err(USAGE.into()),
    }
}

/// Where the image's repository lies in the boot bundle (ADR 0011 §8): `pkg`
/// reads it there with BOOT_READ, granted by its plan line's `bootfiles=pkgrepo`.
pub const IMAGE_DIR: &str = "pkgrepo";

pub(crate) fn unix_now() -> Result<Time, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    Ok(Time(now.as_secs()))
}

/// The image's repository, and what a mirror for it is built from.
pub struct Image {
    /// Its files as boot modules under [`IMAGE_DIR`].
    pub modules: Vec<Module>,
    /// The same repository with the test agents offered too, as files under
    /// [`IMAGE_DIR`], for the case that installs one ([`for_case`]).
    pub offering: Vec<Module>,
    /// The per-build keys that sign it, which sign the cases' mirrors too, so
    /// the root the image carries checks both.
    pub keys: Keys,
    pub packages: Vec<Package>,
    /// The online catalogue's test agents, for [`mirrors::MirrorKind::Agents`].
    pub mirrored: Vec<Package>,
    pub now: Time,
}

/// The image's repository: every app of [`APPS`] packed from `versions`, the
/// boot drive's, and the models of [`models::for_image`], signed by a fresh
/// test root (P4 plan §4, item 3).
pub fn image(root: &Path, versions: &[Module]) -> Result<Image, String> {
    let packages = pack_all(root, versions)?;
    let models = models::for_image()?;
    let keys = Keys::generate()?;
    let now = unix_now()?;
    let repository = tuf::build_with_models(&packages, &models, &keys, now)?;
    // A test image's agents, offered for an install that asks (P4d): in a
    // second repository by the same keys, which only a case that
    // `offers_agents` boots with, and never in `packages`, which the cases'
    // mirrors are built from.
    let mut signed = packages.clone();
    signed.extend(agents::offers(versions)?);
    let offering = tuf::build_with_models(&signed, &models, &keys, now)?;
    println!(
        "xtask: the image's repository: {} packages ({} with the test agents) and {} models signed by test root {}",
        packages.len(),
        signed.len(),
        models.len(),
        &keys.root.id()[..12]
    );
    Ok(Image {
        modules: as_modules(image_layout(repository)?)?,
        offering: as_modules(image_layout(offering)?)?,
        keys,
        packages,
        mirrored: mirror_agents::mirrored(versions)?,
        now,
    })
}

/// The image's repository among `modules` as `case` boots it: the one that
/// also offers the test agents swapped in, and its `tampered` package's
/// target flipped. Called again after the boot drive is made, it puts the
/// shared repository back.
pub fn for_case(
    modules: &mut Vec<Module>,
    image: &mut Image,
    case: &TestCase,
) -> Result<(), String> {
    if !case.offers_agents {
        return match case.tampered {
            Some(package) => flip(modules, package),
            None => Ok(()),
        };
    }
    if case.tampered.is_some() {
        return Err(format!(
            "{}: a case that offers agents tampers with nothing",
            case.name
        ));
    }
    swap(modules, &mut image.offering)
}

/// Swaps the image's repository among `modules`, one run of files under
/// [`IMAGE_DIR`], with `other`'s files; swapping again puts it back.
fn swap(modules: &mut Vec<Module>, other: &mut Vec<Module>) -> Result<(), String> {
    let prefix = format!("{IMAGE_DIR}/");
    let ours = |m: &Module| m.path.starts_with(&prefix);
    let start = modules
        .iter()
        .position(ours)
        .ok_or("the drive has no repository")?;
    let len = modules[start..].iter().take_while(|m| ours(m)).count();
    if modules[start + len..].iter().any(ours) {
        return Err(String::from(
            "the drive's repository is not one run of files",
        ));
    }
    let taken: Vec<Module> = modules
        .splice(start..start + len, other.drain(..))
        .collect();
    *other = taken;
    Ok(())
}

/// The repository `release-image --test-root` adds (P4 plan decision 3):
/// `packages`, the built-in apps the image packs, and [`models::release_test`]
/// in the `models` role, signed by a fresh test root. It is only for the case
/// that boots the release while no founder-signed repository is committed, so
/// that boot installs the packaged apps as a release's does.
pub fn release_test(packages: &[kaipkg::sign::Target]) -> Result<Vec<Module>, String> {
    let models = models::release_test()?;
    let keys = Keys::generate()?;
    let repository = tuf::build_listed(packages, &models, &keys, unix_now()?)?;
    println!(
        "xtask: test-root repository: {} packages and {} models signed by test root {}, never the release's",
        packages.len(),
        models.len(),
        &keys.root.id()[..12]
    );
    as_modules(image_layout(repository)?)
}

/// Serves the `kind` mirror for `image` on a free port until xtask exits; the
/// port, which a guest reaches at 10.0.2.2.
pub fn serve_mirror(image: &Image, kind: mirrors::MirrorKind) -> Result<u16, String> {
    let repository = mirrors::build(kind, &image.packages, &image.keys, image.now)?;
    serve::start(repository, 0, std::sync::Arc::new(|_: &str, _, _| {}))
}

/// `repository` as GitHub serves `kernel-ai-updates`: the metadata on the Pages
/// host, and each target as the asset `<name>-<version>.kpkg` of release
/// `pkg-<name>-<version>`, behind the releases host's redirect, on xtask's HTTPS
/// mock (plan p5-networking, task 8).
pub fn online_content(repository: &Repository) -> crate::mock_https::Content {
    use crate::mock_https::{Content, REPO};
    let mut content = Content::new();
    for (path, bytes) in &repository.files {
        if let Some(name) = path.strip_prefix("metadata/") {
            content = content.file(REPO, &format!("/metadata/{name}"), bytes.clone());
        } else if let Some(file) = path.strip_prefix("targets/") {
            let (_, asset) = file.split_once('.').expect("a hash prefix");
            let stem = asset.strip_suffix(".kpkg").expect("a .kpkg");
            content = content.release_asset(&format!("pkg-{stem}"), asset, bytes.clone());
        }
    }
    content
}

/// The `kind` mirror for `image` as the HTTPS mock serves GitHub's online
/// repository, for a case that asks `pkg` to install from it (P5 task 8).
pub fn online_repository(
    image: &Image,
    kind: mirrors::MirrorKind,
) -> Result<crate::mock_https::Content, String> {
    let repository = match kind {
        mirrors::MirrorKind::Agents => {
            mirrors::with_agents(&image.packages, &image.mirrored, &image.keys, image.now)?
        }
        _ => mirrors::build(kind, &image.packages, &image.keys, image.now)?,
    };
    Ok(online_content(&repository))
}

/// `repository` laid out as the image holds it (`kaipkg::image`): each target at
/// `targets/<name>-<version>.kpkg`, its target path, without the SHA-256 prefix
/// a mirror's consistent snapshots use, since a `kai-bundle 1` path is at most
/// [`kaibundle::MAX_PATH`] bytes. A path that does not fit even so is an error.
pub fn image_layout(repository: Repository) -> Result<Repository, String> {
    let mut files = Vec::new();
    for (path, bytes) in repository.files {
        let path = match path.strip_prefix("targets/") {
            Some(file) => {
                let (_, target) = file
                    .split_once('.')
                    .ok_or_else(|| format!("target {file} has no hash prefix"))?;
                // A model's chunk list is for a download from the online
                // repository, which serves it; the image only imports, and the
                // role's metadata still signs the list. Its name, a 64-digit
                // hash, is also past the bundle's path limit.
                if target.ends_with(kaipkg::models::CHUNKS_EXTENSION) {
                    continue;
                }
                format!("targets/{target}")
            }
            None => path,
        };
        let bundled = format!("{IMAGE_DIR}/{path}");
        if bundled.len() > kaibundle::MAX_PATH {
            return Err(format!(
                "{bundled} is over kai-bundle 1's {}-byte path limit",
                kaibundle::MAX_PATH
            ));
        }
        files.push((path, bytes));
    }
    Ok(Repository { files })
}

/// `repository`'s files, in the image's layout, as boot modules under
/// [`IMAGE_DIR`].
pub(crate) fn as_modules(repository: Repository) -> Result<Vec<Module>, String> {
    let modules = repository.files.into_iter().map(|(path, bytes)| Module {
        path: format!("{IMAGE_DIR}/{path}"),
        bytes,
    });
    Ok(modules.collect())
}

/// Flips the last byte of `package`'s target among `modules`, the image's
/// repository, for a tamper case; flipping again puts it back. The bundle's own
/// digests are computed after, so only the signed metadata can tell.
pub fn flip(modules: &mut [Module], package: &str) -> Result<(), String> {
    let prefix = format!("{IMAGE_DIR}/targets/{package}-");
    let module = modules
        .iter_mut()
        .find(|m| m.path.starts_with(&prefix))
        .ok_or_else(|| format!("the image's repository has no {package}"))?;
    let last = module.bytes.last_mut().ok_or("an empty target")?;
    *last ^= 1;
    Ok(())
}

/// Packs the apps, signs them and the catalog's models into a repository with
/// a fresh test root, and writes it to `dir`.
fn build(root: &Path, dir: &Path) -> Result<Repository, String> {
    let versions = components::build(root)?;
    let packages = pack_all(root, &versions)?;
    let keys = Keys::generate()?;
    let models = models::catalog()?;
    let repository = tuf::build_with_models(&packages, &models, &keys, unix_now()?)?;
    write(&repository, dir)?;
    for package in &packages {
        println!(
            "xtask: {} {} KiB, {} actions",
            package.target(),
            package.bytes.len().div_ceil(1024),
            package.actions.len()
        );
    }
    println!(
        "xtask: a repository signed by test root {} in {}",
        &keys.root.id()[..12],
        dir.display()
    );
    Ok(repository)
}

/// Builds the repository into `dir` and serves it on `port` until stopped.
fn serve_on(root: &Path, dir: &Path, port: u16) -> Result<(), String> {
    let on_range: serve::OnRange = std::sync::Arc::new(|path: &str, start, end| {
        println!("xtask: mirror: {path} bytes {start}-{}", end - 1);
    });
    let port = serve::start(build(root, dir)?, port, on_range)?;
    println!(
        "xtask: serving it on 127.0.0.1:{port} (10.0.2.2:{port} from a guest); Ctrl-C stops it"
    );
    loop {
        std::thread::park();
    }
}

/// Every app of [`APPS`], packed from `versions`, the boot drive's.
pub fn pack_all(root: &Path, versions: &[Module]) -> Result<Vec<Package>, String> {
    let mut actions = BTreeSet::new();
    let mut packages = Vec::new();
    for app in APPS {
        let path = format!("comp/{}/{}.wasm", app.component, app.label);
        let module = versions
            .iter()
            .find(|m| m.path == path)
            .ok_or_else(|| format!("{path} was not built"))?;
        let package = pack(root, app, &module.bytes)?;
        if let Some(clash) = package
            .actions
            .iter()
            .find(|a| !actions.insert(a.as_str().to_owned()))
        {
            return Err(format!("{}: action {clash} is another package's", app.name));
        }
        packages.push(package);
    }
    Ok(packages)
}

/// `app`'s package around `artifact`, or why its parts disagree.
pub fn pack(root: &Path, app: &App, artifact: &[u8]) -> Result<Package, String> {
    let fail = |why: String| format!("{}: {why}", app.name);
    if !kaipkg::app::may_run_as(app.name, app.component) {
        return Err(fail(format!(
            "it may carry only itself or its window, not {}",
            app.component
        )));
    }
    let parsed = artifact::parse(artifact).map_err(fail)?;
    let manifest = &parsed.manifest;
    if manifest.component != app.component {
        return Err(fail(format!(
            "the artifact is component {}",
            manifest.component
        )));
    }
    if manifest.licence != app.licence {
        return Err(fail(format!(
            "the artifact's licence is {}, not {}",
            manifest.licence, app.licence
        )));
    }
    let version = manifest
        .world
        .strip_prefix(&format!("app:{}/", app.component))
        .and_then(|rest| rest.split_once('@'))
        .map(|(_, version)| version)
        .ok_or_else(|| {
            fail(format!(
                "the artifact's world {} is not app:{}/",
                manifest.world, app.component
            ))
        })?;
    let world = kai_app_world(root, app, &manifest.world).map_err(fail)?;
    let rows = parsed
        .actions
        .ok_or_else(|| fail("the artifact has no kai.actions".into()))?;
    let rows = livecore::actions::parse(rows).map_err(fail)?;
    if rows.world != manifest.world {
        return Err(fail(format!("its actions are for {}", rows.world)));
    }
    let prefix = format!("{}_", app.name.replace('-', "_"));
    let mut actions = Vec::new();
    for row in &rows.rows {
        let function = row
            .name
            .strip_prefix(&prefix)
            .ok_or_else(|| fail(format!("action {} does not start {prefix}", row.name)))?;
        if agentabi::takes_os_name(app.name, function) {
            return Err(fail(format!("action {} is an OS row's name", row.name)));
        }
        actions.push(row.name.clone());
    }
    let effects = declarable(rows.effects).map_err(fail)?;
    // The world is a dependency on the OS's virtual package (ADR 0011 §6).
    let (package, minor) = world.split_once('@').ok_or("a world has no version")?;
    let header_text = format!(
        "kai-package 1\nname {}\nversion {version}\nkind app\nsummary {}\nlicence {}\n\
         world {world}\ndepends {package} ^{minor}\n",
        app.name, app.summary, app.licence
    );
    let header = Header::parse(&header_text).map_err(fail)?;
    let bytes = bundle::build(&[
        (bundle::HEADER, header_text.as_bytes()),
        (ARTIFACT, artifact),
    ]);
    bundle::files(&bytes).map_err(|why| fail(why.into()))?;
    Ok(Package {
        header,
        header_text,
        actions,
        grants: Vec::new(),
        effects,
        bytes,
    })
}

/// `effects`, an artifact's declared rows, if an app may declare each: one no
/// app may call never ships, as the OS would refuse the app.
fn declarable(effects: Vec<String>) -> Result<Vec<String>, String> {
    match effects.iter().find(|row| !shellcore::apps::declarable(row)) {
        Some(row) => Err(format!("its effects call {row}, which no app may")),
        None => Ok(effects),
    }
}

/// `kai:app@<major>.<minor>`, the one `kai:app` version `world` (such as
/// `app:notes/notes@1.0.0`) imports or exports interfaces of.
fn kai_app_world(root: &Path, app: &App, world: &str) -> Result<String, String> {
    let mut dirs = kai_wit(root)?;
    // A recipe names the `wit/` packages it needs too, which are there already.
    for wit in app.wit.iter().map(|wit| root.join(wit)) {
        if !dirs.contains(&wit) {
            dirs.push(wit);
        }
    }
    let (resolve, packages) = crate::wit::load_dirs(&dirs)?;
    let (package, name) = world
        .split_once('/')
        .and_then(|(ns_name, rest)| {
            let (name, version) = rest.split_once('@')?;
            Some((format!("{ns_name}@{version}"), name))
        })
        .ok_or_else(|| format!("{world} is not <namespace>:<package>/<world>@<version>"))?;
    let world_id = packages
        .get(&package)
        .and_then(|id| resolve.packages[*id].worlds.get(name))
        .ok_or_else(|| format!("no WIT world {world}"))?;
    let items = &resolve.worlds[*world_id];
    let versions: BTreeSet<String> = items
        .imports
        .values()
        .chain(items.exports.values())
        .filter_map(|item| match item {
            WorldItem::Interface { id, .. } => resolve.interfaces[*id].package,
            _ => None,
        })
        .map(|id| &resolve.packages[id].name)
        .filter(|n| n.namespace == "kai" && n.name == "app")
        .filter_map(|n| n.version.as_ref())
        .map(|v| format!("kai:app@{}.{}", v.major, v.minor))
        .collect();
    let mut versions = versions.into_iter();
    match (versions.next(), versions.next()) {
        (Some(one), None) => Ok(one),
        (None, _) => Err(format!("{world} includes no kai:app world")),
        (Some(_), Some(_)) => Err(format!("{world} includes two kai:app versions")),
    }
}

/// The in-tree `kai:*` WIT packages, `wit/kai-*`.
fn kai_wit(root: &Path) -> Result<Vec<PathBuf>, String> {
    let wit = root.join("wit");
    let mut dirs: Vec<PathBuf> = fs::read_dir(&wit)
        .map_err(|e| format!("cannot list {}: {e}", wit.display()))?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("kai-"))
        })
        .collect();
    dirs.sort();
    Ok(dirs)
}

/// `repository` under `dir`, replacing what an earlier build wrote there.
pub fn write(repository: &Repository, dir: &Path) -> Result<(), String> {
    for sub in ["metadata", "targets"] {
        match fs::remove_dir_all(dir.join(sub)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                return Err(format!("cannot clear {}: {e}", dir.join(sub).display()));
            }
            _ => {}
        }
    }
    for (path, bytes) in &repository.files {
        let path = dir.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("cannot make {}: {e}", parent.display()))?;
        }
        fs::write(&path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(())
}
