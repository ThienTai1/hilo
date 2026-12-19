//! Persistent credential storage for Hilo.
//!
//! Credentials live in `~/.config/hilo/auth.json` with mode `0600` on Unix.
//! The format mirrors Pi's auth file closely enough that existing entries can
//! be read: a JSON object keyed by provider id whose values are either
//! `{"type":"api_key","key":"..."}` or
//! `{"type":"oauth","access":"...","refresh":"...","expires":...}` (expiry in
//! Unix milliseconds). `HILO_AUTH_FILE` overrides the path for tests or
//! isolated setups.

use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::error::{HiloError, Result};

pub const AUTH_FILE_ENV: &str = "HILO_AUTH_FILE";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Credential {
    ApiKey {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        env: Option<BTreeMap<String, String>>,
        /// Preserve provider-specific fields written by Pi or future versions.
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
    Oauth {
        access: String,
        #[serde(default)]
        refresh: String,
        #[serde(default)]
        expires: u64,
        #[serde(default, rename = "accountId", skip_serializing_if = "Option::is_none")]
        account_id: Option<String>,
        #[serde(
            default,
            rename = "enterpriseUrl",
            skip_serializing_if = "Option::is_none"
        )]
        enterprise_url: Option<String>,
        /// Provider-specific fields (for example Google DPoP material or
        /// Copilot account model lists) are preserved across rewrites.
        #[serde(flatten)]
        extra: BTreeMap<String, serde_json::Value>,
    },
}

