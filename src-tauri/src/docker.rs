//! Docker inspection and cleanup through the docker CLI, which already honours
//! contexts, rootless sockets and DOCKER_HOST.

use crate::runner;
use kleansys_helper::query;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use tauri::AppHandle;

/// The UI must send this exact phrase to delete volumes.
const VOLUME_CONFIRMATION: &str = "DELETE";
const QUERY_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    /// Why Docker cannot be used; everything else is empty when set.
    unavailable: Option<String>,
    usage: Vec<UsageRow>,
    containers: Vec<Container>,
    /// Images that a container uses, running or not.
    used_images: Vec<Image>,
    dangling_images: Vec<Image>,
    unused_images: Vec<Image>,
    volumes: Vec<Volume>,
    networks: Vec<Network>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageRow {
    kind: String,
    total: u64,
    active: u64,
    size: u64,
    reclaimable: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Container {
    id: String,
    name: String,
    image: String,
    image_id: String,
    /// The Docker Compose project it belongs to.
    project: Option<String>,
    /// Has to be stopped before it can be removed.
    running: bool,
    status: String,
    size: u64,
}

#[derive(Serialize, Clone)]
struct Image {
    id: String,
    /// What to pass back for removal: `repo:tag`, or the id when untagged.
    reference: String,
    repository: String,
    tag: String,
    size: u64,
    /// The part of `size` that no other image shares: what removing it frees.
    own: u64,
    created: String,
}

#[derive(Serialize)]
struct Volume {
    name: String,
    project: Option<String>,
    size: Option<u64>,
}

#[derive(Serialize)]
struct Network {
    name: String,
    driver: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawUsage {
    r#type: String,
    total_count: String,
    active: String,
    size: String,
    reclaimable: String,
}

#[derive(Deserialize)]
struct RawContainer {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Names")]
    names: String,
    #[serde(rename = "Image")]
    image: String,
    #[serde(rename = "Status")]
    status: String,
    #[serde(rename = "State", default)]
    state: String,
    #[serde(rename = "Size", default)]
    size: String,
    #[serde(rename = "Labels", default)]
    labels: String,
}

#[derive(Deserialize)]
struct RawImage {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "Repository")]
    repository: String,
    #[serde(rename = "Tag")]
    tag: String,
    #[serde(rename = "Size")]
    size: String,
    #[serde(rename = "CreatedAt")]
    created_at: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "PascalCase", default)]
struct RawDetails {
    images: Vec<RawImageSize>,
    volumes: Vec<RawVolume>,
}

