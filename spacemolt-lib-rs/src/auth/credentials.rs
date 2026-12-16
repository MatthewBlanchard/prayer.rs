//! Credential types used by the client.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthCredentials {
    Login { username: String, password: String },
    LoginToken { token: String },
    Clerk {
        #[serde(rename = "playerId")]
        player_id: String,
        #[serde(rename = "apiKey")]
        api_key: String,
        #[serde(rename = "httpBaseUrl")]
        http_base_url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct StoredAccount {
    pub id: String,
    pub credentials: AuthCredentials,
    #[serde(rename = "playerId", skip_serializing_if = "Option::is_none")]
    pub player_id: Option<String>,
}

pub trait CredentialStore: Send {
    fn put(&mut self, account: StoredAccount) -> io::Result<()>;
    fn remove(&mut self, id: &str) -> Option<StoredAccount>;
    fn get(&self, id: &str) -> Option<&StoredAccount>;
    fn list(&self) -> Vec<&StoredAccount>;
}

#[derive(Debug, Clone, Default)]
pub struct MemoryCredentialStore {
    accounts: HashMap<String, StoredAccount>,
    order: Vec<String>,
}

impl CredentialStore for MemoryCredentialStore {
    fn put(&mut self, account: StoredAccount) -> io::Result<()> {
        if !self.accounts.contains_key(&account.id) { self.order.push(account.id.clone()); }
        self.accounts.insert(account.id.clone(), account);
        Ok(())
    }

    fn remove(&mut self, id: &str) -> Option<StoredAccount> {
        self.order.retain(|existing| existing != id);
        self.accounts.remove(id)
    }

    fn get(&self, id: &str) -> Option<&StoredAccount> { self.accounts.get(id) }
    fn list(&self) -> Vec<&StoredAccount> { self.order.iter().filter_map(|id| self.accounts.get(id)).collect() }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct FileShape {
    version: u32,
    accounts: HashMap<String, StoredAccount>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    order: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct FileCredentialStore {
    path: PathBuf,
    inner: MemoryCredentialStore,
}

impl FileCredentialStore {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let inner = match std::fs::read_to_string(&path) {
            Ok(raw) => {
                let shape: FileShape = serde_json::from_str(&raw)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
                let mut store = MemoryCredentialStore { accounts: shape.accounts, order: shape.order };
                store.order.retain(|id| store.accounts.contains_key(id));
                let mut missing: Vec<String> = store.accounts.keys().filter(|id| !store.order.contains(id)).cloned().collect();
                missing.sort();
                store.order.extend(missing);
                store
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => MemoryCredentialStore::default(),
            Err(e) => return Err(e),
        };
        Ok(Self { path, inner })
    }

    fn save(&self) -> io::Result<()> {
        if let Some(parent) = self.path.parent() { std::fs::create_dir_all(parent)?; }
        let shape = FileShape { version: 1, accounts: self.inner.accounts.clone(), order: self.inner.order.clone() };
        let text = serde_json::to_string_pretty(&shape).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        let name = self.path.file_name().and_then(|n| n.to_str()).unwrap_or("credentials.json");
        let tmp = self.path.with_file_name(format!("{name}.tmp-{}", std::process::id()));
        std::fs::write(&tmp, text)?;
        std::fs::rename(tmp, &self.path)
    }
}

impl CredentialStore for FileCredentialStore {
    fn put(&mut self, account: StoredAccount) -> io::Result<()> {
        let previous = self.inner.clone();
        self.inner.put(account)?;
        if let Err(err) = self.save() { self.inner = previous; return Err(err); }
        Ok(())
    }

    fn remove(&mut self, id: &str) -> Option<StoredAccount> {
        let removed = self.inner.remove(id);
        self.save().expect("persist credential store");
        removed
    }

    fn get(&self, id: &str) -> Option<&StoredAccount> { self.inner.get(id) }
    fn list(&self) -> Vec<&StoredAccount> { self.inner.list() }
}