impl Credential {
    pub fn api_key(key: impl Into<String>) -> Self {
        Self::ApiKey {
            key: Some(key.into()),
            env: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn oauth(access: impl Into<String>, refresh: impl Into<String>, expires: u64) -> Self {
        Self::Oauth {
            access: access.into(),
            refresh: refresh.into(),
            expires,
            account_id: None,
            enterprise_url: None,
            extra: BTreeMap::new(),
        }
    }

    pub fn extra(&self, key: &str) -> Option<&serde_json::Value> {
        match self {
            Credential::Oauth { extra, .. } | Credential::ApiKey { extra, .. } => extra.get(key),
        }
    }

    pub fn set_extra(&mut self, key: impl Into<String>, value: serde_json::Value) {
        match self {
            Credential::Oauth { extra, .. } | Credential::ApiKey { extra, .. } => {
                extra.insert(key.into(), value);
            }
        }
    }

    pub fn remove_extra(&mut self, key: &str) {
        match self {
            Credential::Oauth { extra, .. } | Credential::ApiKey { extra, .. } => {
                extra.remove(key);
            }
        }
    }

    pub fn api_key_value(&self) -> Option<&str> {
        match self {
            Credential::ApiKey { key, .. } => {
                key.as_deref().map(str::trim).filter(|key| !key.is_empty())
            }
            Credential::Oauth { .. } => None,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Credential::ApiKey { .. } => "api_key",
            Credential::Oauth { .. } => "oauth",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthStore {
    path: PathBuf,
}

impl AuthStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// `HILO_AUTH_FILE` when set, otherwise `~/.config/hilo/auth.json`.
    pub fn from_env() -> Self {
        Self::new(Self::default_path())
    }

    pub fn default_path() -> PathBuf {
        if let Some(path) = env::var_os(AUTH_FILE_ENV).filter(|value| !value.is_empty()) {
            return PathBuf::from(path);
        }
        let base = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        base.join(".config").join("hilo").join("auth.json")
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> Result<BTreeMap<String, Credential>> {
        match fs::read_to_string(&self.path) {
            Ok(raw) => {
                if raw.trim().is_empty() {
                    return Ok(BTreeMap::new());
                }
                serde_json::from_str(&raw).map_err(|error| {
                    HiloError::Auth(format!(
                        "cannot parse auth file {}: {error}",
                        self.path.display()
                    ))
                })
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(error) => Err(HiloError::Auth(format!(
                "cannot read auth file {}: {error}",
                self.path.display()
            ))),
        }
    }

    pub fn get(&self, provider: &str) -> Result<Option<Credential>> {
        Ok(self.load()?.remove(provider))
    }

    pub fn entries(&self) -> Result<Vec<(String, Credential)>> {
        Ok(self.load()?.into_iter().collect())
    }

    pub fn set(&self, provider: &str, credential: Credential) -> Result<()> {
        let mut credentials = self.load()?;
        credentials.insert(provider.to_string(), credential);
        self.write_all(&credentials)
    }

    /// Remove one provider. Returns whether a credential was present.
    pub fn delete(&self, provider: &str) -> Result<bool> {
        let mut credentials = self.load()?;
        let removed = credentials.remove(provider).is_some();
        if removed {
            self.write_all(&credentials)?;
        }
        Ok(removed)
    }

    fn write_all(&self, credentials: &BTreeMap<String, Credential>) -> Result<()> {
        let Some(parent) = self.path.parent() else {
            return Err(HiloError::Auth(format!(
                "auth file path {} has no parent directory",
                self.path.display()
            )));
        };
        fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }

        let data = serde_json::to_vec_pretty(credentials)?;
        let tmp = self.path.with_file_name(format!(
            ".{}.tmp.{}",
            self.path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("auth.json"),
            uuid::Uuid::new_v4().simple()
        ));

        let write_result = (|| -> std::io::Result<()> {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp)?;
            file.write_all(&data)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &self.path)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&self.path, fs::Permissions::from_mode(0o600))?;
            }
            Ok(())
        })();

        if let Err(error) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(error.into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stores_and_deletes_credentials_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hilo").join("auth.json");
        let store = AuthStore::new(&path);

        store
            .set("anthropic", Credential::api_key("sk-ant-test"))
            .unwrap();
        let credential = store.get("anthropic").unwrap().unwrap();
        assert_eq!(credential.api_key_value(), Some("sk-ant-test"));
        assert_eq!(credential.kind(), "api_key");

        let mut oauth = Credential::oauth("access-token", "refresh-token", 123456);
        if let Credential::Oauth { account_id, .. } = &mut oauth {
            *account_id = Some("acct".into());
        }
        store.set("openai-codex", oauth.clone()).unwrap();
        assert_eq!(store.get("openai-codex").unwrap(), Some(oauth));
        assert_eq!(store.entries().unwrap().len(), 2);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(store.delete("anthropic").unwrap());
        assert!(!store.delete("anthropic").unwrap());
        assert!(store.get("anthropic").unwrap().is_none());
        assert!(store.get("openai-codex").unwrap().is_some());
    }

    #[test]
    fn reads_pi_style_auth_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(
            &path,
            r#"{
                "openai": {"type": "api_key", "key": "sk-test"},
                "openai-codex": {
                    "type": "oauth",
                    "access": "access",
                    "refresh": "refresh",
                    "expires": 9999999999999,
                    "accountId": "acct_1",
                    "extraField": true
                }
            }"#,
        )
        .unwrap();
        let store = AuthStore::new(&path);
        assert_eq!(
            store.get("openai").unwrap().unwrap().api_key_value(),
            Some("sk-test")
        );
        let codex = store.get("openai-codex").unwrap().unwrap();
        match codex {
            Credential::Oauth {
                account_id,
                expires,
                ..
            } => {
                assert_eq!(account_id.as_deref(), Some("acct_1"));
                assert_eq!(expires, 9_999_999_999_999);
            }
            _ => panic!("expected oauth credential"),
        }
        let _ = Credential::oauth("a", "r", 1);
    }

    #[test]
    fn reports_corrupt_auth_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auth.json");
        fs::write(&path, "{not json").unwrap();
        let store = AuthStore::new(&path);
        let error = store.load().unwrap_err();
        assert!(error.to_string().contains("cannot parse auth file"));
    }
}