#[derive(Deserialize)]
struct RawImageSize {
    #[serde(rename = "ID")]
    id: String,
    #[serde(rename = "UniqueSize", default)]
    unique: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawVolume {
    name: String,
    #[serde(default)]
    labels: String,
    #[serde(default)]
    size: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawNetwork {
    name: String,
    driver: String,
}

fn docker() -> Result<String, String> {
    runner::find_tool("docker")
        .map(|p| p.to_string_lossy().into_owned())
        .ok_or_else(|| "Docker is not installed, so there is nothing to clean here.".to_string())
}

fn ask(bin: &str, args: &[&str]) -> Result<String, String> {
    let out = query::run(bin, args, QUERY_TIMEOUT)?;
    if out.success {
        Ok(out.stdout)
    } else {
        Err(explain(out.stderr.trim()))
    }
}

fn explain(err: &str) -> String {
    let lower = err.to_lowercase();
    if lower.contains("permission denied") {
        "Your user account may not use Docker. Add it to the docker group (this gives it full control of the computer) or use rootless Docker.".into()
    } else if lower.contains("cannot connect")
        || lower.contains("failed to connect")
        || lower.contains("is the docker daemon running")
    {
        "Docker is installed but not running. Start it, then click Refresh.".into()
    } else {
        err.lines().next().unwrap_or("Docker returned an error.").to_string()
    }
}

fn json_rows<T: DeserializeOwned>(out: &str) -> Vec<T> {
    out.lines().filter_map(|l| serde_json::from_str(l).ok()).collect()
}

/// `1.5GB`, `20.5kB (virtual 303MB)`, `2.3GB (73%)` -> bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let text = text.split('(').next()?.trim().replace(['\u{a0}', '\u{202f}', ' '], "");
    let split = text.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let value: f64 = text[..split].parse().ok()?;
    let factor = match &text[split..] {
        "B" | "bytes" => 1.0,
        "kB" | "KB" => 1e3,
        "MB" => 1e6,
        "GB" => 1e9,
        "TB" => 1e12,
        "KiB" => 1024.0,
        "MiB" => 1024f64.powi(2),
        "GiB" => 1024f64.powi(3),
        _ => return None,
    };
    Some((value * factor).round() as u64)
}

fn size(text: &str) -> u64 {
    parse_size(text).unwrap_or(0)
}

#[tauri::command]
pub async fn docker_overview() -> Result<Overview, String> {
    tauri::async_runtime::spawn_blocking(|| match overview() {
        Ok(o) => o,
        Err(e) => Overview {
            unavailable: Some(e),
            ..Default::default()
        },
    })
    .await
    .map_err(|e| e.to_string())
}

fn overview() -> Result<Overview, String> {
    let bin = docker()?;
    // Fails fast with a clear reason when the daemon is unreachable.
    ask(&bin, &["version", "--format", "{{.Server.Version}}"])?;

    let usage = json_rows::<RawUsage>(&ask(&bin, &["system", "df", "--format", "{{json .}}"])?)
        .into_iter()
        .map(|r| UsageRow {
            total: r.total_count.parse().unwrap_or(0),
            active: r.active.parse().unwrap_or(0),
            size: size(&r.size),
            reclaimable: size(&r.reclaimable),
            kind: r.r#type,
        })
        .collect();

    let image_of = container_images(&bin)?;
    let containers =
        json_rows::<RawContainer>(&ask(&bin, &["ps", "-a", "-s", "--no-trunc", "--format", "{{json .}}"])?)
            .into_iter()
            .map(|c| Container {
                image_id: image_of.get(&c.id).cloned().unwrap_or_default(),
                project: label(&c.labels, "com.docker.compose.project"),
                running: !matches!(c.state.as_str(), "exited" | "created" | "dead"),
                id: c.id,
                name: c.names,
                image: c.image,
                status: c.status,
                size: size(&c.size),
            })
            .collect();

    // Only sizes come from here, so a failure leaves them unknown.
    let details: RawDetails = ask(&bin, &["system", "df", "-v", "--format", "{{json .}}"])
        .ok()
        .and_then(|o| serde_json::from_str(o.trim()).ok())
        .unwrap_or_default();
    let own: HashMap<String, u64> = details.images.into_iter().map(|i| (i.id, size(&i.unique))).collect();
    let sizes: HashMap<String, Option<u64>> = details
        .volumes
        .into_iter()
        .map(|v| (v.name, parse_size(&v.size)))
        .collect();

    let used: HashSet<String> = image_of.into_values().collect();
    let images = |dangling: &str| -> Result<Vec<Image>, String> {
        Ok(json_rows::<RawImage>(&ask(
            &bin,
            &["images", "--no-trunc", "--filter", dangling, "--format", "{{json .}}"],
        )?)
        .into_iter()
        .map(|i| to_image(i, &own))
        .collect())
    };
    let is_used = |i: &Image| used.contains(&i.id);
    let (mut used_images, unused_images): (Vec<_>, Vec<_>) = images("dangling=false")?.into_iter().partition(is_used);
    let (used_untagged, dangling_images): (Vec<_>, Vec<_>) = images("dangling=true")?.into_iter().partition(is_used);
    used_images.extend(used_untagged);

    let volumes = json_rows::<RawVolume>(&ask(
        &bin,
        &["volume", "ls", "-f", "dangling=true", "--format", "{{json .}}"],
    )?)
    .into_iter()
    .map(|v| Volume {
        size: sizes.get(&v.name).copied().flatten(),
        project: label(&v.labels, "com.docker.compose.project"),
        name: v.name,
    })
    .collect();

    Ok(Overview {
        unavailable: None,
        usage,
        containers,
        used_images,
        dangling_images,
        unused_images,
        volumes,
        networks: unused_networks(&bin)?,
    })
}

fn to_image(i: RawImage, own: &HashMap<String, u64>) -> Image {
    let tagged = i.repository != "<none>" && i.tag != "<none>";
    Image {
        reference: if tagged {
            format!("{}:{}", i.repository, i.tag)
        } else {
            i.id.clone()
        },
        size: size(&i.size),
        own: own.get(&i.id).copied().unwrap_or(0),
        // "2026-12-16 08:46:33 +0600 +06" -> date and minute
        created: i.created_at.chars().take(16).collect(),
        id: i.id,
        repository: i.repository,
        tag: i.tag,
    }
}

/// The image id of every container, running or not, by container id.
fn container_images(bin: &str) -> Result<HashMap<String, String>, String> {
    let ids = ask(bin, &["ps", "-aq", "--no-trunc"])?;
    let ids: Vec<&str> = ids.lines().collect();
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let mut args = vec!["inspect", "--type", "container", "--format", "{{.Id}} {{.Image}}"];
    args.extend(ids);
    Ok(ask(bin, &args)?
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(container, image)| (container.to_string(), image.trim().to_string()))
        .collect())
}

fn unused_networks(bin: &str) -> Result<Vec<Network>, String> {
    Ok(json_rows::<RawNetwork>(&ask(
        bin,
        &["network", "ls", "--filter", "dangling=true", "--format", "{{json .}}"],
    )?)
    .into_iter()
    .map(|n| Network {
        name: n.name,
        driver: n.driver,
    })
    .collect())
}

pub fn label(labels: &str, key: &str) -> Option<String> {
    labels
        .split(',')
        .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
        .map(String::from)
}

/// Names that docker itself would accept, and that cannot be read as options.
fn valid_reference(r: &str) -> bool {
    r.starts_with(|c: char| c.is_ascii_alphanumeric())
        && r.len() <= 512
        && r.chars().all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
}

