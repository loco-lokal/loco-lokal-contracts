//! Runtime configuration, read from the same environment variables as the Rails app
//! (`config/dotenv.rb`, `config/environments/production.rb`).

use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
};

use anyhow::{Context, bail};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

#[derive(Clone, Debug)]
pub struct Config {
    pub bind: SocketAddr,
    pub database_url: String,
    pub database_pool_size: u32,
    pub secret_key_base: String,
    /// `ENCRYPTION_SECRET`, falling back to SHA-256(`SECRET_KEY_BASE`) in the
    /// `rails-compat` crate, as in Rails production config.
    pub encryption_secret: Option<String>,
    pub workdir: PathBuf,
    pub app_url: Option<String>,
    /// Directory holding `app/`, `config/`, `public/`, and `rust/templates`
    /// (`APP_ROOT`; defaults to the repository root this binary was built from).
    pub app_root: PathBuf,
    /// `RAILS_ENV=production` disables template and asset-manifest reloading.
    pub production: bool,
    /// Background job worker slots in this process (`JOB_CONCURRENCY`, 0 disables).
    pub job_concurrency: usize,
    /// `FORCE_SSL`: secure cookies (Rails `config.force_ssl`).
    pub force_ssl: bool,
    /// `Docuseal.pdf_format`: `PDF_FORMAT`, downcased (`pdf/a-3b` makes PDF/A-3b results).
    pub pdf_format: String,
    /// `Docuseal::CERTS`: the `CERTS` JSON object (PEM `cert`, `key`, `sub_ca`, `root_ca`,
    /// and `enabled`), which replaces the accounts' signing certificates when not empty.
    pub certs: serde_json::Map<String, serde_json::Value>,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let workdir = PathBuf::from(var("WORKDIR").unwrap_or_else(|| ".".into()));

        // Like `config/dotenv.rb`: without SECRET_KEY_BASE, load `$WORKDIR/docuseal.env`,
        // which production creates with a new key on first boot.
        if var("SECRET_KEY_BASE").is_none() {
            let production = var("RAILS_ENV").as_deref() == Some("production");
            let dotenv = workdir.join("docuseal.env");
            if production && !dotenv.exists() {
                write_default_dotenv(&dotenv)?;
            }
            if dotenv.exists() {
                dotenvy::from_path(&dotenv)
                    .with_context(|| format!("loading {}", dotenv.display()))?;
            }
        }

        let Some(secret_key_base) = var("SECRET_KEY_BASE") else {
            bail!("SECRET_KEY_BASE is not set");
        };

        let port: u16 = var("PORT")
            .map_or(Ok(8080), |p| p.parse())
            .context("invalid PORT")?;
        let host = var("BIND_HOST").unwrap_or_else(|| "127.0.0.1".into());

        Ok(Self {
            bind: format!("{host}:{port}")
                .parse()
                .context("invalid BIND_HOST/PORT")?,
            database_url: database_url()?,
            database_pool_size: var("DATABASE_POOL")
                .map_or(Ok(10), |n| n.parse())
                .context("invalid DATABASE_POOL")?,
            secret_key_base,
            encryption_secret: var("ENCRYPTION_SECRET"),
            workdir,
            app_url: var("APP_URL"),
            app_root: var("APP_ROOT").map_or_else(
                || PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../..")),
                PathBuf::from,
            ),
            production: var("RAILS_ENV").as_deref() == Some("production"),
            job_concurrency: var("JOB_CONCURRENCY")
                .map_or(Ok(5), |n| n.parse())
                .context("invalid JOB_CONCURRENCY")?,
            force_ssl: var("FORCE_SSL").is_some_and(|v| v != "false"),
            pdf_format: var("PDF_FORMAT").unwrap_or_default().to_lowercase(),
            certs: std::env::var("CERTS").map_or(Ok(serde_json::Map::new()), |v| {
                serde_json::from_str(&v).context("invalid CERTS")
            })?,
        })
    }
}

/// `DATABASE_URL`, or the split `DATABASE_HOST`/`PORT`/`USER`/`PASSWORD`/`NAME` variables
/// that `config/dotenv.rb` produces for hosts containing underscores.
fn database_url() -> anyhow::Result<String> {
    if let Some(url) = var("DATABASE_URL") {
        return Ok(url);
    }

    let Some(host) = var("DATABASE_HOST") else {
        bail!("DATABASE_URL is not set (only PostgreSQL is supported)");
    };
    let port = var("DATABASE_PORT").unwrap_or_else(|| "5432".into());
    let user = var("DATABASE_USER").unwrap_or_default();
    let password = var("DATABASE_PASSWORD").unwrap_or_default();
    let name = var("DATABASE_NAME").unwrap_or_default();

    // Rails passes these to the driver as they are; in a URL they must be escaped (a
    // generated password can contain `@`, `/` or `#`).
    let enc = |v: &str| utf8_percent_encode(v, NON_ALPHANUMERIC).to_string();
    Ok(format!(
        "postgresql://{}:{}@{host}:{port}/{}",
        enc(&user),
        enc(&password),
        enc(&name)
    ))
}

/// The file `config/dotenv.rb` writes on a production instance's first boot: an empty
/// `DATABASE_URL` line and a `SECRET_KEY_BASE` of `SecureRandom.hex(64)`. Only the owner
/// can read it.
fn write_default_dotenv(path: &Path) -> anyhow::Result<()> {
    use std::io::Write as _;

    let mut bytes = [0u8; 64];
    rand::fill(&mut bytes);
    let secret = hex::encode(bytes);
    let contents = format!(
        "DATABASE_URL= # keep empty to use sqlite or specify postgresql database URL\n\
         SECRET_KEY_BASE={secret}\n"
    );
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .with_context(|| format!("writing {}", path.display()))?;
    tracing::info!(path = %path.display(), "generated SECRET_KEY_BASE");
    Ok(())
}

/// Environment variable, treating empty values as unset (Rails uses `.to_s.empty?`).
fn var(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_dotenv_has_a_new_secret_and_loads_like_rails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("docuseal.env");
        write_default_dotenv(&path).unwrap();

        let vars: Vec<(String, String)> = dotenvy::from_path_iter(&path)
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(vars.len(), 2);
        assert_eq!(vars[0], ("DATABASE_URL".into(), String::new()));
        assert_eq!(vars[1].0, "SECRET_KEY_BASE");
        assert_eq!(vars[1].1.len(), 128);
        assert!(vars[1].1.bytes().all(|b| b.is_ascii_hexdigit()));
        #[cfg(unix)]
        assert_eq!(
            std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(&path).unwrap().permissions()
            ) & 0o777,
            0o600
        );

        // An existing file is never replaced.
        assert!(write_default_dotenv(&path).is_err());
    }
}