/// Remove each object separately so that one failure does not hide the others.
/// No command uses --force: docker refuses anything that is in use.
async fn remove_each(app: &AppHandle, verb: &[&str], refs: Vec<String>) -> Result<usize, String> {
    check_references(&refs)?;
    let total = refs.len();
    summary(total, try_each(app, verb, refs).await?)
}

fn check_references(refs: &[String]) -> Result<(), String> {
    match refs.iter().find(|r| !valid_reference(r)) {
        Some(bad) => Err(format!("invalid Docker reference: {bad:?}")),
        None => Ok(()),
    }
}

/// Run `verb` on each object and return the errors.
async fn try_each(app: &AppHandle, verb: &[&str], refs: Vec<String>) -> Result<Vec<String>, String> {
    let bin = docker()?;
    let mut errors = Vec::new();
    for r in refs {
        let mut args: Vec<String> = verb.iter().map(|s| s.to_string()).collect();
        args.push(r);
        let done = runner::stream(app, &bin, &args, None).await?;
        if !done.success() && !already_gone(&done.error()) {
            errors.push(done.error());
        }
    }
    Ok(errors)
}

/// Containers started with `--rm` remove themselves once they are stopped.
fn already_gone(error: &str) -> bool {
    error.contains("No such container") || (error.contains("removal of container") && error.contains("in progress"))
}

fn summary(total: usize, errors: Vec<String>) -> Result<usize, String> {
    match errors.first() {
        None => Ok(total),
        Some(first) => Err(format!("{} of {total} could not be removed: {first}", errors.len())),
    }
}

/// Stop the containers in `stop`, then remove `containers`, then `images`.
/// Docker refuses to remove a container that was started after the user was
/// asked, and an image that another container still uses. Volumes stay.
#[tauri::command]
pub async fn docker_remove_apps(
    app: AppHandle,
    stop: Vec<String>,
    containers: Vec<String>,
    images: Vec<String>,
) -> Result<usize, String> {
    for refs in [&stop, &containers, &images] {
        check_references(refs)?;
    }
    if !stop.is_empty() {
        // One command, so that they stop at the same time. A container that does
        // not stop is reported when its removal is refused.
        let args: Vec<String> = ["container", "stop"]
            .map(String::from)
            .into_iter()
            .chain(stop)
            .collect();
        runner::stream(&app, &docker()?, &args, None).await?;
    }
    let total = containers.len() + images.len();
    let mut errors = try_each(&app, &["container", "rm"], containers).await?;
    errors.extend(try_each(&app, &["image", "rm"], images).await?);
    summary(total, errors)
}

#[tauri::command]
pub async fn docker_remove_images(app: AppHandle, references: Vec<String>) -> Result<usize, String> {
    remove_each(&app, &["image", "rm"], references).await
}

#[tauri::command]
pub async fn docker_remove_volumes(app: AppHandle, names: Vec<String>, confirmation: String) -> Result<usize, String> {
    if confirmation != VOLUME_CONFIRMATION {
        return Err(format!("Type {VOLUME_CONFIRMATION} to confirm deleting volumes."));
    }
    remove_each(&app, &["volume", "rm"], names).await
}

async fn prune(app: &AppHandle, args: &[&str]) -> Result<String, String> {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let done = runner::stream(app, &docker()?, &args, None).await?;
    if !done.success() {
        return Err(done.error());
    }
    Ok(done
        .stdout
        .into_iter()
        .rev()
        .find(|l| l.starts_with("Total"))
        .unwrap_or_default())
}

#[tauri::command]
pub async fn docker_prune_networks(app: AppHandle) -> Result<String, String> {
    prune(&app, &["network", "prune", "-f"]).await
}

/// `--all` matches what `docker system df` reports as reclaimable. Without it,
/// some of that space stays and the number on screen never reaches zero.
#[tauri::command]
pub async fn docker_prune_build_cache(app: AppHandle) -> Result<String, String> {
    prune(&app, &["builder", "prune", "-f", "--all"]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("2.311GB (73%)"), Some(2_311_000_000));
        assert_eq!(parse_size("20.5kB (virtual 303MB)"), Some(20_500));
        assert_eq!(parse_size("0B"), Some(0));
        assert_eq!(parse_size("N/A"), None);
    }

    #[test]
    fn references() {
        for ok in ["node:24-alpine", "ghcr.io/a/b:1", "sha256:abc", "docker_db-data"] {
            assert!(valid_reference(ok), "{ok}");
        }
        for bad in ["-f", "--all", "", "a b", "a;b", "$(x)"] {
            assert!(!valid_reference(bad), "{bad}");
        }
    }

    #[test]
    fn self_removing_containers_are_not_errors() {
        assert!(already_gone("Error response from daemon: No such container: abc"));
        assert!(already_gone(
            "Error response from daemon: removal of container abc is already in progress"
        ));
        assert!(!already_gone("cannot remove container \"abc\": container is running"));
    }

    #[test]
    fn compose_label() {
        assert_eq!(
            label("a=b,com.docker.compose.project=shop,x=y", "com.docker.compose.project").as_deref(),
            Some("shop")
        );
        assert_eq!(label("", "com.docker.compose.project"), None);
    }
}
